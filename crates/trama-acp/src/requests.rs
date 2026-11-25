//! Os pedidos do agente a quem chama, no meio de um turno: permissão (G12) e elicitation (G13).
//!
//! Cada pedido chega como um evento do turno, com um [`RequestId`]. Quem chama responde pelo
//! [`Replies`] do turno. Os pedidos que ainda esperam quando o turno termina ou é cancelado são
//! interrompidos: o agente recebe a dispensa.

use crate::{SessionId, TerminalId, ToolCallId};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol::v2::{self, schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::task::{AbortHandle, JoinSet};
use trama_core::external::ToolCallPatch;

use crate::updates;

/// O id de um pedido do agente, como veio no fio. É único entre os pedidos abertos do agente.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(formatter, "{number}"),
            Self::Text(text) => write!(formatter, "`{text}`"),
        }
    }
}

impl From<&schema::RequestId> for RequestId {
    fn from(id: &schema::RequestId) -> Self {
        match id {
            schema::RequestId::Number(number) => Self::Number(*number),
            schema::RequestId::Str(text) => Self::Text(text.clone()),
        }
    }
}

/// Um pedido de permissão do agente. As opções são as que o agente oferece; não há política
/// automática, e o "sempre" fica com o agente (G12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: RequestId,
    /// A sessão que pede: a do turno ou a de um subagente dela.
    pub session_id: SessionId,
    /// O que o agente quer fazer, para a pessoa ler.
    pub title: String,
    pub description: Option<String>,
    /// Sobre o que é o pedido, quando o agente diz.
    pub subject: Option<PermissionSubject>,
    /// As opções, na ordem do agente.
    pub options: Vec<PermissionOption>,
}

/// Sobre o que é um pedido de permissão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionSubject {
    /// Uma tool call, com os campos que o agente mandou junto do pedido.
    ToolCall(ToolCallPatch),
    /// Um comando de terminal.
    Command {
        command: String,
        /// O diretório absoluto em que o comando rodaria.
        cwd: std::path::PathBuf,
        tool_call_id: Option<ToolCallId>,
        terminal_id: Option<TerminalId>,
    },
}

/// Uma opção de um pedido de permissão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionOption {
    /// O id que volta ao agente quando a pessoa escolhe a opção.
    pub option_id: String,
    pub name: String,
    pub kind: PermissionKind,
}

/// O tipo de uma opção de permissão.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    /// Um tipo que o Trama não conhece. A opção vale do mesmo jeito.
    Other,
}

/// A resposta de quem chama a um pedido de permissão.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionAnswer {
    /// A opção escolhida, pelo id.
    Selected(String),
    /// A pessoa fechou o pedido sem escolher. O agente recebe `cancelled`, e o turno segue.
    Dismissed,
}

/// Uma pergunta estruturada do agente no meio do turno (G13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElicitationRequest {
    pub id: RequestId,
    /// A sessão que pergunta: a do turno ou a de um subagente dela.
    pub session_id: SessionId,
    /// A tool call que precisa da resposta, quando o agente diz.
    pub tool_call_id: Option<ToolCallId>,
    /// O que o agente pergunta, para a pessoa ler.
    pub message: String,
    pub mode: ElicitationMode,
}

/// Como a pessoa responde a uma elicitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElicitationMode {
    /// Um formulário, com o JSON Schema dos campos.
    Form { schema: Value },
    /// Uma página que a pessoa abre. Aceitar não quer dizer que ela terminou: o agente avisa com
    /// um [`TurnEvent::ElicitationComplete`](crate::TurnEvent::ElicitationComplete).
    Url { elicitation_id: String, url: String },
}

/// A resposta de quem chama a uma elicitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ElicitationAnswer {
    /// A pessoa respondeu: os campos do formulário, ou nada numa url.
    Accept(Option<Map<String, Value>>),
    /// A pessoa recusou.
    Decline,
    /// A pessoa fechou a pergunta sem responder.
    Cancel,
}

/// Por que uma resposta não foi ao agente.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReplyError {
    /// O pedido já foi respondido ou interrompido, ou nunca existiu.
    #[error("o pedido {id} do agente não está mais aberto")]
    NotPending { id: RequestId },
    /// A resposta é de outro tipo de pedido.
    #[error("o pedido {id} do agente não é de {expected}")]
    WrongKind {
        id: RequestId,
        expected: &'static str,
    },
    /// A opção não está entre as que o agente ofereceu. O pedido segue aberto.
    #[error("a opção `{option_id}` não está entre as que o agente ofereceu no pedido {id}")]
    UnknownOption { id: RequestId, option_id: String },
    /// A conexão com o agente caiu antes da resposta.
    #[error("a conexão com o agente caiu antes da resposta ao pedido {id}")]
    Disconnected { id: RequestId },
}

/// Responde aos pedidos do agente no turno ou no canal da sessão. Os clones respondem aos mesmos
/// pedidos.
#[derive(Debug, Clone)]
pub struct Replies {
    pub(crate) pending: Pending,
    pub(crate) scope: Option<Arc<()>>,
}

impl Replies {
    /// Se este pedido ainda pode ser respondido por este canal.
    pub fn is_pending(&self, id: &RequestId) -> bool {
        self.pending.lock().requests.get(id).is_some_and(|request| {
            self.scope
                .as_ref()
                .is_none_or(|scope| Arc::ptr_eq(scope, &request.identity))
        })
    }

    /// Responde a um pedido de permissão. Uma opção que o agente não ofereceu é recusada antes de
    /// ir ao agente, e o pedido segue aberto.
    pub fn permission(&self, id: &RequestId, answer: PermissionAnswer) -> Result<(), ReplyError> {
        let (channel, outcome) = self.pending.take(id, self.scope.as_ref(), |channel| {
            let ResponseChannel::Permission { options, .. } = channel else {
                return Err(ReplyError::WrongKind {
                    id: id.clone(),
                    expected: "permissão",
                });
            };
            match answer {
                PermissionAnswer::Selected(option_id) => {
                    if !options.contains(&option_id) {
                        return Err(ReplyError::UnknownOption {
                            id: id.clone(),
                            option_id,
                        });
                    }
                    Ok(schema::RequestPermissionOutcome::Selected(
                        schema::SelectedPermissionOutcome::new(option_id),
                    ))
                }
                PermissionAnswer::Dismissed => Ok(schema::CancelledPermissionOutcome::new().into()),
            }
        })?;
        let ResponseChannel::Permission { responder, .. } = channel else {
            unreachable!("o tipo do pedido foi conferido acima");
        };
        responder
            .respond(schema::RequestPermissionResponse::new(outcome))
            .map_err(|_| ReplyError::Disconnected { id: id.clone() })
    }

    /// Responde a uma elicitation.
    pub fn elicitation(&self, id: &RequestId, answer: ElicitationAnswer) -> Result<(), ReplyError> {
        let (channel, ()) =
            self.pending
                .take(id, self.scope.as_ref(), |channel| match channel {
                    ResponseChannel::Permission { .. } => Err(ReplyError::WrongKind {
                        id: id.clone(),
                        expected: "elicitation",
                    }),
                    ResponseChannel::Elicitation(_) => Ok(()),
                })?;
        let ResponseChannel::Elicitation(responder) = channel else {
            unreachable!("o tipo do pedido foi conferido acima");
        };
        let action = match answer {
            ElicitationAnswer::Accept(content) => {
                let content = content.map(|content| {
                    content
                        .into_iter()
                        .map(|(field, value)| (field, content_value(value)))
                        .collect::<BTreeMap<_, _>>()
                });
                schema::ElicitationAcceptAction::new()
                    .content(content)
                    .into()
            }
            ElicitationAnswer::Decline => schema::ElicitationAction::Decline,
            ElicitationAnswer::Cancel => schema::ElicitationAction::Cancel,
        };
        responder
            .respond(schema::CreateElicitationResponse::new(action))
            .map_err(|_| ReplyError::Disconnected { id: id.clone() })
    }
}

/// O valor de um campo de formulário no tipo que o ACP manda.
fn content_value(value: Value) -> schema::ElicitationContentValue {
    serde_json::from_value(value.clone()).unwrap_or(schema::ElicitationContentValue::Other(value))
}

/// Os pedidos abertos de um turno, que o turno e os [`Replies`] dele dividem.
#[derive(Debug, Clone, Default)]
pub struct Pending(Arc<Mutex<PendingRequests>>);

#[derive(Debug, Default)]
pub struct PendingRequests {
    /// Depois do fim do turno, nenhum pedido entra.
    closed: bool,
    requests: HashMap<RequestId, PendingRequest>,
}

#[derive(Debug)]
struct PendingRequest {
    identity: Arc<()>,
    kind: ResponseChannel,
    /// A espera pela desistência do agente, que sai quando o pedido fecha.
    watcher: AbortHandle,
}

#[derive(Debug)]
pub enum ResponseChannel {
    Permission {
        /// Os ids das opções que o agente ofereceu.
        options: Vec<String>,
        responder: v2::Responder<schema::RequestPermissionResponse>,
    },
    Elicitation(v2::Responder<schema::CreateElicitationResponse>),
}

impl ResponseChannel {
    /// O sinal de que o agente desistiu do pedido.
    pub(crate) fn cancellation(&self) -> agent_client_protocol::RequestCancellation {
        match self {
            Self::Permission { responder, .. } => responder.cancellation(),
            Self::Elicitation(responder) => responder.cancellation(),
        }
    }

    /// Fecha o pedido sem a resposta de quem chama: a permissão vai como dispensada, e a
    /// elicitation como cancelada.
    pub(crate) fn interrupt(self) {
        let answered = match self {
            Self::Permission { responder, .. } => {
                responder.respond(schema::RequestPermissionResponse::new(
                    schema::CancelledPermissionOutcome::new().into(),
                ))
            }
            Self::Elicitation(responder) => responder.respond(
                schema::CreateElicitationResponse::new(schema::ElicitationAction::Cancel),
            ),
        };
        if let Err(error) = answered {
            tracing::debug!("could not interrupt an ACP request: {error}");
        }
    }
}

impl Pending {
    /// O canal fica ligado a esta ocorrência do pedido, mesmo se o agente reutilizar o id.
    pub(crate) fn replies_for(&self, id: &RequestId) -> Replies {
        let identity = self
            .lock()
            .requests
            .get(id)
            .map(|request| Arc::clone(&request.identity));
        Replies {
            pending: self.clone(),
            scope: Some(identity.unwrap_or_default()),
        }
    }

    /// Valida e retira a resposta sob a mesma guarda, antes de encerrar sua espera.
    fn take<T>(
        &self,
        id: &RequestId,
        scope: Option<&Arc<()>>,
        validate: impl FnOnce(&ResponseChannel) -> Result<T, ReplyError>,
    ) -> Result<(ResponseChannel, T), ReplyError> {
        let mut pending = self.lock();
        let request = pending
            .requests
            .get(id)
            .ok_or_else(|| ReplyError::NotPending { id: id.clone() })?;
        if scope.is_some_and(|scope| !Arc::ptr_eq(scope, &request.identity)) {
            return Err(ReplyError::NotPending { id: id.clone() });
        }
        let value = validate(&request.kind)?;
        let request = pending
            .requests
            .remove(id)
            .ok_or_else(|| ReplyError::NotPending { id: id.clone() })?;
        drop(pending);
        request.watcher.abort();
        Ok((request.kind, value))
    }

    /// Acompanha a desistência do agente e mantém o pedido respondível enquanto aberto.
    pub(crate) fn track(
        &self,
        id: RequestId,
        kind: ResponseChannel,
        withdrawals: &mut JoinSet<(RequestId, agent_client_protocol::RequestCancellation)>,
    ) -> bool {
        let cancellation = kind.cancellation();
        let watched = id.clone();
        let watcher = withdrawals.spawn(async move {
            cancellation.cancelled().await;
            (watched, cancellation)
        });
        self.open(id, kind, watcher)
    }

    /// Abre o pedido `id`. Depois do fim do turno, o pedido é interrompido na hora.
    pub(crate) fn open(&self, id: RequestId, kind: ResponseChannel, watcher: AbortHandle) -> bool {
        let mut table = self.lock();
        if table.closed {
            drop(table);
            watcher.abort();
            kind.interrupt();
            return false;
        }
        table.requests.insert(
            id,
            PendingRequest {
                identity: Arc::new(()),
                kind,
                watcher,
            },
        );
        true
    }

    /// Interrompe o pedido `id`, se ele ainda espera resposta.
    pub(crate) fn interrupt(&self, id: &RequestId) -> bool {
        let open = self.lock().requests.remove(id);
        open.map(|open| {
            open.watcher.abort();
            open.kind.interrupt();
        })
        .is_some()
    }

    /// Interrompe todos os pedidos abertos. Com `close`, nenhum pedido entra mais.
    pub(crate) fn interrupt_all(&self, close: bool) {
        let open: Vec<_> = {
            let mut table = self.lock();
            table.closed |= close;
            table.requests.drain().map(|(_, open)| open).collect()
        };
        for open in open {
            open.watcher.abort();
            open.kind.interrupt();
        }
    }

    fn lock(&self) -> MutexGuard<'_, PendingRequests> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// O pedido de permissão do agente no formato do Trama.
pub fn permission(id: RequestId, request: schema::RequestPermissionRequest) -> PermissionRequest {
    use schema::PermissionOptionKind as Kind;
    let subject = request.subject.and_then(|subject| match subject {
        schema::RequestPermissionSubject::ToolCall(subject) => Some(PermissionSubject::ToolCall(
            updates::tool_call(subject.tool_call),
        )),
        schema::RequestPermissionSubject::Command(command) => Some(PermissionSubject::Command {
            command: command.command,
            cwd: command.cwd.0,
            tool_call_id: command.tool_call_id.map(|id| id.to_string().into()),
            terminal_id: command.terminal_id.map(|id| id.to_string().into()),
        }),
        _ => {
            tracing::warn!("skipped the subject of a permission request the Trama does not show");
            None
        }
    });
    let options = request
        .options
        .into_iter()
        .map(|option| PermissionOption {
            option_id: option.option_id.to_string(),
            name: option.name,
            kind: match option.kind {
                Kind::AllowOnce => PermissionKind::AllowOnce,
                Kind::AllowAlways => PermissionKind::AllowAlways,
                Kind::RejectOnce => PermissionKind::RejectOnce,
                Kind::RejectAlways => PermissionKind::RejectAlways,
                _ => PermissionKind::Other,
            },
        })
        .collect();
    PermissionRequest {
        id,
        session_id: request.session_id.to_string().into(),
        title: request.title,
        description: request.description,
        subject,
        options,
    }
}

/// A elicitation do agente no formato do Trama, quando ela é de uma sessão e num modo que o
/// Trama mostra.
pub fn elicitation(
    id: RequestId,
    request: schema::CreateElicitationRequest,
) -> Option<ElicitationRequest> {
    let (scope, mode) = match request.mode {
        schema::ElicitationMode::Form(form) => (
            form.scope,
            ElicitationMode::Form {
                schema: serde_json::to_value(form.requested_schema).unwrap_or_default(),
            },
        ),
        schema::ElicitationMode::Url(url) => (
            url.scope,
            ElicitationMode::Url {
                elicitation_id: url.elicitation_id.to_string(),
                url: url.url,
            },
        ),
        _ => return None,
    };
    let schema::ElicitationScope::Session(scope) = scope else {
        return None;
    };
    Some(ElicitationRequest {
        id,
        session_id: scope.session_id.to_string().into(),
        tool_call_id: scope.tool_call_id.map(|id| id.to_string().into()),
        message: request.message,
        mode,
    })
}
