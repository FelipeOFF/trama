//! O que uma tentativa grava no turno enquanto anda: a resposta do assistente, criada no primeiro
//! pedaço e atualizada no lugar depois (H20), e a mensagem com os resultados das tools que ela
//! pediu, atualizada a cada tool que termina.

use trama_core::{ContentBlock, Message, MessageId, Role, ThreadId, Turn, TurnId};
use trama_db::TurnReply;
use trama_llm::StreamEvent;

use crate::RuntimeError;
use crate::bridge::Bridge;
use crate::draft::Draft;

#[derive(Debug)]
pub struct Recorder {
    db: Bridge,
    thread: ThreadId,
    turn: TurnId,
    draft: Draft,
    /// A mensagem da resposta, depois da primeira gravação.
    reply: Option<MessageId>,
    /// A mensagem dos resultados das tools, depois do primeiro resultado.
    results: Option<MessageId>,
    /// Se o último evento fechou um bloco.
    pub closed_block: bool,
}

impl Recorder {
    pub fn new(db: Bridge, turn: &Turn) -> Self {
        Self {
            db,
            thread: turn.thread_id,
            turn: turn.id,
            draft: Draft::default(),
            reply: None,
            results: None,
            closed_block: false,
        }
    }

    /// Junta o evento do stream à resposta. Uma nova tentativa descarta o que a anterior mandou.
    pub fn apply(&mut self, event: &StreamEvent) {
        self.closed_block = self.draft.apply(event);
        if matches!(event, StreamEvent::Retrying { .. }) {
            self.draft.discard();
        }
    }

    /// Grava a resposta, se ela mudou desde a última gravação.
    pub async fn flush(&mut self) -> Result<(), RuntimeError> {
        if let Some(content) = self.draft.take_changes() {
            self.write_reply(content).await?;
        }
        Ok(())
    }

    /// Grava a resposta inteira do fim do stream no lugar do parcial.
    pub async fn finish_reply(&mut self, content: Vec<ContentBlock>) -> Result<(), RuntimeError> {
        self.write_reply(content).await
    }

    /// Deixa na resposta de uma tentativa que falhou só o que fica dela (H14): as tool calls com o
    /// input completo e o raciocínio que as precede.
    pub async fn keep_finished(&mut self) -> Result<(), RuntimeError> {
        let kept = self.finished();
        self.write_reply(kept).await
    }

    /// O que fica da tentativa quando ela é refeita depois de pedir tools (H14): as tool calls com
    /// o input completo e o raciocínio que as precede.
    pub fn finished(&self) -> Vec<ContentBlock> {
        self.draft.finished_blocks()
    }

    pub fn prefix_len(&self, index: usize) -> usize {
        self.draft.prefix_len(index)
    }

    /// Records the results in tool-use order and the timings from the latest completions.
    pub async fn results(
        &mut self,
        results: Vec<ContentBlock>,
        durations: Vec<(String, u64)>,
    ) -> Result<Option<Message>, RuntimeError> {
        let saved = self.results;
        if saved.is_none() && results.is_empty() {
            return Ok(None);
        }
        let turn = self.turn;
        let message = self
            .db
            .write(self.thread, move |db, version| {
                db.record_tool_results(turn, saved, results.clone(), &durations, version)
            })
            .await?;
        self.results = Some(message.id);
        Ok(Some(message))
    }

    /// A resposta que fecha o turno: no lugar do parcial gravado, ou numa mensagem nova.
    pub const fn closing(&self, content: Vec<ContentBlock>) -> TurnReply {
        match self.reply {
            Some(message) => TurnReply::Replace { message, content },
            None => TurnReply::Append(content),
        }
    }

    async fn write_reply(&mut self, content: Vec<ContentBlock>) -> Result<(), RuntimeError> {
        self.reply = self.write(self.reply, Role::Assistant, content).await?;
        Ok(())
    }

    /// Troca o conteúdo da mensagem gravada, ou grava uma nova quando há o que gravar.
    async fn write(
        &self,
        saved: Option<MessageId>,
        role: Role,
        content: Vec<ContentBlock>,
    ) -> Result<Option<MessageId>, RuntimeError> {
        match saved {
            Some(message) => {
                self.db
                    .write(self.thread, move |db, version| {
                        db.update_message(message, content.clone(), version)
                    })
                    .await?;
                Ok(Some(message))
            }
            None if content.is_empty() => Ok(None),
            None => {
                let turn = self.turn;
                let message = self
                    .db
                    .write(self.thread, move |db, version| {
                        db.append_message(turn, role, content.clone(), version)
                    })
                    .await?;
                Ok(Some(message.id))
            }
        }
    }
}
