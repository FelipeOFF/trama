//! A fila de mensagens de uma thread.
//!
//! Um prompt enviado com turno aberto vai para a fila. O runtime entrega a fila nas pausas do
//! turno, e a pessoa pode retirar uma mensagem antes de ela ser lida.

use crate::{ContentBlock, QueuedId, ThreadId, Timestamp};

/// Uma mensagem esperando na fila da thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage {
    /// Id da mensagem na fila.
    pub id: QueuedId,
    /// A thread da fila.
    pub thread_id: ThreadId,
    /// A posição na fila; a fila é entregue nessa ordem.
    pub seq: u32,
    /// O conteúdo do prompt.
    pub content: Vec<ContentBlock>,
    /// Quando a mensagem entrou na fila.
    pub created_at: Timestamp,
}
