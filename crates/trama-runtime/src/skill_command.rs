//! A skill que a pessoa invoca com `/nome args` no começo do prompt (I11 e I13 do grill do M4b).
//!
//! Num prompt para um provider, um primeiro bloco de texto que começa por `/nome` traz a skill
//! `nome` do catálogo do checkout, quando a pessoa pode invocá-la (`user-invocable`): o texto fica
//! como a pessoa o escreveu, e logo depois dele entra o corpo da skill, com os argumentos no lugar
//! dos marcadores. Um `/nome` que não é skill, ou de uma skill que só o modelo invoca, segue
//! literal. Num agente externo, o prompt vai como está, e o agente expande os comandos dele.
//!
//! Um `/servidor:prompt` que não é skill pode ser um prompt MCP (I36): as mensagens do prompt
//! entram logo depois do texto, com os argumentos nos campos dele (veja [`crate::mcp_prompt`]).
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

use crate::hook_model::HookModel;
use crate::hooks;
use crate::mcp_prompt;
use crate::runtime::Inner;
use crate::skills::{self, SkillSettings};
use crate::turn_end::{ThreadHooks, thread_hooks};
use crate::{RuntimeError, Settings, TurnEvent};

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

    /// O disparo do `UserPromptExpansion` do comando, que expande assim (`slash_command` ou
    /// `mcp_prompt`) o que vem desta origem.
    fn firing(&self, expansion: &str, source: &str) -> Firing {
        let mut fields = Map::new();
        fields.insert("expansion_type".to_owned(), expansion.into());
        fields.insert("command_name".to_owned(), self.name.clone().into());
        fields.insert("command_args".to_owned(), self.args.clone().into());
        fields.insert("command_source".to_owned(), source.into());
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
type Place = (
    PathBuf,
    Option<PathBuf>,
    Vec<ListedRepository>,
    Vec<trama_db::Member>,
);

/// Expande o `/nome` do começo do prompt que vai à thread, quando ele vai a um turno de provider
/// (`provider`). Os avisos dos hooks da expansão saem em `events`, um hook que recusa a expansão
/// recusa o prompt, e o `model` responde aos hooks `prompt`.
pub async fn expand(
    inner: &Inner,
    target: Target,
    provider: bool,
    content: Vec<ContentBlock>,
    events: &mpsc::UnboundedSender<TurnEvent>,
    model: &HookModel,
) -> Result<Expanded, RuntimeError> {
    let command = match Command::of(&content) {
        Some(command) if provider => command,
        _ => return Ok(Expanded::literal(content)),
    };
    let Target { thread, checkout } = target;
    let (root, workspace_root, repositories, members): Place = inner
        .db
        .run(move |db| {
            let checkout = db.checkout(checkout)?;
            let workspace = checkout.workspace_id;
            Ok((
                checkout.root,
                db.workspace_root(workspace)?,
                db.repositories(workspace)?,
                db.members(workspace)?,
            ))
        })
        .await?;
    let settings = inner.live_settings(workspace_root.as_deref())?;
    let roots = skills::roots(&root, workspace_root.as_deref(), &repositories, &members);
    let catalog = skills::load(inner, &SkillSettings::read(&settings)?, roots).await?;
    let place = (root, workspace_root.as_deref());
    let hooking = Hooking {
        inner,
        thread,
        events,
        model,
    };
    if let Some(skill) = catalog
        .get(&command.name)
        .filter(|skill| skill.user_invocable)
    {
        let firing = command.firing("slash_command", skill.source.as_str());
        let outcome = hooking.fire(place, &command, &firing).await?;
        return Ok(Expanded::invoking(content, skill, &command, outcome));
    }
    Box::pin(prompting(&hooking, place, &settings, command, content)).await
}

/// Expande o prompt MCP do comando, quando ele cita um, ou deixa o prompt como a pessoa o
/// escreveu.
async fn prompting(
    hooking: &Hooking<'_>,
    place: (PathBuf, Option<&Path>),
    settings: &Settings,
    command: Command,
    content: Vec<ContentBlock>,
) -> Result<Expanded, RuntimeError> {
    let Hooking { inner, thread, .. } = *hooking;
    let found = mcp_prompt::find(inner, thread, &place.0, settings, &command.name).await?;
    let Some(prompt) = found else {
        return Ok(Expanded::literal(content));
    };
    let fields = prompt.fields(&command.name, &command.args)?;
    let firing = command.firing("mcp_prompt", "mcp");
    let outcome = hooking.fire(place, &command, &firing).await?;
    let images = inner.instance.thread_files(thread);
    let messages = prompt.messages(&command.name, &fields, &images).await?;
    Ok(Expanded::prompting(content, &command, &messages, outcome))
}

/// Onde disparam os hooks da expansão: a thread, quem acompanha o envio e o modelo que responde
/// aos hooks `prompt`.
#[derive(Clone, Copy)]
struct Hooking<'a> {
    inner: &'a Inner,
    thread: ThreadId,
    events: &'a mpsc::UnboundedSender<TurnEvent>,
    model: &'a HookModel,
}

impl Hooking<'_> {
    /// Dispara o `UserPromptExpansion` com os hooks da thread, antes de existir um turno, e recusa
    /// o comando quando um hook recusa a expansão ou pede para parar.
    async fn fire(
        &self,
        place: (PathBuf, Option<&Path>),
        command: &Command,
        firing: &Firing,
    ) -> Result<Fired, RuntimeError> {
        let ThreadHooks { hooks, notices } =
            thread_hooks(self.inner, self.thread, place, self.events.clone()).await?;
        let Some(hooks) = hooks else {
            return Ok((Outcome::default(), notices));
        };
        let mut outcome = hooks
            .with_model(self.model)
            .fire(firing, &CancellationToken::new())
            .await;
        let refused = outcome.refusal.take().map(|refusal| refusal.reason);
        match refused.or_else(|| outcome.halt.take()) {
            Some(reason) => Err(RuntimeError::ExpansionRefused {
                command: command.name.clone(),
                reason,
            }),
            None => Ok((outcome, notices)),
        }
    }
}

/// O que os hooks da expansão responderam e os avisos da conferência das settings antes deles.
type Fired = (Outcome, Vec<ContentBlock>);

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
        content: Vec<ContentBlock>,
        skill: &Skill,
        command: &Command,
        fired: Fired,
    ) -> Self {
        let text = format!(
            "The person invoked the skill `{name}` with `/{name}`. Its instructions are below, \
             with the arguments already in place; follow them directly, without loading the \
             skill again with the `skill` tool.\n\n{}",
            skills::content(skill, &skill.with_arguments(&command.args)),
            name = skill.name,
        );
        Self {
            content: expanded(content, text, fired),
            invocation: Invocation(Some(Invoked {
                name: skill.name.clone(),
                file: skill.file.clone(),
                hooks: skill.hooks.clone(),
            })),
        }
    }

    /// O prompt com as mensagens do prompt MCP logo depois do texto, o contexto dos hooks e os
    /// avisos deles. Um prompt MCP não fica gravado como skill invocada: ele não tem hooks.
    fn prompting(
        content: Vec<ContentBlock>,
        command: &Command,
        messages: &str,
        fired: Fired,
    ) -> Self {
        let text = format!(
            "The person invoked the MCP prompt `{name}` with `/{name}`. Its messages are below, \
             with the arguments already in place; follow them directly.\n\n<mcp_prompt \
             name=\"{name}\">\n{messages}\n</mcp_prompt>",
            name = command.name,
        );
        Self::literal(expanded(content, text, fired))
    }
}

/// O prompt com o texto expandido logo depois do primeiro bloco, os avisos da conferência das
/// settings, o contexto dos hooks como lembretes e os avisos deles no fim.
fn expanded(
    mut content: Vec<ContentBlock>,
    text: String,
    (outcome, notices): Fired,
) -> Vec<ContentBlock> {
    content.insert(1, ContentBlock::Text { text });
    content.extend(notices);
    content.extend(outcome.context.iter().map(|context| ContentBlock::Text {
        text: hooks::reminder(HookEvent::UserPromptExpansion, context),
    }));
    content.extend(outcome.notices.into_iter().map(ContentBlock::Hook));
    content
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
