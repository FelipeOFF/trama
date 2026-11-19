//! O conteúdo externo de um turno enquanto ele chega (G03, H20): gravado aos lotes numa mensagem
//! do assistente, criada na primeira gravação e atualizada no lugar depois, e fechado com o estado
//! final do turno numa transação só.

use trama_core::external::{self, ExternalEvent};
use trama_core::{ContentBlock, MessageId, Role, ThreadId, Turn, TurnId, TurnState};
use trama_db::TurnReply;

use crate::RuntimeError;
use crate::bridge::Bridge;

/// A resposta de um turno de agente externo, de uma thread mãe ou filha.
pub struct Reply {
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
    content: Vec<ContentBlock>,
    changed: bool,
    saved: Option<MessageId>,
}

impl Reply {
    pub const fn new(db: Bridge, turn: &Turn) -> Self {
        Self {
            db,
            thread: turn.thread_id,
            turn: turn.id,
            content: Vec::new(),
            changed: false,
            saved: None,
        }
    }

    pub fn apply(&mut self, event: ExternalEvent) {
        external::apply(&mut self.content, event);
        self.changed = true;
    }

    /// O conteúdo aplicado até aqui.
    pub fn content(&self) -> &[ContentBlock] {
        &self.content
    }

    /// Tira o conteúdo aplicado até aqui, como o parcial de um turno que parou sem o fim.
    pub fn take_content(&mut self) -> Vec<ContentBlock> {
        std::mem::take(&mut self.content)
    }

    /// Grava o conteúdo, se ele mudou desde a última gravação.
    pub async fn flush(&mut self) -> Result<(), RuntimeError> {
        if !std::mem::take(&mut self.changed) || self.content.is_empty() {
            return Ok(());
        }
        let content = self.content.clone();
        if let Some(message) = self.saved {
            self.db
                .write(self.thread, move |db, version| {
                    db.update_message(message, content.clone(), version)
                })
                .await?;
        } else {
            let turn = self.turn;
            let message = self
                .db
                .write(self.thread, move |db, version| {
                    db.append_message(turn, Role::Assistant, content.clone(), version)
                })
                .await?;
            self.saved = Some(message.id);
        }
        Ok(())
    }

    /// Fecha o turno com este conteúdo e este estado numa transação só, sem uso de tokens, que o
    /// agente não informa.
    pub async fn close(
        &self,
        content: Vec<ContentBlock>,
        state: TurnState,
    ) -> Result<Turn, RuntimeError> {
        let reply = match self.saved {
            Some(message) => TurnReply::Replace { message, content },
            None => TurnReply::Append(content),
        };
        let turn = self.turn;
        self.db
            .write(self.thread, move |db, version| {
                db.close_turn(turn, Some(reply.clone()), state.clone(), None, version)
            })
            .await
    }
}
