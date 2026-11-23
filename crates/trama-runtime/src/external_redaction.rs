//! A redaction do turno de um agente ACP (J17): as mensagens do agente e os cards de tool call
//! saem redigidos antes do evento ao consumidor e da resposta gravada.
//!
//! O texto que chega aos pedaços, como o das mensagens, o do resumo de uma compactação e a saída
//! de um terminal, passa pelo redator incremental de cada mensagem ou terminal, e um segredo
//! partido entre duas notificações sai como um marcador só. O resto de cada evento, como o título,
//! o input, a saída e as seções de um card, chega inteiro e é redigido inteiro.
//!
//! Os pedidos de permissão e de elicitation do agente (J52) chegam inteiros e saem redigidos
//! inteiros: o título, a descrição, o comando, o card, o nome de cada opção, a mensagem, os campos
//! do formulário e a página. Os ids, que voltam ao agente com a resposta, ficam como vieram.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use trama_acp::{
    ElicitationMode, ElicitationRequest, PermissionOption, PermissionRequest, PermissionSubject,
};
use trama_core::Redactions;
use trama_core::external::{
    Command, CompactionPatch, ConfigOption, ExternalContent, ExternalEvent, MessageKind, Notice,
    Patch, Plan, PlanContent, SessionMessagePatch, SubagentPatch, TerminalId, TerminalPatch,
    ToolCallPatch, ToolCallSection,
};
use trama_core::redaction::REDACTED;
use trama_core::redaction::{ByteStream, Stream};

/// O texto que chega aos pedaços, pelo que ele monta.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Message {
        kind: MessageKind,
        message_id: String,
    },
    Compaction(String),
    SessionMessage(String),
}

/// Os redatores do texto e dos terminais abertos de um turno, na ordem em que abriram.
#[derive(Debug)]
pub struct ExternalRedaction {
    redactions: Redactions,
    pieces: Vec<(Piece, Stream)>,
    terminals: Vec<(TerminalId, ByteStream)>,
}

impl ExternalRedaction {
    pub const fn new(redactions: Redactions) -> Self {
        Self {
            redactions,
            pieces: Vec::new(),
            terminals: Vec::new(),
        }
    }

    /// Os eventos que saem no lugar de `event`, redigidos: antes dele, o que os pedaços de texto
    /// que ele fecha seguravam.
    pub fn apply(&mut self, event: ExternalEvent) -> Vec<ExternalEvent> {
        match event {
            ExternalEvent::MessageChunk {
                kind,
                message_id,
                content,
            } => self.chunk(Piece::Message { kind, message_id }, content),
            ExternalEvent::CompactionSummary {
                compaction_id,
                content,
            } => self.chunk(Piece::Compaction(compaction_id), content),
            ExternalEvent::SessionMessageChunk {
                message_id,
                content,
            } => self.chunk(Piece::SessionMessage(message_id), content),
            ExternalEvent::TerminalOutput { terminal_id, data } => {
                let open = self.terminals.iter().position(|(id, _)| *id == terminal_id);
                let at = open.unwrap_or_else(|| {
                    let stream = self.redactions.byte_stream();
                    self.terminals.push((terminal_id.clone(), stream));
                    self.terminals.len() - 1
                });
                let data = self.terminals[at].1.push(&data);
                if data.is_empty() {
                    return Vec::new();
                }
                vec![ExternalEvent::TerminalOutput { terminal_id, data }]
            }
            ExternalEvent::Terminal(patch) => {
                let mut events = self.close_pieces(false);
                events.extend(self.terminal(patch));
                events
            }
            other => {
                let mut events = self.close_pieces(false);
                events.push(self.whole(other));
                events
            }
        }
    }

    /// O fim do turno: solta o que cada pedaço e cada terminal seguravam. No cancelamento e na
    /// falha, o começo de um valor que ficou preso vira o marcador dele.
    pub fn finish(&mut self, aborted: bool) -> Vec<ExternalEvent> {
        let mut events = self.close_pieces(aborted);
        let terminals = std::mem::take(&mut self.terminals);
        events.extend(
            terminals
                .into_iter()
                .filter_map(|(terminal_id, mut stream)| {
                    let data = if aborted {
                        stream.abort()
                    } else {
                        stream.finish()
                    };
                    (!data.is_empty())
                        .then_some(ExternalEvent::TerminalOutput { terminal_id, data })
                }),
        );
        events
    }

    fn chunk(&mut self, piece: Piece, content: ExternalContent) -> Vec<ExternalEvent> {
        let mut events = self.close_except(&piece);
        let ExternalContent::Text { text } = content else {
            events.extend(self.close_one(&piece, false));
            events.push(piece.event(self.contents(content)));
            return events;
        };
        let open = self.pieces.iter().position(|(open, _)| *open == piece);
        let at = open.unwrap_or_else(|| {
            let stream = self.redactions.stream();
            self.pieces.push((piece.clone(), stream));
            self.pieces.len() - 1
        });
        let text = self.pieces[at].1.push(&text);
        if !text.is_empty() {
            events.push(piece.event(ExternalContent::Text { text }));
        }
        events
    }

    fn close_except(&mut self, kept: &Piece) -> Vec<ExternalEvent> {
        let others: Vec<Piece> = self
            .pieces
            .iter()
            .map(|(piece, _)| piece)
            .filter(|piece| *piece != kept)
            .cloned()
            .collect();
        others
            .iter()
            .filter_map(|piece| self.close_one(piece, false))
            .collect()
    }

    fn close_pieces(&mut self, aborted: bool) -> Vec<ExternalEvent> {
        let all: Vec<Piece> = self.pieces.iter().map(|(piece, _)| piece.clone()).collect();
        all.iter()
            .filter_map(|piece| self.close_one(piece, aborted))
            .collect()
    }

    fn close_one(&mut self, piece: &Piece, aborted: bool) -> Option<ExternalEvent> {
        let at = self.pieces.iter().position(|(open, _)| open == piece)?;
        let (_, mut stream) = self.pieces.remove(at);
        let text = if aborted {
            stream.abort()
        } else {
            stream.finish()
        };
        (!text.is_empty()).then(|| piece.event(ExternalContent::Text { text }))
    }

    /// O patch de um terminal, com o comando e a saída redigidos. Uma saída inteira descarta o
    /// que o redator do terminal segurava; o fim do comando o solta.
    fn terminal(&mut self, mut patch: TerminalPatch) -> Vec<ExternalEvent> {
        let mut events = Vec::new();
        let open = self
            .terminals
            .iter()
            .position(|(id, _)| *id == patch.terminal_id);
        if let Patch::Set(output) = patch.output {
            if let Some(at) = open {
                self.terminals.remove(at);
            }
            let mut stream = self.redactions.byte_stream();
            let mut data = stream.push(&output);
            data.extend(stream.finish());
            patch.output = Patch::Set(data);
        } else if matches!(patch.exit_status, Patch::Set(_))
            && let Some(at) = open
        {
            let (_, mut stream) = self.terminals.remove(at);
            let data = stream.finish();
            if !data.is_empty() {
                events.push(ExternalEvent::TerminalOutput {
                    terminal_id: patch.terminal_id.clone(),
                    data,
                });
            }
        }
        patch.command = self.text_patch(patch.command);
        events.push(ExternalEvent::Terminal(patch));
        events
    }

    /// Um evento que chega inteiro, com cada texto redigido.
    fn whole(&self, event: ExternalEvent) -> ExternalEvent {
        match event {
            ExternalEvent::Message {
                kind,
                message_id,
                content,
            } => ExternalEvent::Message {
                kind,
                message_id,
                content: self.serialized(content),
            },
            ExternalEvent::ToolCall(patch) => ExternalEvent::ToolCall(self.tool_call(patch)),
            ExternalEvent::ToolCallContent {
                tool_call_id,
                section,
            } => ExternalEvent::ToolCallContent {
                tool_call_id,
                section: self.serialized(section),
            },
            ExternalEvent::Plan(plan) => ExternalEvent::Plan(self.serialized(plan)),
            ExternalEvent::Notice(notice) => ExternalEvent::Notice(self.serialized(notice)),
            ExternalEvent::Compaction(patch) => ExternalEvent::Compaction(CompactionPatch {
                summary: self.serialized_patch(patch.summary),
                error: self.text_patch(patch.error),
                ..patch
            }),
            ExternalEvent::Subagent(patch) => ExternalEvent::Subagent(SubagentPatch {
                title: self.text_patch(patch.title),
                description: self.text_patch(patch.description),
                ..patch
            }),
            ExternalEvent::SessionMessage(patch) => {
                ExternalEvent::SessionMessage(SessionMessagePatch {
                    content: self.serialized_patch(patch.content),
                    ..patch
                })
            }
            ExternalEvent::Title(Some(title)) => ExternalEvent::Title(Some(self.text(&title))),
            ExternalEvent::Commands(commands) => ExternalEvent::Commands(
                commands
                    .into_iter()
                    .map(|command| Command {
                        description: self.text(&command.description),
                        input_hint: command.input_hint.map(|hint| self.text(&hint)),
                        ..command
                    })
                    .collect(),
            ),
            ExternalEvent::ConfigOptions(options) => ExternalEvent::ConfigOptions(
                options
                    .into_iter()
                    .map(|option| ConfigOption {
                        name: self.text(&option.name),
                        description: option.description.map(|text| self.text(&text)),
                        ..option
                    })
                    .collect(),
            ),
            // Sem texto para a pessoa, só ids e contagens; o texto aos pedaços e os terminais
            // passam pelo `apply`, antes deste.
            kept @ (ExternalEvent::Title(None)
            | ExternalEvent::Usage { .. }
            | ExternalEvent::PlanRemoved { .. }
            | ExternalEvent::Background(_)
            | ExternalEvent::MessageChunk { .. }
            | ExternalEvent::CompactionSummary { .. }
            | ExternalEvent::SessionMessageChunk { .. }
            | ExternalEvent::TerminalOutput { .. }
            | ExternalEvent::Terminal(_)) => kept,
        }
    }

    /// O pedido de permissão com cada texto que a pessoa lê redigido. Os ids das opções ficam, e a
    /// escolha da pessoa vai ao agente como ela a fez.
    pub fn permission(&self, request: PermissionRequest) -> PermissionRequest {
        let subject = request.subject.map(|subject| match subject {
            PermissionSubject::ToolCall(patch) => {
                PermissionSubject::ToolCall(self.tool_call(patch))
            }
            PermissionSubject::Command {
                command,
                cwd,
                tool_call_id,
                terminal_id,
            } => PermissionSubject::Command {
                command: self.text(&command),
                cwd,
                tool_call_id,
                terminal_id,
            },
        });
        let options = request
            .options
            .into_iter()
            .map(|option| PermissionOption {
                name: self.text(&option.name),
                ..option
            })
            .collect();
        PermissionRequest {
            title: self.text(&request.title),
            description: request
                .description
                .map(|description| self.text(&description)),
            subject,
            options,
            ..request
        }
    }

    /// A pergunta com a mensagem, os textos do formulário e a página redigidos. Os nomes dos
    /// campos ficam, e a resposta da pessoa vai ao agente como ela a deu.
    pub fn elicitation(&self, request: ElicitationRequest) -> ElicitationRequest {
        let mode = match request.mode {
            ElicitationMode::Form { schema } => ElicitationMode::Form {
                schema: self.redactions.value(schema),
            },
            ElicitationMode::Url {
                elicitation_id,
                url,
            } => ElicitationMode::Url {
                elicitation_id,
                url: self.text(&url),
            },
        };
        ElicitationRequest {
            message: self.text(&request.message),
            mode,
            ..request
        }
    }

    fn tool_call(&self, patch: ToolCallPatch) -> ToolCallPatch {
        ToolCallPatch {
            title: self.text_patch(patch.title),
            raw_input: self.serialized_patch(patch.raw_input),
            raw_output: self.serialized_patch(patch.raw_output),
            sections: self.serialized_patch(patch.sections),
            ..patch
        }
    }

    fn contents(&self, content: ExternalContent) -> ExternalContent {
        self.serialized(content)
    }

    fn text(&self, text: &str) -> String {
        self.redactions.text(text).into_owned()
    }

    fn text_patch(&self, patch: Patch<String>) -> Patch<String> {
        match patch {
            Patch::Set(text) => Patch::Set(self.text(&text)),
            other => other,
        }
    }

    fn serialized_patch<T: Serialize + DeserializeOwned + FailClosed>(
        &self,
        patch: Patch<T>,
    ) -> Patch<T> {
        match patch {
            Patch::Set(value) => Patch::Set(self.serialized(value)),
            other => other,
        }
    }

    /// O valor com cada texto do JSON dele redigido. Um valor cujo JSON redigido não volta ao
    /// tipo, como um marcador numa tag, vira só o marcador: nunca sai como veio.
    fn serialized<T: Serialize + DeserializeOwned + FailClosed>(&self, value: T) -> T {
        let Ok(json) = serde_json::to_value(&value) else {
            return value.redacted();
        };
        match serde_json::from_value(self.redactions.value(json)) {
            Ok(redacted) => redacted,
            Err(error) => {
                tracing::warn!(%error, "a redacted value did not parse back and went as the marker");
                value.redacted()
            }
        }
    }
}

/// O que um valor vira quando a redação dele não volta ao tipo: o marcador no lugar do texto,
/// com os ids que o consumidor usa para achar o item.
trait FailClosed {
    #[must_use]
    fn redacted(self) -> Self;
}

impl FailClosed for ExternalContent {
    fn redacted(self) -> Self {
        Self::Text {
            text: REDACTED.to_owned(),
        }
    }
}

impl FailClosed for ToolCallSection {
    fn redacted(self) -> Self {
        Self::Content(ExternalContent::Text {
            text: REDACTED.to_owned(),
        })
    }
}

impl FailClosed for Plan {
    fn redacted(self) -> Self {
        Self {
            plan_id: self.plan_id,
            content: PlanContent::Markdown {
                markdown: REDACTED.to_owned(),
                path: None,
            },
        }
    }
}

impl FailClosed for Notice {
    fn redacted(self) -> Self {
        Self {
            title: REDACTED.to_owned(),
            description: None,
            ..self
        }
    }
}

impl FailClosed for Value {
    fn redacted(self) -> Self {
        Self::String(REDACTED.to_owned())
    }
}

impl<T: FailClosed> FailClosed for Vec<T> {
    fn redacted(self) -> Self {
        self.into_iter().map(FailClosed::redacted).collect()
    }
}

impl Piece {
    fn event(&self, content: ExternalContent) -> ExternalEvent {
        match self.clone() {
            Self::Message { kind, message_id } => ExternalEvent::MessageChunk {
                kind,
                message_id,
                content,
            },
            Self::Compaction(compaction_id) => ExternalEvent::CompactionSummary {
                compaction_id,
                content,
            },
            Self::SessionMessage(message_id) => ExternalEvent::SessionMessageChunk {
                message_id,
                content,
            },
        }
    }
}

#[cfg(test)]
#[path = "external_redaction_tests.rs"]
mod tests;
