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

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{CheckoutId, ContentBlock, HookEvent, ThreadId};
use trama_db::ListedRepository;
use trama_extensions::Skill;
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;

use crate::hooks;
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};
use crate::turn_end::thread_hooks;
use crate::{RuntimeError, TurnEvent};

/// Onde o prompt vai: a thread, que ainda pode nascer com este id, e o checkout dela.
#[derive(Debug, Clone, Copy)]
pub struct Target {
    pub thread: ThreadId,
    pub checkout: CheckoutId,
}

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
            aliases: Vec::new(),
            fields,
        }
    }
}

/// Onde o checkout fica: a raiz dele, a do workspace e os repositórios do workspace.
type Place = (PathBuf, Option<PathBuf>, Vec<ListedRepository>);

/// Expande o `/nome` do começo do prompt que vai à thread, quando ele vai a um turno de provider
/// (`provider`). Os avisos dos hooks da expansão saem em `events`, e um hook que recusa a expansão
/// recusa o prompt.
pub async fn expand(
    inner: &Inner,
    target: Target,
    provider: bool,
    content: Vec<ContentBlock>,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<Expanded, RuntimeError> {
    let command = match Command::of(&content) {
        Some(command) if provider => command,
        _ => return Ok(Expanded::literal(content)),
    };
    let Target { thread, checkout } = target;
    let (root, workspace_root, repositories): Place = inner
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
    let roots = skills::roots(&root, workspace_root.as_deref(), &repositories);
    let catalog = skills::load(inner, &SkillSettings::read(&settings)?, roots).await?;
    let Some(skill) = catalog
        .get(&command.name)
        .filter(|skill| skill.user_invocable)
    else {
        return Ok(Expanded::literal(content));
    };
    let place = (root, workspace_root.as_deref());
    let mut outcome = fire(inner, thread, place, events, &command.firing(skill)).await?;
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
    thread: ThreadId,
    place: (PathBuf, Option<&Path>),
    events: &mpsc::UnboundedSender<TurnEvent>,
    firing: &Firing,
) -> Result<Outcome, RuntimeError> {
    let Some(hooks) = thread_hooks(inner, thread, place, events.clone()).await? else {
        return Ok(Outcome::default());
    };
    Ok(hooks.fire(firing, &CancellationToken::new()).await)
}

impl Expanded {
    /// O prompt como a pessoa o escreveu.
    fn literal(content: Vec<ContentBlock>) -> Self {
        Self {
            content,
            invocation: Invocation::default(),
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
        content.extend(outcome.notices.into_iter().map(ContentBlock::Hook));
        Self {
            content,
            invocation: Invocation(Some(Invoked {
                name: skill.name.clone(),
                file: skill.file.clone(),
                hooks: skill.hooks.clone(),
            })),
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
