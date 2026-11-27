//! O caminho do checkout da thread para o agente (K40 do grill do M5b e ADR 0007): o bloco
//! `<checkout-path>`, numa mensagem no fim do contexto, nunca no system prompt.
//!
//! O bloco vai no primeiro turno da thread, quando o caminho muda (a thread é isolada, a cópia é
//! recolhida ou o checkout é reaberto num caminho novo) e de novo na primeira rodada depois de uma
//! compactação. Num workspace virtual, ele traz cada membro, `apelido -> caminho`. It also lists the
//! projects attached to the thread (#150), `alias -> path`, so it goes again when one is attached
//! or taken out. No ACP, vai no texto da abertura do turno.

use std::fmt::Write as _;

use trama_core::{ThreadId, Turn};
use trama_db::{Db, DbError, ThreadScope};

use crate::RuntimeError;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::state_block::{self, Sending, StateBlock};

/// O bloco do caminho.
pub const BLOCK: StateBlock = StateBlock("checkout-path");

/// Se a mensagem é só o bloco do caminho, que não é conversa: o título da thread o deixa de fora.
pub fn is_block(content: &[trama_core::ContentBlock]) -> bool {
    matches!(
        content,
        [trama_core::ContentBlock::Text { text }] if text.starts_with(&format!("<{}>", BLOCK.0))
    )
}

/// No começo de cada rodada do turno de provider: manda o bloco quando ele muda e, depois de uma
/// compactação, de novo.
pub async fn round(context: &TurnContext, after_compaction: bool) -> Result<(), RuntimeError> {
    check(&context.inner, &context.turn, after_compaction, true).await?;
    Ok(())
}

/// Na abertura do turno ACP: o texto que vai no prompt, quando o caminho mudou.
pub async fn opened(inner: &Inner, turn: &Turn) -> Result<Option<String>, RuntimeError> {
    check(inner, turn, false, false).await
}

/// Confere o bloco e, quando ele vai, grava a mensagem no turno (no provider) ou devolve o texto
/// (no ACP), num só envio à thread do banco.
async fn check(
    inner: &Inner,
    turn: &Turn,
    after_compaction: bool,
    append: bool,
) -> Result<Option<String>, RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    inner
        .db
        .write(thread, move |db, version| {
            let Some(block) = due(db, thread, after_compaction)? else {
                return Ok(None);
            };
            if append {
                state_block::append_text(db, id, block.clone(), version)?;
            }
            Ok(Some(block))
        })
        .await
}

/// O bloco que vai agora, gravado como o vigente quando muda; `None` quando nada vai.
fn due(db: &mut Db, thread: ThreadId, after_compaction: bool) -> Result<Option<String>, DbError> {
    let scope = crate::virtual_workspace::thread_scope(db, thread)?;
    let block = block(&scope);
    let previous = db.state_block(thread, BLOCK.0)?;
    let sending = Sending::decide(previous.as_deref(), &block, true, (after_compaction, true));
    if sending.changed {
        db.set_state_block(thread, BLOCK.0, &block)?;
    }
    Ok(sending.send().then_some(block))
}

/// O bloco do caminho: a raiz do checkout ou, num workspace virtual, cada membro.
fn block(scope: &ThreadScope) -> String {
    let mut body = String::new();
    if scope.members.is_empty() {
        let _ = writeln!(
            body,
            "This thread works in the checkout at {}. Relative paths start there, and the \
             terminal starts in it.",
            scope.root.display()
        );
    } else {
        let start = scope.start();
        let _ = writeln!(
            body,
            "This thread works in a virtual workspace. Its members, by alias:"
        );
        for member in &scope.members {
            let primary = if member.root == start {
                " (primary; the terminal starts here)"
            } else {
                ""
            };
            let _ = writeln!(
                body,
                "- `{}` -> {}{primary}",
                member.alias,
                member.root.display()
            );
        }
    }
    attachments(&mut body, scope);
    BLOCK.wrap(&body)
}

/// The projects attached to the thread (#150), which the tools reach by alias; nothing without
/// one, so a thread without attachments keeps the block it had.
fn attachments(body: &mut String, scope: &ThreadScope) {
    let Some(first) = scope.attachments.first() else {
        return;
    };
    let _ = writeln!(body, "Projects attached to this thread, by alias:");
    for member in &scope.attachments {
        let _ = writeln!(body, "- `{}` -> {}", member.alias, member.root.display());
    }
    let _ = writeln!(
        body,
        "In the file tools, a path that starts with an alias, as in `{}/README.md`, or an \
         absolute path inside one reaches that project. The terminal reaches them by their \
         absolute paths.",
        first.alias
    );
}
