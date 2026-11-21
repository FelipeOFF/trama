//! Uma conexão com um servidor MCP: o processo stdio no ar, ou o servidor remoto por Streamable
//! HTTP, o protocolo aberto nas duas revisões (I25), as tools que ele lista e os resources que ele
//! lê.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use http::header::{AUTHORIZATION, HeaderName, HeaderValue};
use rmcp::model::{
    CallToolRequestParams, CancelledNotificationParam, ClientCapabilities, ClientConfig,
    ClientRequest, ElicitRequestParams, ElicitResult, ElicitationCapability,
    FormElicitationCapability, GetPromptRequestParams, GetPromptResult, Implementation,
    InputRequest, InputRequiredResult, InputResponses, JsonObject, Prompt, ProtocolVersion,
    ReadResourceRequestParams, ReadResourceResult, Request, RequestId, Resource, ServerResult,
    UrlElicitationCapability,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RunningService};
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::{StreamableHttpClientTransport, TokioChildProcess};
use rmcp::{
    ClientHandler, ClientLifecycleMode, ClientServiceExt, ErrorData, Peer, RoleClient, ServiceError,
};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::task::JoinHandle;

use crate::config::{Launch, ServerConfig, Timeouts, Transport};
use crate::elicitation::Answerers;
use crate::tool_id::{self, tool_id};

/// Quantos bytes do fim do stderr do servidor entram no motivo de uma falha.
const STDERR_TAIL: usize = 2048;

/// Quanto uma falha ao conectar espera o stderr do servidor fechar.
const STDERR_WAIT: Duration = Duration::from_millis(500);

/// Quantas vezes seguidas uma chamada repete o pedido com as respostas que o servidor pediu
/// (`input_required`), como no `rmcp`.
const INPUT_ROUNDS: usize = 10;

/// O débito técnico do OAuth dos servidores MCP (I29).
const OAUTH_ISSUE: &str = "https://github.com/FelipeOFF/trama/issues/76";

/// Uma conexão aberta, com as tools que o servidor listou ao conectar.
#[derive(Debug)]
pub struct Connection {
    service: Service,
    pub tools: Vec<McpTool>,
    /// Se o servidor declarou a capability `resources`.
    pub resources: bool,
    /// Se o servidor declarou a capability `prompts`.
    pub prompts: bool,
    /// Quanto cada request que não é a chamada de uma tool espera a resposta.
    request: Option<Duration>,
    /// O servidor, pelo nome com que conecta, e quem responde às perguntas dele.
    client: Client,
}

/// Uma tool de um servidor conectado.
#[derive(Debug)]
pub struct McpTool {
    /// O id que o modelo cita (`servidor__tool`).
    pub id: String,
    /// O nome no servidor.
    pub name: String,
    pub description: String,
    pub schema: Arc<JsonObject>,
    validator: OnceLock<Result<jsonschema::Validator, String>>,
}

impl McpTool {
    /// A tool `name` do servidor, com o id que o modelo cita.
    pub const fn new(
        id: String,
        name: String,
        description: String,
        schema: Arc<JsonObject>,
    ) -> Self {
        Self {
            id,
            name,
            description,
            schema,
            validator: OnceLock::new(),
        }
    }

    /// Confere os argumentos contra o schema da tool. Só valem os `$ref` de dentro do schema.
    pub fn check(&self, arguments: &Value) -> Result<(), String> {
        let validator = self.validator.get_or_init(|| {
            jsonschema::validator_for(&Value::Object((*self.schema).clone()))
                .map_err(|error| error.to_string())
        });
        let validator = validator
            .as_ref()
            .map_err(|error| format!("The schema of tool {} cannot be used: {error}", self.id))?;
        match validator.iter_errors(arguments).next() {
            None => Ok(()),
            Some(error) => {
                let path = error.instance_path().to_string();
                let path = if path.is_empty() {
                    "/".to_owned()
                } else {
                    path
                };
                Err(format!(
                    "Arguments for tool {} do not match its schema at {path}: {error}",
                    self.id
                ))
            }
        }
    }
}

/// Por que a chamada de uma tool não teve resultado.
#[derive(Debug)]
pub enum CallError {
    /// A conexão caiu antes da resposta.
    Closed,
    /// O servidor ficou sem responder nem mandar progresso pelo prazo.
    Idle(Duration),
    /// O servidor recusou o request ou respondeu algo que não é o resultado de uma tool.
    Rejected(String),
}

impl Connection {
    /// Sobe o servidor, ou chega a ele por HTTP, e abre o protocolo: a revisão 2026-07-28
    /// primeiro, e o `initialize` da 2025-06-18 quando o servidor é antigo. Lista as tools no fim.
    pub async fn open(
        server: &ServerConfig,
        launch: &Launch,
        timeouts: Timeouts,
        answerers: Answerers,
    ) -> Result<Self, String> {
        let client = Client {
            server: server.name.clone(),
            answerers,
        };
        let service = match &server.transport {
            Transport::Stdio { command, args, env } => {
                Box::pin(stdio(
                    client.clone(),
                    (command, args, env),
                    launch,
                    timeouts,
                ))
                .await?
            }
            Transport::Http { url, headers } => {
                Box::pin(http(client.clone(), url, headers, timeouts)).await?
            }
        };
        let listed = within(timeouts.request, service.list_all_tools())
            .await
            .map_err(|waited| format!("it did not list its tools within {waited}"))?
            .map_err(|error| format!("it failed to list its tools: {error}"))?;
        let tools = listed
            .into_iter()
            .filter_map(|tool| {
                Some(McpTool::new(
                    tool_id(&server.name, &tool.name).filter(|id| id.len() <= tool_id::MAX_LEN)?,
                    tool.name.into_owned(),
                    tool.description.map(String::from).unwrap_or_default(),
                    tool.input_schema,
                ))
            })
            .collect();
        let info = service.peer_info();
        let resources = info
            .as_ref()
            .is_some_and(|info| info.capabilities.resources.is_some());
        let prompts = info.is_some_and(|info| info.capabilities.prompts.is_some());
        Ok(Self {
            service,
            tools,
            resources,
            prompts,
            request: timeouts.request,
            client,
        })
    }

    /// Os prompts que o servidor lista, com todas as páginas.
    pub async fn list_prompts(&self) -> Result<Vec<Prompt>, String> {
        within(self.request, self.service.list_all_prompts())
            .await
            .map_err(|waited| format!("não listou os prompts em {waited}"))?
            .map_err(reason)
    }

    /// O prompt `name` com os argumentos.
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: &BTreeMap<String, String>,
    ) -> Result<GetPromptResult, String> {
        let mut params = GetPromptRequestParams::new(name);
        params.arguments = Some(
            arguments
                .iter()
                .map(|(name, value)| (name.clone(), Value::String(value.clone())))
                .collect(),
        );
        within(self.request, self.service.get_prompt(params))
            .await
            .map_err(|waited| format!("não respondeu em {waited}"))?
            .map_err(reason)
    }

    /// Os resources que o servidor lista, com todas as páginas.
    pub async fn list_resources(&self) -> Result<Vec<Resource>, String> {
        within(self.request, self.service.list_all_resources())
            .await
            .map_err(|waited| format!("it did not list its resources within {waited}"))?
            .map_err(|error| format!("it failed to list its resources: {}", reason(error)))
    }

    /// O conteúdo do resource `uri`.
    pub async fn read_resource(&self, uri: &str) -> Result<ReadResourceResult, String> {
        let params = ReadResourceRequestParams::new(uri);
        within(self.request, self.service.read_resource(params))
            .await
            .map_err(|waited| format!("it did not read the resource within {waited}"))?
            .map_err(reason)
    }

    /// Se o processo ou o protocolo caiu.
    pub fn is_closed(&self) -> bool {
        self.service.is_transport_closed() || self.service.is_closed()
    }

    /// Chama a tool, esperando sem teto enquanto o servidor responde ou manda progresso dentro
    /// de `idle`. Quando o servidor pede respostas antes de terminar (`input_required`), as
    /// perguntas vão a quem responde, e a chamada é repetida com as respostas. Uma chamada largada
    /// no meio avisa o servidor que foi cancelada.
    pub async fn call(
        &self,
        tool: &McpTool,
        arguments: JsonObject,
        idle: Option<Duration>,
    ) -> Result<rmcp::model::CallToolResult, CallError> {
        let mut params = CallToolRequestParams::new(tool.name.clone()).with_arguments(arguments);
        for _ in 0..INPUT_ROUNDS {
            match self.round(params.clone(), idle).await? {
                ServerResult::CallToolResult(result) => return Ok(result),
                ServerResult::InputRequiredResult(input) => {
                    let (responses, state) = self.client.fulfil(input).await?;
                    params.input_responses = responses;
                    params.request_state = state;
                }
                _ => {
                    return Err(CallError::Rejected(
                        "the server answered with something that is not a tool result".to_owned(),
                    ));
                }
            }
        }
        Err(CallError::Rejected(format!(
            "the server asked for input {INPUT_ROUNDS} times without finishing the call"
        )))
    }

    /// Manda a chamada uma vez e espera a resposta, como em [`Connection::call`].
    async fn round(
        &self,
        params: CallToolRequestParams,
        idle: Option<Duration>,
    ) -> Result<ServerResult, CallError> {
        let request = ClientRequest::CallToolRequest(Request::new(params));
        let options = idle.map_or_else(PeerRequestOptions::no_options, |idle| {
            PeerRequestOptions::with_timeout(idle).reset_timeout_on_progress()
        });
        let handle = self
            .service
            .send_request_with_option(request, options)
            .await
            .map_err(|_| CallError::Closed)?;
        let mut guard = Abandoned::new(self.service.peer().clone(), handle.id.clone());
        let response = handle.await_response().await;
        guard.disarm();
        match response {
            Ok(result) => Ok(result),
            Err(ServiceError::Timeout { timeout }) => Err(CallError::Idle(timeout)),
            Err(ServiceError::McpError(error)) => Err(CallError::Rejected(error.message.into())),
            Err(_) => Err(CallError::Closed),
        }
    }
}

/// O serviço aberto com o servidor.
type Service = RunningService<RoleClient, Client>;

/// O lado do Trama na conexão: o nome, a versão e as capabilities, e quem responde às perguntas
/// do servidor.
#[derive(Debug, Clone)]
struct Client {
    server: String,
    answerers: Answerers,
}

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        let mut capabilities = ClientCapabilities::default();
        capabilities.elicitation = Some(
            ElicitationCapability::new()
                .with_form(FormElicitationCapability::new())
                .with_url(UrlElicitationCapability::new()),
        );
        ClientConfig::new(
            capabilities,
            Implementation::new("trama", env!("CARGO_PKG_VERSION")),
        )
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        Ok(self.answerers.answer(&self.server, request).await)
    }
}

impl Client {
    /// As respostas aos pedidos de um `input_required`, e o estado que volta ao servidor. O
    /// Trama só responde a perguntas à pessoa: um pedido de amostra do modelo ou das raízes
    /// recusa a chamada.
    async fn fulfil(
        &self,
        input: InputRequiredResult,
    ) -> Result<(Option<InputResponses>, Option<String>), CallError> {
        let mut responses = InputResponses::new();
        for (key, request) in input.input_requests.unwrap_or_default() {
            let InputRequest::Elicitation(request) = request else {
                return Err(CallError::Rejected(
                    "the server asked for input that Trama does not give; only questions to the \
                     person are answered"
                        .to_owned(),
                ));
            };
            let answer = self.answerers.answer(&self.server, request.params).await;
            responses.insert(key, serde_json::to_value(answer).unwrap_or_default());
        }
        Ok((
            (!responses.is_empty()).then_some(responses),
            input.request_state,
        ))
    }
}

/// Sobe o processo do servidor e abre o protocolo pelo stdin e pelo stdout.
async fn stdio(
    client: Client,
    (command, args, env): (&str, &[String], &BTreeMap<String, String>),
    launch: &Launch,
    timeouts: Timeouts,
) -> Result<Service, String> {
    let mut process = tokio::process::Command::new(command);
    process
        .args(args)
        .current_dir(&launch.cwd)
        .env_clear()
        .envs(launch.env.iter().cloned())
        .envs(env)
        .kill_on_drop(true);
    let (transport, stderr) = TokioChildProcess::builder(process)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("the command `{command}` could not start: {error}"))?;
    let tail = Tail::default();
    let follow = stderr.map(|stderr| tokio::spawn(tail.clone().follow(stderr)));
    match within(
        timeouts.connect,
        Box::pin(client.serve_with_lifecycle(transport, lifecycle())),
    )
    .await
    {
        Ok(Ok(service)) => Ok(service),
        Ok(Err(error)) => {
            let reason = format!("it failed to connect: {error}");
            Err(tail.explained(follow, reason).await)
        }
        Err(waited) => {
            let reason = format!("it did not connect within {waited}");
            Err(tail.explained(follow, reason).await)
        }
    }
}

/// Abre o protocolo com o servidor em `url`, com os headers em cada request. Um servidor que
/// recusa sem um `Authorization` declarado pede OAuth, que o Trama ainda não tem (I29).
async fn http(
    client: Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    timeouts: Timeouts,
) -> Result<Service, String> {
    let mut sent = HashMap::with_capacity(headers.len());
    for (name, value) in headers {
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("its header name `{name}` is not valid in HTTP"))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| format!("its header `{name}` has a value that HTTP does not allow"))?;
        sent.insert(header, value);
    }
    let authorized = sent.contains_key(&AUTHORIZATION);
    let config = StreamableHttpClientTransportConfig::with_uri(url).custom_headers(sent);
    let transport = StreamableHttpClientTransport::from_config(config);
    match within(
        timeouts.connect,
        Box::pin(client.serve_with_lifecycle(transport, lifecycle())),
    )
    .await
    {
        Ok(Ok(service)) => Ok(service),
        Ok(Err(error)) if error.auth_challenge().is_some() || error.is_authorization_required() => {
            Err(if authorized {
                "it refused the credentials of the `Authorization` header (HTTP 401)".to_owned()
            } else {
                format!(
                    "it requires an OAuth sign-in, which Trama does not support yet ({OAUTH_ISSUE})"
                )
            })
        }
        Ok(Err(error)) => Err(format!("it failed to connect: {error}")),
        Err(waited) => Err(format!("it did not connect within {waited}")),
    }
}

/// As duas revisões do protocolo, a nova primeiro (I25).
fn lifecycle() -> ClientLifecycleMode {
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        legacy_version: Some(ProtocolVersion::V_2025_06_18),
    }
}

/// Por que um request falhou: a mensagem do servidor, quando ele recusou.
fn reason(error: ServiceError) -> String {
    match error {
        ServiceError::McpError(error) => error.message.into(),
        other => other.to_string(),
    }
}

/// O futuro com prazo, ou o prazo vencido descrito em segundos.
async fn within<T>(limit: Option<Duration>, future: impl Future<Output = T>) -> Result<T, String> {
    match limit {
        Some(limit) => tokio::time::timeout(limit, future)
            .await
            .map_err(|_| seconds(limit)),
        None => Ok(future.await),
    }
}

/// O prazo como o modelo o lê, como `30 s`.
pub fn seconds(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis.is_multiple_of(1000) {
        format!("{} s", millis / 1000)
    } else {
        format!("{millis} ms")
    }
}

/// O fim do stderr do servidor, guardado para explicar uma falha.
#[derive(Debug, Clone, Default)]
struct Tail(Arc<Mutex<String>>);

impl Tail {
    async fn follow(self, stderr: impl AsyncRead + Unpin) {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut tail = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            tail.push_str(&line);
            tail.push('\n');
            if tail.len() > STDERR_TAIL {
                let cut = tail.len() - STDERR_TAIL;
                let cut = (cut..tail.len())
                    .find(|&at| tail.is_char_boundary(at))
                    .unwrap_or(cut);
                tail.drain(..cut);
            }
        }
    }

    /// O motivo, seguido do fim do stderr quando o servidor escreveu alguma coisa. Espera um
    /// pouco o stderr fechar, para o que o servidor escreveu antes de sair entrar no motivo.
    async fn explained(&self, follow: Option<JoinHandle<()>>, reason: String) -> String {
        if let Some(mut follow) = follow {
            let _ = tokio::time::timeout(STDERR_WAIT, &mut follow).await;
        }
        let tail = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .trim()
            .to_owned();
        if tail.is_empty() {
            reason
        } else {
            format!("{reason}; its stderr ends with: {tail}")
        }
    }
}

/// Avisa o servidor de que um request largado antes da resposta foi cancelado.
struct Abandoned {
    pending: Option<(Peer<RoleClient>, RequestId)>,
}

impl Abandoned {
    const fn new(peer: Peer<RoleClient>, id: RequestId) -> Self {
        Self {
            pending: Some((peer, id)),
        }
    }

    fn disarm(&mut self) {
        self.pending = None;
    }
}

impl Drop for Abandoned {
    fn drop(&mut self) {
        let Some((peer, id)) = self.pending.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let params = CancelledNotificationParam::new(
                Some(id),
                Some("The Trama turn was cancelled.".to_owned()),
            );
            runtime.spawn(async move {
                let _ = peer.notify_cancelled(params).await;
            });
        }
    }
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
