//! O servidor MCP `trama-env` dos agentes ACP (R14, J37): um processo stdio do próprio `trama`,
//! que o agente sobe com a thread nos argumentos, e que expõe a ele as tools de leitura, edição,
//! busca e terminal com o parâmetro `environment`.
//!
//! A sessão ACP só recebe servidores no `session/new` e no `session/resume`, e a sessão viva é
//! reaproveitada entre turnos: o servidor vive mais que um turno. Por isso, a cada chamada, ele lê
//! no banco o turno aberto da thread e os ambientes que o prompt dele citou. Fora de um turno que
//! cite um ambiente remoto, a chamada falha dizendo isso, sem rodar nada.
//!
//! A chamada roda como uma tool do turno de provider: num ambiente remoto, pelo `trama-remote`
//! sobre a mestra que a conferência do turno abriu, com a redação remota e a local na chegada, e os
//! hooks do Trama em volta, na instância, com o cwd no checkout local. A saída volta ao agente já
//! redigida, e o que o agente grava dela chega ao banco pela sessão ACP.
//!
//! O protocolo é o do MCP por stdio: JSON-RPC, uma mensagem por linha.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use trama_core::ThreadId;
use trama_llm::CancellationToken;
use trama_remote_protocol::code::{INVALID_PARAMS, METHOD_NOT_FOUND, PARSE_ERROR};

use super::{LOCAL_MACHINE, PARAMETER};
use crate::runtime::Inner;
use crate::tools::{
    NestedInstructions, Pages, TerminalContext, TerminalSettings, ToolContext, ToolOutput, ToolSet,
};
use crate::{Runtime, RuntimeError};

/// O nome do servidor na sessão ACP: o agente vê as tools como `mcp__trama-env__<tool>`.
pub const SERVER_NAME: &str = "trama-env";

/// O subcomando escondido do `trama` que serve o `trama-env`, seguido do id da thread.
pub const SERVER_SUBCOMMAND: &str = "env-mcp";

/// A versão do MCP que o servidor fala quando o cliente não pede outra.
const PROTOCOL_VERSION: &str = "2025-06-18";

/// O que o servidor diz ao agente no `initialize`.
const INSTRUCTIONS: &str = "Trama's environments: these tools run in the environments that the \
open turn's prompt cites, like `@vps`, through Trama. Pass `environment` with `@localmachine` or a \
cited environment; without it, a call runs in the turn's main environment. Outside a turn that \
cites an environment, every call fails.";

/// As chamadas em andamento, pelo id do pedido, para o `notifications/cancelled`.
type Running = Arc<Mutex<HashMap<String, CancellationToken>>>;

impl Runtime {
    /// Serve o `trama-env` da thread pelo stdin e pelo stdout do processo, como o subcomando
    /// escondido do `trama`, até o stdin fechar.
    pub async fn serve_environment_stdio(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.serve_environment_tools(thread, tokio::io::stdin(), tokio::io::stdout())
            .await
    }

    /// Serve o `trama-env` da thread pelo `input` e pelo `output` até o `input` fechar. As
    /// chamadas rodam em paralelo; quando o `input` fecha, as que ainda rodam são canceladas e
    /// respondem antes de o servidor sair.
    pub async fn serve_environment_tools<R, W>(
        &self,
        thread: ThreadId,
        input: R,
        output: W,
    ) -> Result<(), RuntimeError>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (sender, receiver) = mpsc::unbounded_channel::<Value>();
        let writer = tokio::spawn(write_all(output, receiver));
        let tools = Arc::new(ToolSet::environments());
        let running: Running = Arc::default();
        let mut calls = JoinSet::new();
        let mut lines = BufReader::new(input).lines();
        while let Some(line) = lines.next_line().await.map_err(broken)? {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                let _ = sender.send(failure(&Value::Null, PARSE_ERROR, "Parse error"));
                continue;
            };
            let method = message["method"].as_str().unwrap_or_default().to_owned();
            let Some(id) = message.get("id").cloned() else {
                if method == "notifications/cancelled" {
                    cancel(&running, &message["params"]["requestId"]);
                }
                continue;
            };
            let answer = match method.as_str() {
                "initialize" => answer(&id, initialized(&message["params"])),
                "ping" => answer(&id, json!({})),
                "tools/list" => answer(&id, listed(&tools)),
                "tools/call" => {
                    let cancel = CancellationToken::new();
                    lock(&running).insert(id.to_string(), cancel.clone());
                    let call = Call {
                        runtime: self.clone(),
                        thread,
                        tools: Arc::clone(&tools),
                        running: Arc::clone(&running),
                        cancel,
                    };
                    let sender = sender.clone();
                    calls.spawn(async move {
                        let _ = sender.send(call.answer(id, &message["params"]).await);
                    });
                    continue;
                }
                _ => failure(
                    &id,
                    METHOD_NOT_FOUND,
                    &format!("Method not found: {method}"),
                ),
            };
            let _ = sender.send(answer);
        }
        for token in lock(&running).values() {
            token.cancel();
        }
        while calls.join_next().await.is_some() {}
        drop(sender);
        writer
            .await
            .map_err(|error| RuntimeError::Environments(error.to_string()))??;
        Ok(())
    }
}

/// Uma chamada de tool do agente.
struct Call {
    runtime: Runtime,
    thread: ThreadId,
    tools: Arc<ToolSet>,
    running: Running,
    cancel: CancellationToken,
}

impl Call {
    /// A resposta ao `tools/call`: o resultado da tool, que pode ser um erro dela.
    async fn answer(self, id: Value, params: &Value) -> Value {
        let Some(name) = params["name"].as_str() else {
            lock(&self.running).remove(&id.to_string());
            return failure(&id, INVALID_PARAMS, "tools/call needs the tool name");
        };
        let input = match &params["arguments"] {
            Value::Null => json!({}),
            arguments => arguments.clone(),
        };
        let output = match self.run(name, &id, input).await {
            Ok(output) => output,
            Err(error) => ToolOutput::error(format!("Trama could not run the call: {error}")),
        };
        lock(&self.running).remove(&id.to_string());
        answer(
            &id,
            json!({
                "content": [{"type": "text", "text": output.content}],
                "isError": output.is_error,
            }),
        )
    }

    async fn run(&self, name: &str, id: &Value, input: Value) -> Result<ToolOutput, RuntimeError> {
        let Some(tool) = self.tools.get(name).cloned() else {
            return Ok(ToolOutput::error(format!(
                "There is no tool named `{name}` in {SERVER_NAME}."
            )));
        };
        let inner = &self.runtime.inner;
        let thread = self.thread;
        let (turn, place, checkout, parent) = inner
            .db
            .run(move |db| {
                Ok((
                    db.open_turn(thread)?,
                    crate::system_prompt::place(db, thread)?,
                    db.thread(thread)?.checkout_id,
                    db.native_child(thread)?.map(|child| child.parent),
                ))
            })
            .await?;
        let Some(turn) = turn else {
            return Ok(ToolOutput::error(uncited()));
        };
        let environments = self.runtime.turn_environments(&turn).await?;
        if environments.remotes().next().is_none() {
            return Ok(ToolOutput::error(uncited()));
        }
        let redactions = crate::runtime::refresh_redaction(inner, checkout).await?;
        let settings = inner.live_settings(place.workspace_root.as_deref())?;
        let terminal = TerminalSettings::read(&settings)?;
        let context = ToolContext {
            workspace_root: place
                .workspace_root
                .clone()
                .unwrap_or_else(|| place.root.clone()),
            root: place.root.clone(),
            members: Vec::new(),
            attached: Vec::new(),
            attachment_files: None,
            start: None,
            external_edits: None,
            instructions: NestedInstructions::default(),
            pages: Pages::new(inner.db.clone(), thread, turn.id),
            threads: None,
            cancel: self.cancel.clone(),
            terminal: TerminalContext {
                home: inner.home.clone(),
                temp: inner.temp_dir.clone(),
                settings: terminal,
                background: None,
            },
            settings: None,
            skills: None,
            hooks: hooks(inner, &settings, thread, &place.root)
                .map(|hooks| hooks.in_child_of(parent)),
            redactions: redactions.clone(),
            environments: Arc::new(environments),
            machine: None,
            isolation: None,
        };
        let id = format!("{SERVER_NAME}-{}", id_text(id));
        Ok(crate::redaction::CURRENT
            .scope(
                redactions,
                crate::tools::call_alone(tool, name, &id, input, context),
            )
            .await)
    }
}

/// Os hooks do Trama que valem no checkout da thread; `None` sem nenhum.
fn hooks(
    inner: &Inner,
    settings: &crate::Settings,
    thread: ThreadId,
    root: &std::path::Path,
) -> Option<crate::hooks::Hooks> {
    let list = crate::hooks::list(settings, inner.home.as_deref(), Some(root));
    for problem in &list.problems {
        tracing::warn!(%problem, "hook left out of a trama-env call");
    }
    // Os avisos de hook não têm quem os mostre: o turno é do agente, em outro processo.
    let (events, _) = mpsc::unbounded_channel();
    crate::hooks::Hooks::new(
        inner,
        Arc::new(list.catalog),
        thread,
        root.to_path_buf(),
        events,
        Arc::default(),
    )
}

/// O erro de uma chamada fora de um turno que cite um ambiente remoto.
fn uncited() -> String {
    format!(
        "No environment was cited in the open turn of this thread, so the call did not run. \
         {SERVER_NAME} reaches only the environments that the turn's prompt cites, like `@vps`; \
         use your own tools for `@{LOCAL_MACHINE}`."
    )
}

/// O texto do id do pedido, sem as aspas de um id em texto.
fn id_text(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_owned)
}

/// Cancela a chamada do pedido `id`, se ela ainda roda.
fn cancel(running: &Running, id: &Value) {
    if let Some(token) = lock(running).get(&id.to_string()) {
        token.cancel();
    }
}

fn lock(running: &Running) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
    running.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A resposta ao `initialize`, na versão que o cliente pede.
fn initialized(params: &Value) -> Value {
    let version = params["protocolVersion"]
        .as_str()
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

/// As tools no formato do `tools/list`, cada uma com o `environment`.
fn listed(tools: &ToolSet) -> Value {
    let tools: Vec<Value> = tools
        .definitions()
        .into_iter()
        .map(|definition| {
            json!({
                "name": definition.name,
                "description": definition.description,
                "inputSchema": definition.input_schema,
            })
        })
        .collect();
    debug_assert!(
        tools
            .iter()
            .all(|tool| tool["inputSchema"]["properties"][PARAMETER].is_object())
    );
    json!({"tools": tools})
}

fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// O stdio do servidor que falhou.
fn broken(error: std::io::Error) -> RuntimeError {
    RuntimeError::Environments(format!("o stdio do {SERVER_NAME} falhou: {error}"))
}

/// Escreve cada mensagem numa linha, na ordem em que chegam, até o canal fechar.
async fn write_all<W: AsyncWrite + Unpin>(
    mut output: W,
    mut messages: mpsc::UnboundedReceiver<Value>,
) -> Result<(), RuntimeError> {
    while let Some(message) = messages.recv().await {
        let mut line = message.to_string();
        line.push('\n');
        output.write_all(line.as_bytes()).await.map_err(broken)?;
        output.flush().await.map_err(broken)?;
    }
    Ok(())
}
