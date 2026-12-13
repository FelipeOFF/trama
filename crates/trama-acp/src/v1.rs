//! O ACP v1 (H35): o cliente de um agente que não fala o v2, como o Antigravity CLI (`agy acp`), e
//! a tradução do que ele manda para o formato do v2, que o resto do crate lê.
//!
//! O Trama declara no `initialize` do v1 o que ele mostra: elicitation em form e url, config
//! options booleanas, avisos, compactação, operações de plano e subagentes. Não atende `fs/*`
//! nem `terminal/*`: o agente grava direto no checkout, e os terminais são dele (G04).
//!
//! O que só existe no v2 degrada sem erro:
//!
//! - **Fim do turno:** vem na resposta do `session/prompt`, não num `state_update`. Não há estado
//!   da sessão, então ela nunca aparece ocupada fora de um turno, e não há trabalho em background.
//! - **Retomada:** não há `session/resume`. Cada reabertura da thread abre uma sessão nova, e o
//!   prompt seguinte leva o transcript que ela ainda não viu.
//! - **Cancelamento:** só o `session/cancel`, sem `$/cancel_request` nem `session/close`. Uma
//!   sessão que não para no prazo reinicia o agente.
//! - **Mensagens:** um pedaço sem `messageId` continua a mensagem do pedaço anterior do mesmo tipo
//!   na sessão; qualquer outro update, ou um prompt novo, abre outra.
//! - **Tool calls:** o `tool_call` vira o primeiro patch do card. O diff de um arquivo vira a
//!   mudança dele e um patch com o arquivo inteiro, sem hunks mínimos.
//! - **Plano:** o plano inteiro do v1 vira o plano `plan` da sessão.
//! - **Modos e modelos do v1:** o `current_mode_update`, os `modes` e os `models` ficam de fora;
//!   só as config options valem (G10).
//! - **Config antes da sessão:** não há `session/options`; as config options só aparecem com a
//!   sessão, e a thread aplica as dela depois do `session/new`.
//! - **Login:** só o login por terminal (#237): o Trama declara `auth.terminal` e roda o método
//!   `terminal` que o agente anuncia, com os `args` dele. O `authenticate`, o `logout` e o
//!   `_meta.terminal-auth` antigo ficam de fora, como na referência.
//! - **Cancelar uma tool call ou um terminal do agente:** não existe no v1, e o pedido é recusado.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use agent_client_protocol as acp;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::{self, schema as wire};
use agent_client_protocol::v2::schema;
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;
use trama_core::external::ConfigOption;

use crate::process::{Transport, Wire};
use crate::routes::Routes;
use crate::{ConfigSetting, Outcome, config};

/// O `initialize` do Trama no ACP v1.
pub fn initialize_request() -> wire::InitializeRequest {
    let info = wire::Implementation::new("trama", env!("CARGO_PKG_VERSION")).title("Trama");
    let capabilities = wire::ClientCapabilities::new()
        .auth(wire::AuthCapabilities::new().terminal(true))
        .session(
            wire::ClientSessionCapabilities::new()
                .compaction(wire::CompactionCapabilities::new())
                .config_options(
                    wire::SessionConfigOptionsCapabilities::new()
                        .boolean(wire::BooleanConfigOptionCapabilities::new()),
                )
                .notices(wire::NoticeCapabilities::new()),
        )
        .subagents(wire::SubagentCapabilities::new())
        .plan(wire::PlanCapabilities::new())
        .elicitation(
            wire::ElicitationCapabilities::new()
                .form(wire::ElicitationFormCapabilities::new())
                .url(wire::ElicitationUrlCapabilities::new()),
        );
    wire::InitializeRequest::new(ProtocolVersion::V1)
        .client_info(info)
        .client_capabilities(capabilities)
}

/// A resposta do `initialize` do v1 no formato do v2: a versão do agente, os transportes MCP e os
/// métodos de login por terminal que ele anuncia, sem as outras capabilities do v2.
pub fn initialized(init: wire::InitializeResponse) -> schema::InitializeResponse {
    let info = init.agent_info.map_or_else(
        || schema::Implementation::new("agent", ""),
        |info| schema::Implementation::new(info.name, info.version),
    );
    let mcp = crate::mcp::Transports::v1(&init.agent_capabilities.mcp_capabilities);
    let capabilities =
        schema::AgentCapabilities::new().session(schema::SessionCapabilities::new().mcp(mcp));
    let methods = init
        .auth_methods
        .iter()
        .filter_map(terminal_method)
        .collect();
    schema::InitializeResponse::new(init.protocol_version, info)
        .capabilities(capabilities)
        .auth_methods(methods)
}

/// Um método de login por terminal do v1 no formato do v2; os outros tipos ficam de fora.
fn terminal_method(method: &wire::AuthMethod) -> Option<schema::AuthMethod> {
    let wire::AuthMethod::Terminal(terminal) = method else {
        return None;
    };
    let mut variables: Vec<_> = terminal
        .env
        .iter()
        .map(|(name, value)| schema::EnvVariable::new(name, value))
        .collect();
    variables.sort_by(|a, b| a.name.cmp(&b.name));
    Some(schema::AuthMethod::Terminal(
        schema::AuthMethodTerminal::new(terminal.id.0.to_string(), &terminal.name)
            .description(terminal.description.clone())
            .args(terminal.args.clone())
            .env(variables),
    ))
}

/// Fala o ACP v1 com o processo: os pedidos e as notificações do agente viram os do v2 e vão às
/// rotas.
pub async fn connect(
    transport: Transport,
    routes: Routes,
    ready: oneshot::Sender<Wire>,
) -> Result<(), acp::Error> {
    let translator = std::sync::Arc::new(Translator::default());
    let notifications = (routes.clone(), translator.clone());
    let permissions = routes.clone();
    let elicitations = routes;
    acp::Client
        .v1()
        .name("trama")
        .on_receive_request(
            async move |request: wire::RequestPermissionRequest,
                        responder: v1::Responder<wire::RequestPermissionResponse>,
                        _: v1::ConnectionTo<acp::Agent>| {
                if let Some((request, responder)) = permission(request, responder) {
                    permissions.permission(request, responder);
                }
                Ok(())
            },
            acp::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: schema::CreateElicitationRequest,
                        responder: v1::Responder<schema::CreateElicitationResponse>,
                        _: v1::ConnectionTo<acp::Agent>| {
                // O pedido e a resposta são iguais nas duas versões.
                if let Ok(responder) = responder.into_raw().into_protocol::<acp::V2>() {
                    elicitations.elicitation(request, responder);
                }
                Ok(())
            },
            acp::on_receive_request!(),
        )
        .on_receive_notification(
            async move |notification: acp::UntypedMessage, _: v1::ConnectionTo<acp::Agent>| {
                let (routes, translator) = &notifications;
                let (method, params) = notification.into_parts();
                let params = if method == crate::notifications::SESSION_UPDATE {
                    translator.session_update(params)
                } else {
                    Some(params)
                };
                if let Some(params) = params
                    && let Ok(notification) = acp::UntypedMessage::new(&method, params)
                {
                    routes.handle_notification(notification);
                }
                Ok(())
            },
            acp::on_receive_notification!(),
        )
        .connect_with(transport, async move |connection| {
            let _ = ready.send(Wire::V1(connection.clone(), translator));
            connection.incoming_closed().await;
            Ok(())
        })
        .await
}

/// O pedido de permissão do v1 no formato do v2, com a resposta convertida de volta. Um pedido
/// que não converte é respondido com erro pelo SDK.
fn permission(
    request: wire::RequestPermissionRequest,
    responder: v1::Responder<wire::RequestPermissionResponse>,
) -> Option<(
    schema::RequestPermissionRequest,
    acp::v2::Responder<schema::RequestPermissionResponse>,
)> {
    let mut value = serde_json::to_value(request).ok()?;
    let mut tool_call = value.get_mut("toolCall").map(Value::take)?;
    tool_call_content(tool_call.as_object_mut()?);
    let title = tool_call
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("O agente pede permissão para uma tool call")
        .to_owned();
    let object = value.as_object_mut()?;
    object.remove("toolCall");
    object.insert("title".to_owned(), json!(title));
    object.insert(
        "subject".to_owned(),
        json!({"type": "tool_call", "toolCall": tool_call}),
    );
    let request = serde_json::from_value(value).ok()?;
    let responder = responder
        .into_raw()
        .into_protocol::<acp::V2>()
        .ok()?
        .wrap_params(
            |_, response: Result<schema::RequestPermissionResponse, _>| {
                // A resposta tem o mesmo formato nas duas versões.
                response.and_then(|response| {
                    serde_json::to_value(response)
                        .and_then(serde_json::from_value)
                        .map_err(acp::Error::into_internal_error)
                })
            },
        );
    Some((request, responder))
}

/// O `session/new` do v1, com a lista de servidores MCP, que ele exige mesmo vazia.
pub fn new_session(
    cwd: std::path::PathBuf,
    servers: Vec<wire::McpServer>,
    meta: Option<Map<String, Value>>,
) -> wire::NewSessionRequest {
    wire::NewSessionRequest::new(cwd)
        .mcp_servers(servers)
        .meta(meta)
}

/// A resposta do `session/new` do v1: o id da sessão e as config options no formato do Trama.
pub fn session_opened(
    response: wire::NewSessionResponse,
) -> (schema::SessionId, Vec<ConfigOption>) {
    (
        schema::SessionId::new(response.session_id.to_string()),
        config_options(response.config_options.unwrap_or_default()),
    )
}

/// O `session/set_config_option` do v1.
pub fn set_config(
    session: &schema::SessionId,
    config_id: &str,
    setting: &ConfigSetting,
) -> wire::SetSessionConfigOptionRequest {
    let value = match setting {
        ConfigSetting::Select(value) => wire::SessionConfigOptionValue::value_id(value.clone()),
        ConfigSetting::Boolean(value) => wire::SessionConfigOptionValue::boolean(*value),
    };
    wire::SetSessionConfigOptionRequest::new(session.to_string(), config_id.to_owned(), value)
}

/// As config options do v1 no formato do Trama: o `id` do v1 é o `configId` do v2, e o `group`, o
/// `groupId`.
pub fn config_options(options: Vec<wire::SessionConfigOption>) -> Vec<ConfigOption> {
    let mut options = serde_json::to_value(options).unwrap_or_default();
    v2_config_options(&mut options);
    config::options(serde_json::from_value(options).unwrap_or_default())
}

/// O `session/prompt` do v1, com os blocos de texto em ordem e, depois deles, um `resource_link`
/// por arquivo citado.
pub fn prompt(
    session: &schema::SessionId,
    texts: Vec<String>,
    links: &[crate::ResourceLink],
) -> wire::PromptRequest {
    let links = links.iter().map(|link| {
        wire::ContentBlock::ResourceLink(wire::ResourceLink::new(&link.name, &link.uri))
    });
    let blocks = texts
        .into_iter()
        .map(wire::ContentBlock::from)
        .chain(links)
        .collect();
    wire::PromptRequest::new(session.to_string(), blocks)
}

/// O fim do turno pelo motivo de parada da resposta do `session/prompt`, como o do `idle` do v2
/// (G15): os motivos do v1 são os mesmos.
pub fn outcome(stop: wire::StopReason) -> Outcome {
    use schema::StopReason as V2;
    use wire::StopReason as V1;
    crate::session::outcome(match stop {
        V1::MaxTokens => Some(V2::MaxTokens),
        V1::MaxTurnRequests => Some(V2::MaxTurnRequests),
        V1::Refusal => Some(V2::Refusal),
        V1::Cancelled => Some(V2::Cancelled),
        // O `end_turn`; o v1 não ganha motivos novos.
        _ => None,
    })
}

/// O que a tradução lembra de cada sessão: a mensagem que os pedaços sem `messageId` continuam.
#[derive(Debug, Default)]
pub struct Translator(Mutex<Runs>);

#[derive(Debug, Default)]
struct Runs {
    next: u64,
    /// A mensagem aberta de cada sessão: o tipo do pedaço e o id que o Trama deu a ela.
    open: HashMap<String, (String, String)>,
}

impl Translator {
    /// Um prompt novo na sessão: o próximo pedaço abre outra mensagem.
    pub fn begin_prompt(&self, session: &schema::SessionId) {
        self.runs().open.remove(session.0.as_ref());
    }

    /// O `session/update` do v1 no formato do v2, ou `None` quando ele não tem equivalente.
    pub fn session_update(&self, mut params: Value) -> Option<Value> {
        let session = params.get("sessionId")?.as_str()?.to_owned();
        let update = params.get_mut("update")?.as_object_mut()?;
        let kind = update.get("sessionUpdate")?.as_str()?.to_owned();
        if CHUNKS.contains(&kind.as_str()) {
            if !update.contains_key("messageId") {
                let id = self.message_id(&session, &kind);
                update.insert("messageId".to_owned(), json!(id));
            }
        } else {
            self.runs().open.remove(&session);
            if !v2_update(&kind, update) {
                return None;
            }
        }
        Some(params)
    }

    /// O id da mensagem que o pedaço continua, ou de uma nova.
    fn message_id(&self, session: &str, kind: &str) -> String {
        let mut runs = self.runs();
        if let Some((open, id)) = runs.open.get(session)
            && open == kind
        {
            return id.clone();
        }
        runs.next += 1;
        let id = format!("v1-message-{}", runs.next);
        runs.open
            .insert(session.to_owned(), (kind.to_owned(), id.clone()));
        drop(runs);
        id
    }

    fn runs(&self) -> std::sync::MutexGuard<'_, Runs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Os pedaços de mensagem, que no v2 levam o `messageId`.
const CHUNKS: [&str; 3] = [
    "user_message_chunk",
    "agent_message_chunk",
    "agent_thought_chunk",
];

/// Converte no lugar um update que não é pedaço de mensagem. `false` quando ele não tem
/// equivalente no v2.
fn v2_update(kind: &str, update: &mut Map<String, Value>) -> bool {
    match kind {
        "tool_call" | "tool_call_update" => {
            update.insert("sessionUpdate".to_owned(), json!("tool_call_update"));
            tool_call_content(update);
        }
        "plan" => {
            let entries = update.remove("entries").unwrap_or_else(|| json!([]));
            update.insert("sessionUpdate".to_owned(), json!("plan_update"));
            update.insert(
                "plan".to_owned(),
                json!({"type": "items", "planId": "plan", "entries": entries}),
            );
        }
        "available_commands_update" => {
            if let Some(commands) = update.get_mut("availableCommands") {
                v2_commands(commands);
            }
        }
        "config_option_update" => {
            if let Some(options) = update.get_mut("configOptions") {
                v2_config_options(options);
            }
        }
        "current_mode_update" => return false,
        _ => {}
    }
    true
}

/// O conteúdo de uma tool call do v1 no formato do v2: o diff de um arquivo vira a mudança dele e
/// um patch com o arquivo inteiro.
fn tool_call_content(call: &mut Map<String, Value>) {
    let Some(content) = call.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    for item in content {
        if item.get("type").and_then(Value::as_str) != Some("diff") {
            continue;
        }
        let path = item.get("path").and_then(Value::as_str).unwrap_or_default();
        let old = item.get("oldText").and_then(Value::as_str);
        let new = item
            .get("newText")
            .and_then(Value::as_str)
            .unwrap_or_default();
        *item = json!({
            "type": "diff",
            "changes": [{"operation": if old.is_some() { "modify" } else { "add" }, "path": path}],
            "patch": {"format": "git_patch", "text": whole_file_patch(path, old, new)},
        });
    }
}

/// O patch que troca o arquivo inteiro: `old` sai, `new` entra.
fn whole_file_patch(path: &str, old: Option<&str>, new: &str) -> String {
    let old_lines: Vec<&str> = old.map(|old| old.lines().collect()).unwrap_or_default();
    let new_lines: Vec<&str> = new.lines().collect();
    let range = |lines: &[&str]| match lines.len() {
        0 => "0,0".to_owned(),
        count => format!("1,{count}"),
    };
    let source = if old.is_some() {
        format!("a{path}")
    } else {
        "/dev/null".to_owned()
    };
    let mut patch = format!(
        "--- {source}\n+++ b{path}\n@@ -{} +{} @@\n",
        range(&old_lines),
        range(&new_lines)
    );
    for line in old_lines {
        let _ = writeln!(patch, "-{line}");
    }
    for line in new_lines {
        let _ = writeln!(patch, "+{line}");
    }
    patch
}

/// Os comandos do v1 no formato do v2, que marca o tipo do comando e da entrada.
fn v2_commands(commands: &mut Value) {
    for command in commands
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        command.entry("type").or_insert_with(|| json!("command"));
        if let Some(input) = command.get_mut("input").and_then(Value::as_object_mut) {
            input.entry("type").or_insert_with(|| json!("text"));
        }
    }
}

/// As config options do v1 no formato do v2: `id` vira `configId`, e o `group` de cada grupo de
/// escolhas, `groupId`.
fn v2_config_options(options: &mut Value) {
    for option in options
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        rename(option, "id", "configId");
        for group in option
            .get_mut("options")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if let Some(group) = group.as_object_mut() {
                rename(group, "group", "groupId");
            }
        }
    }
}

fn rename(object: &mut Map<String, Value>, from: &str, to: &str) {
    if let Some(value) = object.remove(from) {
        object.insert(to.to_owned(), value);
    }
}
