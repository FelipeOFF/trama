//! Os hooks da compactação (I01, I19, I41 do grill do M4b) numa rodada, com `trigger: "auto"`.
//!
//! The compaction the person asks for between turns ("Compact Now", #151) fires them with
//! `trigger: "manual"`, in `manual.rs`.
//!
//! O `PreCompact` dispara antes do resumo e do Jev, e um bloqueio adia a compactação para a rodada
//! seguinte, menos quando a thread não cabe mais na janela: aí a compactação segue, e um aviso diz
//! que o bloqueio foi ignorado. O texto puro dele vira instrução do resumo. Na compactação nativa,
//! que o provider faz dentro do request, o `PreCompact` e o `PostCompact` disparam juntos depois
//! dela, e o `PreCompact` não bloqueia. O `PostCompact` dispara depois de cada compactação, com o
//! resumo legível, quando há um. A entrada dos dois leva o método em `trama_compaction_method`. Os
//! avisos ficam no transcript, numa mensagem que o modelo não lê.

use serde_json::{Map, Value};
use trama_core::{
    Compaction, CompactionMethod, ContentBlock, HookEvent, HookNotice, HookNoticeKind, Role,
};
use trama_hooks::{Firing, Outcome};

use crate::round::TurnContext;
use crate::transcript;
use crate::turn_end::{append, declares};
use crate::{RuntimeError, TurnEvent};

/// O único `trigger` do Trama.
const TRIGGER: &str = "auto";

/// Por que o bloqueio de um `PreCompact` não segurou a compactação da thread que não cabe mais na
/// janela.
const DOES_NOT_FIT: &str = "a thread não cabe mais na janela do modelo, e a compactação seguiu";

/// Por que o bloqueio de um `PreCompact` da compactação nativa não muda nada.
const ALREADY_COMPACTED: &str = "o provider já tinha compactado a thread";

/// O que o `PreCompact` decidiu sobre a compactação antes do request.
#[derive(Debug, Default)]
pub struct Before {
    /// Se um hook adiou a compactação para a rodada seguinte.
    pub postponed: bool,
    /// As instruções dos hooks para o resumo, uma por parágrafo.
    pub instructions: Option<String>,
}

/// Dispara o `PreCompact` antes de compactar a thread pelo método. Com `must`, a thread não cabe
/// mais na janela, e um bloqueio não adia a compactação.
pub async fn before(
    context: &TurnContext,
    method: CompactionMethod,
    must: bool,
) -> Result<Before, RuntimeError> {
    let unblockable = must.then_some(DOES_NOT_FIT);
    let Some(outcome) = pre_compact(context, method, unblockable).await? else {
        return Ok(Before::default());
    };
    let instructions = (!outcome.compact_instructions.is_empty())
        .then(|| outcome.compact_instructions.join("\n\n"));
    Ok(Before {
        postponed: outcome.refusal.is_some() && !must,
        instructions,
    })
}

/// Dispara o `PostCompact` da compactação que o marcador gravou.
pub async fn after(context: &TurnContext, marker: &Compaction) -> Result<(), RuntimeError> {
    let method = marker.content.method();
    let summary = marker.content.readable_summary().map(str::to_owned);
    let mut fields = Map::new();
    fields.insert("compact_summary".to_owned(), summary.into());
    if let Some(outcome) = fire(context, HookEvent::PostCompact, method, fields).await {
        keep(context, outcome.notices).await?;
    }
    Ok(())
}

/// Dispara, depois da compactação nativa que o marcador gravou, o `PreCompact`, que não bloqueia
/// nem instrui nada, e o `PostCompact`.
pub async fn native(context: &TurnContext, marker: &Compaction) -> Result<(), RuntimeError> {
    if declares(&context.hooks, HookEvent::PreCompact) {
        transcript::sync(&context.inner, context.turn.thread_id).await;
    }
    pre_compact(context, marker.content.method(), Some(ALREADY_COMPACTED)).await?;
    after(context, marker).await
}

/// Dispara o `PreCompact` e guarda os avisos dele. Com `unblockable`, um bloqueio não segura a
/// compactação, e um aviso diz por quê.
async fn pre_compact(
    context: &TurnContext,
    method: CompactionMethod,
    unblockable: Option<&str>,
) -> Result<Option<Outcome>, RuntimeError> {
    let mut fields = Map::new();
    fields.insert("custom_instructions".to_owned(), Value::Null);
    let Some(mut outcome) = fire(context, HookEvent::PreCompact, method, fields).await else {
        return Ok(None);
    };
    if let (Some(_), Some(why)) = (&outcome.refusal, unblockable) {
        let ignored = ignored(&outcome.notices, why);
        for notice in &ignored {
            context.notify(TurnEvent::Hook(notice.clone()));
        }
        outcome.notices.extend(ignored);
    }
    keep(context, std::mem::take(&mut outcome.notices)).await?;
    Ok(Some(outcome))
}

/// Dispara o evento da compactação pelo método, com estes campos além do `trigger` e do método, se
/// algum hook o declara.
async fn fire(
    context: &TurnContext,
    event: HookEvent,
    method: CompactionMethod,
    mut fields: Map<String, Value>,
) -> Option<Outcome> {
    if !declares(&context.hooks, event) {
        return None;
    }
    let hooks = context.turn_hooks()?;
    fields.insert("trigger".to_owned(), TRIGGER.into());
    fields.insert("trama_compaction_method".to_owned(), method.as_str().into());
    let firing = Firing {
        event,
        subject: Some(TRIGGER.to_owned()),
        aliases: Vec::new(),
        fields,
    };
    Some(hooks.fire(&firing, &context.cancel).await)
}

/// O aviso, para cada hook que bloqueou, de que a compactação seguiu mesmo assim.
fn ignored(notices: &[HookNotice], why: &str) -> Vec<HookNotice> {
    let mut hooks: Vec<&str> = Vec::new();
    for notice in notices {
        if notice.kind == HookNoticeKind::Blocked && !hooks.contains(&notice.hook.as_str()) {
            hooks.push(&notice.hook);
        }
    }
    hooks
        .into_iter()
        .map(|hook| HookNotice {
            event: HookEvent::PreCompact,
            subject: Some(TRIGGER.to_owned()),
            hook: hook.to_owned(),
            kind: HookNoticeKind::Ignored,
            text: why.to_owned(),
        })
        .collect()
}

/// Guarda os avisos no transcript, numa mensagem `user` só com eles.
async fn keep(context: &TurnContext, notices: Vec<HookNotice>) -> Result<(), RuntimeError> {
    if notices.is_empty() {
        return Ok(());
    }
    let content = notices.into_iter().map(ContentBlock::Hook).collect();
    append(context, Role::User, content).await
}
