//! O `Stop` do turno de provider (F10, I17 do grill do M4b, H15 do M4).
//!
//! O `Stop` dispara antes de fechar um turno `completed` sem `max_tokens`, com a última resposta
//! e o `stop_hook_active`. Um bloqueio, ou um `additionalContext`, continua o turno: a resposta
//! fica gravada, o motivo e os contextos viram uma mensagem `user` e o turno faz mais uma rodada,
//! como no Claude Code. Isso vale até [`MAX_STOP_CONTINUATIONS_SETTING`] vezes seguidas, contadas
//! desde a última rodada com tools. Um turno que o freio de repetição (H15) ou um hook já parou
//! não continua, nem o que chegou ao limite: os hooks que pediram mais trabalho ganham um aviso.
//!
//! Numa filha nativa (#188, L110), o `SubagentStop` toma o lugar do `Stop`, como no Claude Code,
//! em que o `Stop` é só do agente principal: o matcher casa o id do perfil, a entrada leva também
//! o `agent_id`, o `agent_type` e o `agent_transcript_path`, e um bloqueio mantém a filha rodando,
//! com o `reason` como a próxima instrução, sob o mesmo limite.

use serde_json::{Map, Value};
use trama_core::{
    ContentBlock, HookEvent, HookNotice, HookNoticeKind, Role, TurnEndHook, TurnState,
};
use trama_db::TurnReply;
use trama_hooks::{Firing, Outcome};

use crate::hooks::reminder;
use crate::round::{RoundEnd, TurnContext};
use crate::transcript;
use crate::turn_end::{self, append, declares, last_reply};
use crate::{RuntimeError, TurnEvent};

/// A setting do limite de vezes seguidas que o `Stop` continua o turno (I17).
pub const MAX_STOP_CONTINUATIONS_SETTING: &str = "max_stop_hook_continuations";

/// O limite padrão, o do Claude Code.
pub const MAX_STOP_CONTINUATIONS: u32 = 8;

/// O que fazer com o turno que ia fechar, depois do `Stop`.
#[derive(Debug)]
pub enum Ending {
    /// Um hook pediu mais trabalho: a resposta e o pedido estão gravados, e o turno faz mais uma
    /// rodada.
    Continue,
    /// O turno fecha com esta resposta, que leva os avisos dos hooks.
    Close(Option<TurnReply>),
}

/// As continuações do `Stop` num turno: quantas seguidas desde a última rodada com tools, e se
/// alguma já continuou o turno, o `stop_hook_active` do Claude Code.
#[derive(Debug, Default)]
pub struct Stops {
    streak: u32,
    active: bool,
}

impl Stops {
    /// Conta a rodada que terminou: uma rodada com tools zera as continuações seguidas.
    pub const fn round(&mut self, end: &RoundEnd) {
        if matches!(end, RoundEnd::Tools) {
            self.streak = 0;
        }
    }

    /// Dispara o `Stop` antes de fechar um turno em `state`, se o estado pede, e diz se o turno
    /// fecha ou continua. O turno sem `reply` parou pelo freio de repetição ou por um hook e não
    /// continua; `limit` é o limite de continuações seguidas, e 0 o tira.
    pub async fn stop(
        &mut self,
        context: &TurnContext,
        reply: Option<TurnReply>,
        state: &TurnState,
        limit: u32,
    ) -> Result<Ending, RuntimeError> {
        let event = end_event(context);
        if TurnEndHook::for_state(state) != Some(TurnEndHook::Stop)
            || !declares(&context.hooks, event)
        {
            return Ok(Ending::Close(reply));
        }
        let Some(hooks) = context.turn_hooks() else {
            return Ok(Ending::Close(reply));
        };
        let replied = reply.is_some();
        let last = match &reply {
            // A resposta do fim do stream ainda não passou pelo banco: o hook a recebe redigida.
            Some(reply) => context
                .inner
                .redactions()
                .text(&turn_end::text(content(reply)))
                .into_owned(),
            None => last_reply(&context.inner, context.turn.thread_id, context.turn.id).await?,
        };
        let reply = settle(context, reply).await?;
        transcript::sync(&context.inner, context.turn.thread_id).await;
        let mut outcome = hooks
            .fire(&self.firing(context, last), &context.cancel)
            .await;
        let feedback = feedback(event, &outcome)
            .filter(|_| !outcome.interrupted && !context.cancel.is_cancelled());
        let Some(feedback) = feedback else {
            return Ok(Ending::Close(with_notices(reply, outcome.notices)));
        };
        if let Some(why) = self.held(event, replied, limit) {
            let ignored = ignored(event, &outcome.notices, &why);
            for notice in &ignored {
                context.notify(TurnEvent::Hook(notice.clone()));
            }
            outcome.notices.extend(ignored);
            return Ok(Ending::Close(with_notices(reply, outcome.notices)));
        }
        let asked = std::iter::once(ContentBlock::Text { text: feedback })
            .chain(outcome.notices.into_iter().map(ContentBlock::Hook))
            .collect();
        append(context, Role::User, asked).await?;
        self.streak += 1;
        self.active = true;
        Ok(Ending::Continue)
    }

    /// Por que o turno fecha apesar do pedido para continuar, se fecha.
    fn held(&self, event: HookEvent, replied: bool, limit: u32) -> Option<String> {
        if !replied {
            return Some(
                "o turno já tinha parado pelo freio de repetição ou por um hook".to_owned(),
            );
        }
        let times = if limit == 1 {
            "1 vez seguida".to_owned()
        } else {
            format!("{limit} vezes seguidas")
        };
        (limit != 0 && self.streak >= limit).then(|| {
            format!(
                "o turno já continuou {times} por um {event}, o limite de \
                 {MAX_STOP_CONTINUATIONS_SETTING}"
            )
        })
    }

    fn firing(&self, context: &TurnContext, last: String) -> Firing {
        let profile = context.subagents.profile();
        let mut fields = profile.map_or_else(Map::new, |profile| {
            let mut fields = agent_fields(context, profile);
            let transcript = context.inner.instance.transcript(context.turn.thread_id);
            fields.insert(
                "agent_transcript_path".to_owned(),
                transcript.display().to_string().into(),
            );
            fields
        });
        fields.insert("stop_hook_active".to_owned(), self.active.into());
        fields.insert("last_assistant_message".to_owned(), last.into());
        Firing {
            event: end_event(context),
            subject: profile.map(str::to_owned),
            aliases: Vec::new(),
            fields,
        }
    }
}

/// The hook that fires when the model ends the turn: the `SubagentStop` in a native child, the
/// `Stop` elsewhere.
fn end_event(context: &TurnContext) -> HookEvent {
    if context.subagents.profile().is_some() {
        HookEvent::SubagentStop
    } else {
        HookEvent::Stop
    }
}

/// The fields every hook of a native child gets (L110): the child's id as the `agent_id` and its
/// profile id as the `agent_type`, which the matcher matches.
pub fn agent_fields(context: &TurnContext, profile: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert(
        "agent_id".to_owned(),
        context.turn.thread_id.to_string().into(),
    );
    fields.insert("agent_type".to_owned(), profile.into());
    fields
}

/// Acorda o turno que ia fechar quando um hook `asyncRewake` da thread saiu com 2 enquanto ele
/// estava aberto, como no Claude Code (§5.5 de `docs/research/m4b-claude-code-hooks.md`): a
/// resposta fica gravada, o que os hooks em segundo plano deixaram vira a mensagem que o modelo
/// lê, e o turno faz mais uma rodada. Só um turno `completed` que o modelo fechou acorda, como o
/// que o `Stop` continua; um `asyncRewake` que sai depois que o turno fechou não acorda nada.
pub async fn rewake(
    context: &TurnContext,
    reply: Option<TurnReply>,
    state: &TurnState,
) -> Result<Ending, RuntimeError> {
    let session = context.turn.thread_id.to_string();
    if reply.is_none()
        || TurnEndHook::for_state(state) != Some(TurnEndHook::Stop)
        || context.cancel.is_cancelled()
        || !context.inner.hooks.wakes(&session)
    {
        return Ok(Ending::Close(reply));
    }
    let reply = settle(context, reply).await?;
    if crate::hooks::deliver_later(context).await? {
        transcript::sync(&context.inner, context.turn.thread_id).await;
        return Ok(Ending::Continue);
    }
    Ok(Ending::Close(reply))
}

/// O que o modelo lê de um `Stop` que pede mais trabalho: o motivo do bloqueio e os contextos.
/// `None` quando nenhum hook pede, ou quando um pede para o agente parar.
fn feedback(event: HookEvent, outcome: &Outcome) -> Option<String> {
    if outcome.halt.is_some() {
        return None;
    }
    let reason = outcome
        .refusal
        .as_ref()
        .map(|refusal| match refusal.reason.as_str() {
            "" => format!(
                "{event} hook feedback:\nA {event} hook asked to keep working before ending the \
                 turn."
            ),
            reason => format!("{event} hook feedback:\n{reason}"),
        });
    let parts: Vec<String> = reason
        .into_iter()
        .chain(
            outcome
                .context
                .iter()
                .map(|context| reminder(event, context)),
        )
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// O aviso, para cada hook que pediu mais trabalho, de que o turno fechou mesmo assim.
fn ignored(event: HookEvent, notices: &[HookNotice], why: &str) -> Vec<HookNotice> {
    let mut hooks: Vec<&str> = Vec::new();
    for notice in notices {
        if matches!(
            notice.kind,
            HookNoticeKind::Blocked | HookNoticeKind::Context
        ) && !hooks.contains(&notice.hook.as_str())
        {
            hooks.push(&notice.hook);
        }
    }
    hooks
        .into_iter()
        .map(|hook| HookNotice {
            event,
            subject: None,
            hook: hook.to_owned(),
            kind: HookNoticeKind::Ignored,
            text: why.to_owned(),
        })
        .collect()
}

/// Os blocos da resposta que fecha o turno.
fn content(reply: &TurnReply) -> &[ContentBlock] {
    match reply {
        TurnReply::Append(content) | TurnReply::Replace { content, .. } => content,
    }
}

/// A resposta que fecha o turno com os avisos dos hooks no fim; sem resposta, uma mensagem só
/// com eles, que o modelo não lê.
fn with_notices(reply: Option<TurnReply>, notices: Vec<HookNotice>) -> Option<TurnReply> {
    if notices.is_empty() {
        return reply;
    }
    let notices = notices.into_iter().map(ContentBlock::Hook);
    Some(match reply {
        Some(TurnReply::Append(content)) => {
            TurnReply::Append(content.into_iter().chain(notices).collect())
        }
        Some(TurnReply::Replace { message, content }) => TurnReply::Replace {
            message,
            content: content.into_iter().chain(notices).collect(),
        },
        None => TurnReply::Append(notices.collect()),
    })
}

/// Grava a resposta que fecha o turno antes do `Stop`, para o transcript que o hook lê já a ter,
/// como no Claude Code: no lugar do parcial, ou numa mensagem nova, que o fechamento troca no
/// lugar. Uma resposta sem blocos fica como estava.
async fn settle(
    context: &TurnContext,
    reply: Option<TurnReply>,
) -> Result<Option<TurnReply>, RuntimeError> {
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    Ok(match reply {
        Some(TurnReply::Replace { message, content }) if !content.is_empty() => {
            let written = content.clone();
            context
                .inner
                .db
                .write(thread, move |db, version| {
                    db.update_message(message, written.clone(), version)
                })
                .await?;
            Some(TurnReply::Replace { message, content })
        }
        Some(TurnReply::Append(content)) if !content.is_empty() => {
            let written = content.clone();
            let message = context
                .inner
                .db
                .write(thread, move |db, version| {
                    db.append_message(turn, Role::Assistant, written.clone(), version)
                })
                .await?;
            Some(TurnReply::Replace {
                message: message.id,
                content,
            })
        }
        reply => reply,
    })
}
