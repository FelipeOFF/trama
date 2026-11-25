//! O servidor MCP falso dos testes do Trama, feito com o `rmcp` (I53): fala MCP por stdio e
//! responde às tools por roteiro.
//!
//! ```sh
//! trama-mcp-fake-server <diretório>
//! trama-mcp-fake-server --http <diretório>
//! ```
//!
//! O diretório traz `server.json`, com as tools que o servidor lista e o que cada uma faz (veja
//! [`Script`]). Cada processo que sobe grava ali `launch-<pid>.json`, com o pid, o diretório de
//! trabalho, os argumentos e o ambiente com que subiu, e acrescenta a `calls.jsonl` uma linha com
//! o nome e os argumentos de cada chamada que recebe, a `reads.jsonl` o URI de cada resource
//! que lê, a `prompts.jsonl` o nome e os argumentos de cada prompt que devolve e a
//! `elicitations.jsonl` a resposta de cada pergunta que faz ao cliente, com a capability de
//! elicitation que ele declarou. Sai quando o stdin fecha.
//!
//! Com `--http`, o servidor fala Streamable HTTP em `127.0.0.1`, numa porta livre que ele grava em
//! `port`, e acrescenta a `requests.jsonl` o método e os headers de cada request HTTP (veja
//! [`over_http`]).

mod over_http;

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CancelledNotificationParam,
    ClientResult, DiscoverResult, ElicitRequestParams, ErrorCode, GetPromptRequestParams,
    GetPromptResponse, GetPromptResult, Implementation, InputRequest, InputRequiredResult,
    ListPromptsResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ProgressNotificationParam, Prompt, PromptsCapability, ProtocolVersion,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Request, Resource,
    ResourceContents, ServerCapabilities, ServerConfig, ServerRequest, Tool,
};
use rmcp::service::{NotificationContext, RequestContext};
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// O roteiro do servidor, em `server.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    /// Antes de responder a qualquer mensagem, espera este arquivo existir.
    #[serde(default)]
    gate: Option<PathBuf>,
    /// Sai com este código logo ao subir, sem falar MCP.
    #[serde(default)]
    exit_at_start: Option<u8>,
    /// O que o servidor escreve no stderr antes de sair ao subir.
    #[serde(default)]
    stderr: Option<String>,
    /// Quanto a listagem das tools espera antes de responder.
    #[serde(default)]
    list_sleep_ms: u64,
    #[serde(default)]
    tools: Vec<Scripted>,
    /// Os resources que o servidor lista e lê. Com a lista, mesmo vazia, ele declara a
    /// capability `resources`.
    #[serde(default)]
    resources: Option<Vec<ScriptedResource>>,
    /// Os prompts que o servidor lista e devolve. Com a lista, mesmo vazia, ele declara a
    /// capability `prompts`.
    #[serde(default)]
    prompts: Option<Vec<ScriptedPrompt>>,
    /// O servidor é da era do `initialize`: não conhece o `server/discover` da revisão
    /// 2026-07-28.
    #[serde(default)]
    legacy: bool,
    /// Por HTTP: os headers, pelo nome em minúsculas, que cada request precisa trazer com este
    /// valor; sem eles, o servidor responde 401 com um desafio `Bearer`.
    #[serde(default)]
    require_headers: BTreeMap<String, String>,
    /// Por HTTP: o servidor pede OAuth e responde 401, com o desafio que aponta os metadados do
    /// recurso, a todo request.
    #[serde(default)]
    oauth: bool,
}

/// Um resource do roteiro, com o texto ou o binário em base64 que a leitura devolve.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptedResource {
    uri: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    blob: Option<String>,
}

/// Um prompt do roteiro: os `arguments` como a listagem os mostra e as `messages` que ele
/// devolve, como vão no fio, com cada `{argumento}` dos textos trocado pelo valor recebido.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScriptedPrompt {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    arguments: Vec<Value>,
    #[serde(default)]
    messages: Vec<Value>,
}

/// Uma tool do roteiro.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scripted {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default = "any_object")]
    input_schema: Map<String, Value>,
    #[serde(default)]
    reply: Reply,
}

/// O que a tool faz quando é chamada.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    /// O `CallToolResult` que a tool devolve, como vai no fio. Sem ele, a tool devolve os
    /// argumentos como texto JSON.
    #[serde(default)]
    result: Option<Value>,
    /// Quanto a tool espera antes de responder.
    #[serde(default)]
    sleep_ms: u64,
    /// Durante a espera, manda uma notificação de progresso a cada tantos milissegundos.
    #[serde(default)]
    progress_every_ms: Option<u64>,
    /// Sai do processo com este código no lugar de responder, como um servidor que morre.
    #[serde(default)]
    exit: Option<u8>,
    /// Responde com um erro JSON-RPC com esta mensagem.
    #[serde(default)]
    fail: Option<String>,
    /// Responde com um pedido de input (MRTR) no lugar do resultado.
    #[serde(default)]
    input_required: bool,
    /// Pergunta ao cliente com estes parâmetros do `elicitation/create`, como vão no fio, e
    /// devolve a resposta em texto JSON: na revisão 2026-07-28, por um `input_required`; num
    /// servidor da era do `initialize`, por um pedido ao cliente.
    #[serde(default)]
    elicit: Option<Value>,
}

fn any_object() -> Map<String, Value> {
    let Value::Object(schema) = json!({"type": "object"}) else {
        unreachable!()
    };
    schema
}

#[derive(Clone)]
struct Fake {
    dir: PathBuf,
    script: Script,
}

impl ServerHandler for Fake {
    fn get_info(&self) -> ServerConfig {
        let mut capabilities = if self.script.resources.is_some() {
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build()
        } else {
            ServerCapabilities::builder().enable_tools().build()
        };
        if self.script.prompts.is_some() {
            capabilities.prompts = Some(PromptsCapability::default());
        }
        let mut info = ServerConfig::new(capabilities);
        info.server_info = Implementation::new("trama-mcp-fake-server", "0.0.0");
        info
    }

    fn discover(
        &self,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<DiscoverResult, ErrorData>> + Send + '_ {
        std::future::ready(self.discovered())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        tokio::time::sleep(Duration::from_millis(self.script.list_sleep_ms)).await;
        let tools = self
            .script
            .tools
            .iter()
            .map(|tool| {
                Tool::new_with_raw(
                    tool.name.clone(),
                    tool.description.clone().map(Into::into),
                    tool.input_schema.clone(),
                )
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.clone().map_or(Value::Null, Value::Object);
        record(
            &self.dir.join("calls.jsonl"),
            &json!({"name": request.name, "arguments": arguments}),
        );
        let Some(tool) = self
            .script
            .tools
            .iter()
            .find(|tool| tool.name == request.name)
        else {
            return Err(ErrorData::invalid_params("unknown tool", None));
        };
        let reply = &tool.reply;
        wait(reply, &context).await;
        if let Some(code) = reply.exit {
            std::process::exit(i32::from(code));
        }
        if let Some(message) = &reply.fail {
            return Err(ErrorData::internal_error(message.clone(), None));
        }
        if let Some(params) = &reply.elicit {
            return elicited(&self.dir, params, &request, &context).await;
        }
        if reply.input_required {
            return Ok(CallToolResponse::InputRequired(InputRequiredResult::new(
                None,
                Some("fake".to_owned()),
            )));
        }
        let result = match &reply.result {
            Some(result) => serde_json::from_value(result.clone())
                .map_err(|error| ErrorData::internal_error(error.to_string(), None))?,
            None => CallToolResult::success(vec![rmcp::model::ContentBlock::text(
                arguments.to_string(),
            )]),
        };
        Ok(CallToolResponse::Complete(result))
    }

    fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListResourcesResult, ErrorData>> + Send + '_ {
        std::future::ready(Ok(self.listed_resources()))
    }

    fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ReadResourceResponse, ErrorData>> + Send + '_ {
        std::future::ready(self.resource(request))
    }

    fn list_prompts(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListPromptsResult, ErrorData>> + Send + '_ {
        std::future::ready(self.listed_prompts())
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<GetPromptResponse, ErrorData>> + Send + '_ {
        std::future::ready(self.prompt(request))
    }

    async fn on_cancelled(
        &self,
        notification: CancelledNotificationParam,
        _: NotificationContext<RoleServer>,
    ) {
        record(
            &self.dir.join("cancelled.jsonl"),
            &json!({"reason": notification.reason}),
        );
    }
}

/// The handlers that answer without waiting; the trait methods hand them over as ready futures.
impl Fake {
    fn discovered(&self) -> Result<DiscoverResult, ErrorData> {
        if self.script.legacy {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "Method not found",
                None,
            ));
        }
        Ok(DiscoverResult::from_server_info(
            ProtocolVersion::KNOWN_VERSIONS.to_vec(),
            self.get_info(),
        ))
    }

    fn listed_resources(&self) -> ListResourcesResult {
        let resources = self
            .resources()
            .iter()
            .map(|resource| {
                let mut listed = Resource::new(resource.uri.clone(), resource.name.clone());
                listed.description.clone_from(&resource.description);
                listed.mime_type.clone_from(&resource.mime_type);
                listed
            })
            .collect();
        ListResourcesResult::with_all_items(resources)
    }

    fn resource(
        &self,
        request: ReadResourceRequestParams,
    ) -> Result<ReadResourceResponse, ErrorData> {
        record(&self.dir.join("reads.jsonl"), &json!({"uri": request.uri}));
        let Some(resource) = self
            .resources()
            .iter()
            .find(|resource| resource.uri == request.uri)
        else {
            return Err(ErrorData::resource_not_found(
                format!("Resource not found: {}", request.uri),
                None,
            ));
        };
        let contents = match (&resource.text, &resource.blob) {
            (Some(text), _) => ResourceContents::TextResourceContents {
                uri: resource.uri.clone(),
                mime_type: resource.mime_type.clone(),
                text: text.clone(),
                meta: None,
            },
            (None, Some(blob)) => ResourceContents::BlobResourceContents {
                uri: resource.uri.clone(),
                mime_type: resource.mime_type.clone(),
                blob: blob.clone(),
                meta: None,
            },
            (None, None) => return Ok(ReadResourceResult::new(Vec::new()).into()),
        };
        Ok(ReadResourceResult::new(vec![contents]).into())
    }

    fn listed_prompts(&self) -> Result<ListPromptsResult, ErrorData> {
        let prompts = self
            .prompts()
            .iter()
            .map(|prompt| {
                let arguments = serde_json::from_value(Value::Array(prompt.arguments.clone()))
                    .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
                Ok(Prompt::new(
                    prompt.name.clone(),
                    prompt.description.clone(),
                    Some(arguments),
                ))
            })
            .collect::<Result<Vec<_>, ErrorData>>()?;
        Ok(ListPromptsResult::with_all_items(prompts))
    }

    fn prompt(&self, request: GetPromptRequestParams) -> Result<GetPromptResponse, ErrorData> {
        let arguments = request.arguments.clone().unwrap_or_default();
        record(
            &self.dir.join("prompts.jsonl"),
            &json!({"name": request.name, "arguments": arguments}),
        );
        let Some(prompt) = self
            .prompts()
            .iter()
            .find(|prompt| prompt.name == request.name)
        else {
            return Err(ErrorData::invalid_params("unknown prompt", None));
        };
        let messages = filled(Value::Array(prompt.messages.clone()), &arguments);
        let messages = serde_json::from_value(messages)
            .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
        Ok(GetPromptResponse::Complete(GetPromptResult::new(messages)))
    }

    fn resources(&self) -> &[ScriptedResource] {
        self.script.resources.as_deref().unwrap_or_default()
    }

    fn prompts(&self) -> &[ScriptedPrompt] {
        self.script.prompts.as_deref().unwrap_or_default()
    }
}

/// O valor com cada `{nome}` dos textos, em qualquer nível, trocado pelo argumento `nome`.
fn filled(value: Value, arguments: &Map<String, Value>) -> Value {
    match value {
        Value::String(text) => Value::String(arguments.iter().fold(text, |text, (name, value)| {
            text.replace(&format!("{{{name}}}"), value.as_str().unwrap_or_default())
        })),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| filled(item, arguments))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, item)| (key, filled(item, arguments)))
                .collect(),
        ),
        other => other,
    }
}

/// A chave da pergunta no `input_required`.
const QUESTION: &str = "pergunta";

/// Pergunta ao cliente e devolve a resposta em texto JSON, depois de gravá-la.
async fn elicited(
    dir: &Path,
    params: &Value,
    request: &CallToolRequestParams,
    context: &RequestContext<RoleServer>,
) -> Result<CallToolResponse, ErrorData> {
    let internal = |error: String| ErrorData::internal_error(error, None);
    let params: ElicitRequestParams =
        serde_json::from_value(params.clone()).map_err(|error| internal(error.to_string()))?;
    let modern = context
        .protocol_version()
        .is_some_and(|version| version.as_str() >= ProtocolVersion::V_2026_07_28.as_str());
    let (answer, capabilities) = if modern {
        let Some(answer) = request
            .input_responses
            .as_ref()
            .and_then(|responses| responses.get(QUESTION))
        else {
            let requests = BTreeMap::from([(
                QUESTION.to_owned(),
                InputRequest::Elicitation(Request::new(params)),
            )]);
            return Ok(CallToolResponse::InputRequired(InputRequiredResult::new(
                Some(requests),
                Some(QUESTION.to_owned()),
            )));
        };
        (answer.clone(), context.meta.client_capabilities())
    } else {
        let asked = context
            .peer
            .send_request(ServerRequest::ElicitRequest(Request::new(params)))
            .await
            .map_err(|error| internal(error.to_string()))?;
        let ClientResult::ElicitResult(result) = asked else {
            return Err(internal(
                "the client did not answer the question".to_owned(),
            ));
        };
        let answer = serde_json::to_value(result).map_err(|error| internal(error.to_string()))?;
        let capabilities = context
            .peer
            .peer_info()
            .map(|info| info.capabilities.clone());
        (answer, capabilities)
    };
    let declared = capabilities.and_then(|capabilities| capabilities.elicitation);
    record(
        &dir.join("elicitations.jsonl"),
        &json!({"answer": answer, "elicitation": declared}),
    );
    Ok(CallToolResponse::Complete(CallToolResult::success(vec![
        rmcp::model::ContentBlock::text(answer.to_string()),
    ])))
}

/// A espera da tool, com as notificações de progresso pedidas.
async fn wait(reply: &Reply, context: &RequestContext<RoleServer>) {
    let total = Duration::from_millis(reply.sleep_ms);
    let token = context.meta.get_progress_token();
    match (reply.progress_every_ms, token) {
        (Some(every), Some(token)) => {
            let step = Duration::from_millis(every.max(1));
            let mut waited = Duration::ZERO;
            let mut progress = 0.0;
            while waited < total {
                tokio::time::sleep(step).await;
                waited += step;
                progress += 1.0;
                let _ = context
                    .peer
                    .notify_progress(ProgressNotificationParam::new(token.clone(), progress))
                    .await;
            }
        }
        _ => tokio::time::sleep(total).await,
    }
}

/// Acrescenta a linha num `write` só: o `writeln!` de um `Value` escreve aos pedaços, e um teste que
/// lê o arquivo no meio veria meia linha.
fn record(path: &Path, line: &Value) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

fn launch(dir: &Path) {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let launch = json!({
        "pid": std::process::id(),
        "cwd": std::env::current_dir().ok(),
        "args": std::env::args().collect::<Vec<_>>(),
        "env": env,
    });
    publish(
        dir,
        &format!("launch-{}.json", std::process::id()),
        &launch.to_string(),
    );
}

/// Grava o arquivo com outro nome e renomeia: quem procura por ele nunca o acha pela metade.
fn publish(dir: &Path, name: &str, contents: &str) {
    let partial = dir.join(format!("partial-{name}"));
    if fs::write(&partial, contents).is_ok() {
        let _ = fs::rename(partial, dir.join(name));
    }
}

async fn serve(dir: PathBuf, script: Script) -> Result<(), String> {
    if let Some(gate) = &script.gate {
        while !gate.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let service = Fake { dir, script }
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|error| error.to_string())?;
    service.waiting().await.map_err(|error| error.to_string())?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let http = args.next_if(|arg| arg == "--http").is_some();
    let Some(dir) = args.next().map(PathBuf::from) else {
        return ExitCode::from(64);
    };
    launch(&dir);
    let script: Script = match fs::read(dir.join("server.json"))
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
    {
        Ok(script) => script,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "fake server: {error}");
            return ExitCode::from(65);
        }
    };
    if let Some(code) = script.exit_at_start {
        let message = script
            .stderr
            .as_deref()
            .unwrap_or("fake server exits at start");
        let _ = writeln!(std::io::stderr(), "{message}");
        return ExitCode::from(code);
    }
    let served = if http {
        over_http::serve(dir, script).await
    } else {
        serve(dir, script).await
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "fake server: {error}");
            ExitCode::from(1)
        }
    }
}
