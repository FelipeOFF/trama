//! O que o agente sabe do checkout isolado (K11, K18 e ADR 0007): o bloco `<isolated-checkout>`,
//! com as pastas da cópia e a branch de cada worktree, e o bloco `<checkout-merge>`, com o
//! resultado de um merge feito fora do turno.
//!
//! Os dois vão numa mensagem no fim do contexto, nunca no system prompt. O `<isolated-checkout>`
//! vai só quando muda em relação ao último mandado na thread, inclusive quando a cópia é
//! recolhida, e volta na primeira rodada depois de uma compactação enquanto a cópia existe. O
//! `<checkout-merge>` vai uma vez. No ACP, os dois vão no texto da abertura do turno.

use std::fmt::Write as _;

use trama_core::{ContentBlock, Role, Turn};
use trama_db::{Isolation, IsolationKind};

use crate::RuntimeError;
use crate::round::TurnContext;
use crate::runtime::Inner;

/// A etiqueta do bloco da cópia.
const BLOCK_TAG: &str = "isolated-checkout";

/// A etiqueta do bloco de um merge feito fora do turno.
pub(super) const MERGE_TAG: &str = "checkout-merge";

/// No começo de cada rodada do turno de provider: manda ao agente o bloco da cópia quando ele
/// muda e o resultado de um merge feito fora do turno.
pub async fn round(context: &TurnContext, after_compaction: bool) -> Result<(), RuntimeError> {
    check(&context.inner, &context.turn, after_compaction, true).await?;
    Ok(())
}

/// Na abertura do turno ACP: o texto que vai no prompt, quando há o que mandar.
pub async fn opened(inner: &Inner, turn: &Turn) -> Result<Option<String>, RuntimeError> {
    check(inner, turn, false, false).await
}

/// Confere o bloco e o merge pendente e, quando há o que mandar, grava a mensagem no turno (no
/// provider) ou devolve o texto (no ACP), num só envio à thread do banco.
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
            let Some(text) = texts(db, thread, after_compaction)? else {
                return Ok(None);
            };
            if append {
                let content = vec![ContentBlock::Text { text: text.clone() }];
                db.append_message(id, Role::User, content, version)?;
            }
            Ok(Some(text))
        })
        .await
}

/// O que vai ao agente agora: o bloco da cópia, quando muda ou depois de uma compactação, e o
/// resultado de um merge feito fora do turno. Grava o bloco mandado.
fn texts(
    db: &mut trama_db::Db,
    thread: trama_core::ThreadId,
    after_compaction: bool,
) -> Result<Option<String>, trama_db::DbError> {
    let Some(isolation) = db.isolation(thread)? else {
        return Ok(None);
    };
    let origin = db.checkout(isolation.origin)?.root;
    let block = block(&isolation, &origin);
    let previous = db.isolation_block(thread)?;
    // Uma cópia recolhida antes de o agente saber dela não precisa de aviso.
    let changed =
        previous.as_deref() != Some(block.as_str()) && (isolation.is_live() || previous.is_some());
    let resend = after_compaction && !changed && isolation.is_live();
    let mut texts = Vec::new();
    if changed || resend {
        texts.push(block.clone());
    }
    if let Some(pending) = db.take_isolation_pending(thread)? {
        texts.push(format!("<{MERGE_TAG}>\n{pending}\n</{MERGE_TAG}>"));
    }
    if changed {
        db.set_isolation_block(thread, &block)?;
    }
    Ok((!texts.is_empty()).then(|| texts.join("\n\n")))
}

/// O bloco da cópia: onde ela fica, de onde nasceu, cada pasta e como o merge a leva de volta.
pub(super) fn block(isolation: &Isolation, origin: &std::path::Path) -> String {
    let mut block = format!("<{BLOCK_TAG}>\n");
    if isolation.is_live() {
        let _ = writeln!(
            block,
            "This thread works in an isolated checkout at {}, a copy of {} made for this thread \
             alone. Your edits reach the original only when they are merged, with the \
             `merge_checkout` tool or by the person with `trama thread merge`; nothing is merged \
             automatically. Tools, the terminal and the sandbox run in the copy; a remote \
             environment is not isolated. The folders of the copy:",
            isolation.root.display(),
            origin.display()
        );
        for piece in isolation
            .pieces
            .iter()
            .filter(|piece| piece.removed_at.is_none())
        {
            let folder = if piece.label.is_empty() {
                ".".to_owned()
            } else {
                piece.label.clone()
            };
            match (piece.kind, &piece.branch) {
                (IsolationKind::Git, Some(branch)) => {
                    let _ = writeln!(
                        block,
                        "- `{folder}`: a git worktree on branch `{branch}`. Commit your work on \
                         this branch before merging: the merge runs `git merge --no-ff` into the \
                         current branch of the original, and a conflict stays as git leaves it."
                    );
                }
                _ => {
                    let _ = writeln!(
                        block,
                        "- `{folder}`: a copy without git, kept by Trama. The merge joins your \
                         edits with the original's without conflict markers, and lists the files \
                         both sides changed for review."
                    );
                }
            }
        }
    } else {
        let _ = writeln!(
            block,
            "This thread no longer works in an isolated checkout: the copy was removed, and the \
             thread works directly in {}. Work that was not merged stays on its branch or in \
             Trama.",
            origin.display()
        );
    }
    let _ = write!(
        block,
        "This notice supersedes earlier {BLOCK_TAG} notices.\n</{BLOCK_TAG}>"
    );
    block
}
