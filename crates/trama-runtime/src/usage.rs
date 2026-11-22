//! O registro de uso dos requests de um turno de provider (J19, J20, J26, J41): cada tentativa
//! que o provider mediu vira um registro, somado na tabela diária, no dia local do request.

use jiff::tz::TimeZone;
use trama_core::{CacheTtl, PricingTier, Purpose, Timestamp, TokenUsage};
use trama_db::{RequestRound, RequestUsage};

use crate::RuntimeError;
use crate::round::TurnContext;

/// O TTL de cache que os requests de hoje pedem: nenhum, até o cache do prompt chegar (J13).
const REQUESTED_TTL: Option<CacheTtl> = None;

/// O uso com a gravação dividida por TTL, pelo TTL que o request pediu (J41).
pub const fn resolved(usage: TokenUsage) -> TokenUsage {
    usage.resolved(REQUESTED_TTL)
}

/// Grava no registro as tentativas medidas de uma rodada que saiu em `requested_at` e devolve o
/// uso delas somado, com as parcelas, para o uso do turno. Sem tentativa medida, não grava nada.
pub async fn record_round(
    context: &TurnContext,
    round: u32,
    requested_at: Timestamp,
    attempts: &[TokenUsage],
) -> Result<Option<TokenUsage>, RuntimeError> {
    let attempts: Vec<_> = attempts.iter().copied().map(resolved).collect();
    let Some(total) = attempts.iter().copied().reduce(TokenUsage::plus) else {
        return Ok(None);
    };
    let turn = &context.turn;
    let model = bare_model(&turn.model.model_id).to_owned();
    let access = turn.model.provider_id.clone();
    let vendor = model_vendor(&access, &model);
    let local_day = local_day(requested_at, &context.inner.time_zone);
    let requests: Vec<_> = (0_u32..)
        .zip(attempts)
        .map(|(attempt, usage)| RequestUsage {
            thread: Some(turn.thread_id),
            round: Some(RequestRound {
                turn: turn.id,
                index: round,
            }),
            attempt,
            purpose: Purpose::Conversation,
            access_provider: access.clone(),
            model_provider: vendor.clone(),
            model: model.clone(),
            usage,
            pricing_tier: PricingTier::Standard,
            requested_ttl: REQUESTED_TTL,
            requested_at,
            local_day: local_day.clone(),
        })
        .collect();
    context
        .inner
        .db
        .run(move |db| db.record_requests(&requests))
        .await?;
    Ok(Some(total))
}

/// A data de `at` no fuso `zone`, `AAAA-MM-DD` (J20).
pub fn local_day(at: Timestamp, zone: &TimeZone) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| "1970-01-01".to_owned(),
        |at| at.to_zoned(zone.clone()).date().to_string(),
    )
}

/// O id do modelo sem o sufixo `[...]`, como o `[effort=high]`.
pub fn bare_model(id: &str) -> &str {
    match id.find('[') {
        Some(start) if id.ends_with(']') && start > 0 => &id[..start],
        _ => id,
    }
}

/// O vendor do modelo, o provider do modelo no registro: o dono dos providers próprios e, nos que
/// revendem modelos de outros (`OpenCode`, Copilot, `OpenRouter` e os custom), o dono pelo nome do
/// modelo, como o `vendor_identity` da referência. Sem um dono conhecido, o provider de acesso.
pub fn model_vendor(access: &str, model: &str) -> String {
    let own = match access {
        "anthropic" => Some("anthropic"),
        "openai" | "chatgpt" => Some("openai"),
        "google" => Some("google"),
        "grok" => Some("xai"),
        _ => None,
    };
    if let Some(own) = own {
        return own.to_owned();
    }
    let (prefix, name) = match model.split_once('/') {
        Some((prefix, name)) => (Some(prefix), name),
        None => (None, model),
    };
    let by_name = [
        ("claude-", "anthropic"),
        ("gpt-", "openai"),
        ("gemini-", "google"),
        ("grok-", "xai"),
    ]
    .into_iter()
    .find(|(start, _)| name.starts_with(start))
    .map(|(_, vendor)| vendor);
    by_name.or(prefix).unwrap_or(access).to_owned()
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
