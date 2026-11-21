//! A sessão dos hooks (I08 e I40 do grill do M4b): a thread é a sessão, e o `session_id` é o id
//! dela.
//!
//! O `SessionStart` dispara quando o processo começa a executar a thread num turno de provider,
//! uma vez por thread em cada processo: `startup` no primeiro turno da thread e `resume` nos
//! outros. Ele dispara também depois de cada compactação da thread, com `compact`. O contexto dos
//! hooks entra numa mensagem `user` do turno, que o request seguinte já leva: no começo do turno,
//! ou logo depois do marcador da compactação. A compactação nativa chega dentro de uma resposta,
//! e o `SessionStart` dela espera o começo da rodada seguinte da thread no processo, para o
//! contexto não ficar no meio da resposta. Numa thread de agente externo, os hooks são do agente
//! (I49).

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use serde_json::Map;
use trama_core::{ContentBlock, HookEvent, Message, Role, ThreadId};
use trama_hooks::Firing;

use crate::RuntimeError;
use crate::hooks::reminder;
use crate::round::TurnContext;
use crate::transcript;
use crate::turn_end::declares;

/// As threads que este processo começou a executar, e as que esperam o `SessionStart` de uma
/// compactação nativa.
#[derive(Debug, Default)]
pub struct Sessions {
    started: Mutex<HashSet<ThreadId>>,
    compacted: Mutex<HashSet<ThreadId>>,
}

impl Sessions {
    /// Marca a thread como começada e diz se ela ainda não tinha começado no processo.
    fn begin(&self, thread: ThreadId) -> bool {
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread)
    }

    /// Marca que a thread teve uma compactação nativa, cujo `SessionStart` vem na rodada seguinte.
    pub fn mark_compacted(&self, thread: ThreadId) {
        self.compacted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread);
    }

    /// Tira a marca da compactação nativa da thread e diz se ela estava lá.
    fn take_compacted(&self, thread: ThreadId) -> bool {
        self.compacted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&thread)
    }
}

/// Dispara, no começo da rodada, o `SessionStart` que a thread espera: na primeira rodada dela no
/// processo, com `startup` no primeiro turno dela e `resume` nos outros, e depois de uma
/// compactação nativa, com `compact`. O hook do começo da thread vê o transcript com o prompt do
/// turno.
pub async fn start(context: &TurnContext) -> Result<(), RuntimeError> {
    let thread = context.turn.thread_id;
    if context.inner.sessions.begin(thread) {
        let source = if context.turn.index == 0 {
            "startup"
        } else {
            "resume"
        };
        if declares(&context.hooks, HookEvent::SessionStart) {
            transcript::sync(&context.inner, thread).await;
        }
        fire(context, source).await?;
    }
    if context.inner.sessions.take_compacted(thread) {
        fire(context, "compact").await?;
    }
    Ok(())
}

/// Dispara o `SessionStart` com `compact` logo depois de uma compactação da thread e devolve a
/// mensagem com o contexto dos hooks, que entra depois do marcador.
pub async fn after_compaction(context: &TurnContext) -> Result<Option<Message>, RuntimeError> {
    fire(context, "compact").await
}

async fn fire(context: &TurnContext, source: &str) -> Result<Option<Message>, RuntimeError> {
    if !declares(&context.hooks, HookEvent::SessionStart) {
        return Ok(None);
    }
    let Some(hooks) = context.turn_hooks() else {
        return Ok(None);
    };
    let mut fields = Map::new();
    fields.insert("source".to_owned(), source.into());
    fields.insert(
        "model".to_owned(),
        context.turn.model.model_id.clone().into(),
    );
    let firing = Firing {
        event: HookEvent::SessionStart,
        subject: Some(source.to_owned()),
        fields,
    };
    let outcome = hooks.fire(&firing, &context.cancel).await;
    let reminders: Vec<String> = outcome
        .context
        .iter()
        .map(|text| reminder(HookEvent::SessionStart, text))
        .collect();
    let content: Vec<ContentBlock> = (!reminders.is_empty())
        .then(|| ContentBlock::Text {
            text: reminders.join("\n"),
        })
        .into_iter()
        .chain(outcome.notices.into_iter().map(ContentBlock::Hook))
        .collect();
    if content.is_empty() {
        return Ok(None);
    }
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let message = context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, Role::User, content.clone(), version)
        })
        .await?;
    Ok(Some(message))
}
