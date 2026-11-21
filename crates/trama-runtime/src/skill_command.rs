//! A skill que a pessoa invoca com `/nome args` no começo do prompt (I11 e I13 do grill do M4b).
//!
//! Num prompt para um provider, um primeiro bloco de texto que começa por `/nome` traz a skill
//! `nome` do catálogo do checkout, quando a pessoa pode invocá-la (`user-invocable`): o texto fica
//! como a pessoa o escreveu, e logo depois dele entra o corpo da skill, com os argumentos no lugar
//! dos marcadores. Um `/nome` que não é skill, ou de uma skill que só o modelo invoca, segue
//! literal. Num agente externo, o prompt vai como está, e o agente expande os comandos dele.
//!
//! Antes de expandir, dispara o `UserPromptExpansion`, com o nome do comando no matcher, no
//! processo que recebe o prompt e antes de gravar ou enfileirar: uma recusa, ou um hook que pede
//! para parar (`continue: false`), devolve o motivo sem gravar nada, e o contexto dos hooks entra
//! no prompt depois da skill, junto com os avisos.
//!
//! A invocação fica gravada no turno aberto da thread depois do envio: o turno que o prompt abriu,
//! ou o que lê a fila.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{CheckoutId, ContentBlock, HookEvent, HookNotice, ModelRef, ThreadId};
use trama_db::{DbError, ListedRepository, SkillInvocation};
use trama_extensions::{HookCatalog, Skill};
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;

use crate::RuntimeError;
use crate::agents;
use crate::hooks::{self, Hooks, Warned};
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};

/// Onde o prompt vai: a thread, que ainda pode nascer com este id, e o checkout dela.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    pub thread: ThreadId,
    pub checkout: CheckoutId,
}

/// O prompt depois da expansão, a skill que ele invocou e os avisos dos hooks da expansão.
#[derive(Debug)]
pub struct Expanded {
    pub content: Vec<ContentBlock>,
    pub invocation: Invocation,
    pub notices: Vec<HookNotice>,
}

/// A skill que um prompt invocou, se invocou uma, para gravar depois do envio.
#[derive(Debug, Default)]
pub struct Invocation(Option<Invoked>);

#[derive(Debug, Clone)]
struct Invoked {
    name: String,
    file: PathBuf,
    /// O bloco `hooks` do frontmatter, que passa a valer na thread.
    hooks: Option<Value>,
}

/// O `/nome args` do começo do prompt.
struct Command {
    name: String,
    /// Os argumentos como a pessoa os escreveu, sem os espaços das pontas.
    args: String,
    /// O texto do bloco, como a pessoa o escreveu.
    line: String,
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
            line: text.clone(),
        })
    }

    /// O disparo do `UserPromptExpansion` do comando, que invoca `skill`.
    fn firing(&self, skill: &Skill) -> Firing {
        let mut fields = Map::new();
        fields.insert("expansion_type".to_owned(), "slash_command".into());
        fields.insert("command_name".to_owned(), self.name.clone().into());
        fields.insert("command_args".to_owned(), self.args.clone().into());
        fields.insert("command_source".to_owned(), skill.source.as_str().into());
        fields.insert("prompt".to_owned(), self.line.clone().into());
        Firing {
            event: HookEvent::UserPromptExpansion,
            subject: Some(self.name.clone()),
            fields,
        }
    }
}

/// Onde o checkout fica, a raiz dele, a do workspace e os repositórios do workspace, e as skills
/// já invocadas na thread, nenhuma numa thread que ainda vai nascer.
type Place = (
    PathBuf,
    Option<PathBuf>,
    Vec<ListedRepository>,
    Vec<SkillInvocation>,
);

/// Expande o `/nome` do começo do prompt que vai à thread no modelo `model`. Um hook que recusa a
/// expansão recusa o prompt.
pub async fn expand(
    inner: &Inner,
    target: Target,
    model: &ModelRef,
    content: Vec<ContentBlock>,
) -> Result<Expanded, RuntimeError> {
    let Some(command) = Command::of(&content) else {
        return Ok(Expanded::literal(content));
    };
    let Target { thread, checkout } = target;
    let (root, workspace_root, repositories, invoked): Place = inner
        .db
        .run(move |db| {
            let checkout = db.checkout(checkout)?;
            let workspace = checkout.workspace_id;
            let invoked = match db.skill_invocations(thread) {
                Err(DbError::NotFound { .. }) => Vec::new(),
                invoked => invoked?,
            };
            Ok((
                checkout.root,
                db.workspace_root(workspace)?,
                db.repositories(workspace)?,
                invoked,
            ))
        })
        .await?;
    let settings = inner.live_settings(workspace_root.as_deref())?;
    if agents::external(&settings, &model.provider_id)? {
        return Ok(Expanded::literal(content));
    }
    let roots = skills::roots(&root, workspace_root.as_deref(), &repositories);
    let catalog = skills::load(inner, &SkillSettings::read(&settings)?, roots).await?;
    let Some(skill) = catalog
        .get(&command.name)
        .filter(|skill| skill.user_invocable)
    else {
        return Ok(Expanded::literal(content));
    };
    let hooks = hooks::catalog(&settings, &invoked).0;
    let mut outcome = fire(inner, hooks, thread, root, &command.firing(skill)).await;
    let refused = outcome.refusal.take().map(|refusal| refusal.reason);
    if let Some(reason) = refused.or_else(|| outcome.halt.take()) {
        return Err(RuntimeError::ExpansionRefused {
            command: command.name,
            reason,
        });
    }
    Ok(Expanded::invoking(content, skill, &command, outcome))
}

/// Dispara o `UserPromptExpansion` com os hooks da thread, antes de existir um turno.
async fn fire(
    inner: &Inner,
    catalog: HookCatalog,
    thread: ThreadId,
    root: PathBuf,
    firing: &Firing,
) -> Outcome {
    // Fora do turno, ninguém lê os eventos: os avisos voltam no `Outcome`.
    let (events, _) = mpsc::unbounded_channel();
    let hooks = Hooks::new(
        inner,
        Arc::new(catalog),
        thread,
        root,
        events,
        Warned::default(),
    );
    match hooks {
        Some(hooks) => hooks.fire(firing, &CancellationToken::new()).await,
        None => Outcome::default(),
    }
}

impl Expanded {
    /// O prompt como a pessoa o escreveu.
    fn literal(content: Vec<ContentBlock>) -> Self {
        Self {
            content,
            invocation: Invocation::default(),
            notices: Vec::new(),
        }
    }

    /// O prompt com a skill invocada logo depois do texto, o contexto dos hooks e os avisos deles.
    fn invoking(
        mut content: Vec<ContentBlock>,
        skill: &Skill,
        command: &Command,
        outcome: Outcome,
    ) -> Self {
        let text = format!(
            "The person invoked the skill `{name}` with `/{name}`. Its instructions are below, \
             with the arguments already in place; follow them directly, without loading the \
             skill again with the `skill` tool.\n\n{}",
            skills::content(skill, &skill.with_arguments(&command.args)),
            name = skill.name,
        );
        content.insert(1, ContentBlock::Text { text });
        content.extend(outcome.context.iter().map(|context| ContentBlock::Text {
            text: hooks::reminder(HookEvent::UserPromptExpansion, context),
        }));
        content.extend(outcome.notices.iter().cloned().map(ContentBlock::Hook));
        Self {
            content,
            invocation: Invocation(Some(Invoked {
                name: skill.name.clone(),
                file: skill.file.clone(),
                hooks: skill.hooks.clone(),
            })),
            notices: outcome.notices,
        }
    }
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
                    let hooks = invoked.hooks.as_ref();
                    db.record_skill_invocation(
                        turn.id,
                        &invoked.name,
                        &invoked.file,
                        hooks,
                        version,
                    )?;
                }
                Ok(())
            })
            .await
    }
}
