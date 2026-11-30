//! O que os blocos de estado do fim do contexto têm em comum (ADR 0007): o `<execution-environment>`,
//! o `<checkout-threads>`, o `<external-edits>` e o `<isolated-checkout>`.
//!
//! Cada bloco vai numa mensagem no fim do contexto, só quando muda em relação ao último mandado na
//! thread, e alguns voltam na primeira rodada depois de uma compactação. Aqui ficam a etiqueta e a
//! frase que faz o bloco valer sobre os anteriores, a decisão de mandar e a gravação da mensagem.

use trama_core::{ContentBlock, Message, MutationVersion, Role, TurnId};
use trama_db::{Db, DbError};

/// Um bloco de estado, pela etiqueta.
#[derive(Debug, Clone, Copy)]
pub struct StateBlock(pub &'static str);

/// Whether a text block is a notice for the agent rather than a prompt from the person.
pub fn is_context_notice(text: &str) -> bool {
    let text = text.trim();
    let Some((opening, _)) = text.strip_prefix('<').and_then(|rest| rest.split_once('>')) else {
        return false;
    };
    // A tag may carry attributes, as `<terminal-notification terminal_id="…">`.
    let tag = opening.split_whitespace().next().unwrap_or_default();
    matches!(
        tag,
        "checkout-path"
            | "checkout-threads"
            | "external-edits"
            | "isolated-checkout"
            | "checkout-merge"
            | "execution-environment"
            | "machine-load"
            | "system-reminder"
            | "terminal-notification"
    ) && text.ends_with(&format!("</{tag}>"))
}

impl StateBlock {
    /// O bloco com o corpo, que termina numa linha, fechado pela frase que o faz valer sobre os
    /// anteriores.
    pub fn wrap(self, body: &str) -> String {
        let tag = self.0;
        format!("<{tag}>\n{body}This notice supersedes earlier {tag} notices.\n</{tag}>")
    }
}

/// O que a rodada faz com o bloco.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sending {
    /// Se o bloco mudou em relação ao último mandado: vai e passa a ser o vigente.
    pub changed: bool,
    /// Se o bloco vigente volta, sem mudar, porque a compactação pode tê-lo tirado do contexto.
    pub resend: bool,
}

impl Sending {
    /// Decide pelo último bloco mandado na thread. Sem nenhum mandado, o bloco só vai quando
    /// `needed`, como quando há outra thread ou uma cópia viva. Depois de uma compactação, o bloco
    /// que não mudou volta quando `alive`.
    pub fn decide(
        previous: Option<&str>,
        block: &str,
        needed: bool,
        (after_compaction, alive): (bool, bool),
    ) -> Self {
        let changed = previous.map_or(needed, |previous| previous != block);
        Self {
            changed,
            resend: after_compaction && !changed && alive,
        }
    }

    /// Se o bloco vai ao agente nesta rodada.
    pub const fn send(self) -> bool {
        self.changed || self.resend
    }
}

/// Acrescenta ao turno, como mensagem no fim do contexto, o conteúdo dado.
pub fn append(
    db: &mut Db,
    turn: TurnId,
    content: Vec<ContentBlock>,
    version: MutationVersion,
) -> Result<Message, DbError> {
    db.append_message(turn, Role::User, content, version)
}

/// Acrescenta ao turno o texto de um bloco, como [`append`].
pub fn append_text(
    db: &mut Db,
    turn: TurnId,
    text: String,
    version: MutationVersion,
) -> Result<Message, DbError> {
    append(db, turn, vec![ContentBlock::Text { text }], version)
}

#[cfg(test)]
#[path = "state_block_tests.rs"]
mod tests;
