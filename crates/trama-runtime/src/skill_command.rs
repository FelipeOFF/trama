//! A skill que a pessoa invoca com `/nome args` no começo do prompt (I11 e I13 do grill do M4b).
//!
//! Num prompt para um provider, um primeiro bloco de texto que começa por `/nome` traz a skill
//! `nome` do catálogo do checkout, quando a pessoa pode invocá-la (`user-invocable`): o texto fica
//! como a pessoa o escreveu, e logo depois dele entra o corpo da skill, com os argumentos no lugar
//! dos marcadores. Um `/nome` que não é skill, ou de uma skill que só o modelo invoca, segue
//! literal. Num agente externo, o prompt vai como está, e o agente expande os comandos dele.
//!
//! A invocação fica gravada no turno aberto da thread depois do envio: o turno que o prompt abriu,
//! ou o que lê a fila.

use std::path::PathBuf;

use trama_core::{CheckoutId, ContentBlock, ModelRef, ThreadId};

use crate::RuntimeError;
use crate::agents;
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};

/// O prompt depois da expansão e a skill que ele invocou.
#[derive(Debug)]
pub struct Expanded {
    pub content: Vec<ContentBlock>,
    pub invocation: Invocation,
}

/// A skill que um prompt invocou, se invocou uma, para gravar depois do envio.
#[derive(Debug, Default)]
pub struct Invocation(Option<Invoked>);

#[derive(Debug, Clone)]
struct Invoked {
    name: String,
    file: PathBuf,
}

/// O `/nome args` do começo do prompt.
struct Command {
    name: String,
    /// Os argumentos como a pessoa os escreveu, sem os espaços das pontas.
    args: String,
}

impl Command {
    /// O comando do primeiro bloco do prompt, se ele é um texto que começa por `/nome`.
    fn of(content: &[ContentBlock]) -> Option<Self> {
        let Some(ContentBlock::Text { text }) = content.first() else {
            return None;
        };
        let rest = text.trim_start().strip_prefix('/')?;
        let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        (!name.is_empty()).then(|| Self {
            name: name.to_owned(),
            args: args.trim().to_owned(),
        })
    }
}

/// Expande o `/nome` do começo do prompt que vai ao checkout no modelo `model`.
pub async fn expand(
    inner: &Inner,
    checkout: CheckoutId,
    model: &ModelRef,
    mut content: Vec<ContentBlock>,
) -> Result<Expanded, RuntimeError> {
    let literal = |content| {
        Ok(Expanded {
            content,
            invocation: Invocation::default(),
        })
    };
    let Some(command) = Command::of(&content) else {
        return literal(content);
    };
    let (root, workspace_root, repositories) = inner
        .db
        .run(move |db| {
            let checkout = db.checkout(checkout)?;
            let workspace = checkout.workspace_id;
            Ok((
                checkout.root,
                db.workspace_root(workspace)?,
                db.repositories(workspace)?,
            ))
        })
        .await?;
    let settings = inner.live_settings(workspace_root.as_deref())?;
    if agents::external(&settings, &model.provider_id)? {
        return literal(content);
    }
    let roots = skills::roots(&root, workspace_root.as_deref(), &repositories);
    let catalog = skills::load(inner, &SkillSettings::read(&settings)?, roots).await?;
    let Some(skill) = catalog
        .get(&command.name)
        .filter(|skill| skill.user_invocable)
    else {
        return literal(content);
    };
    let text = format!(
        "The person invoked the skill `{name}` with `/{name}`. Its instructions are below, with \
         the arguments already in place; follow them directly, without loading the skill again \
         with the `skill` tool.\n\n{}",
        skills::content(skill, &skill.with_arguments(&command.args)),
        name = skill.name,
    );
    content.insert(1, ContentBlock::Text { text });
    Ok(Expanded {
        content,
        invocation: Invocation(Some(Invoked {
            name: skill.name.clone(),
            file: skill.file.clone(),
        })),
    })
}

impl Invocation {
    /// Grava a invocação no turno aberto da thread, o que lê o prompt enviado.
    pub async fn record(self, inner: &Inner, thread: ThreadId) -> Result<(), RuntimeError> {
        let Some(invoked) = self.0 else {
            return Ok(());
        };
        inner
            .db
            .write(thread, move |db, version| {
                if let Some(turn) = db.open_turn(thread)? {
                    db.record_skill_invocation(turn.id, &invoked.name, &invoked.file, version)?;
                }
                Ok(())
            })
            .await
    }
}
