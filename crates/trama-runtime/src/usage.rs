//! O registro de uso dos requests ao modelo (J19, J20, J24, J26, J41): cada tentativa que o
//! provider mediu vira um registro, somado na tabela diária, no dia local do request. As rodadas
//! da conversa e os pedidos auxiliares gravam pelo mesmo caminho, cada um com o seu `purpose`.

use jiff::tz::TimeZone;
use trama_core::{CacheTtl, PricingTier, Purpose, ThreadId, Timestamp, TokenUsage};
use trama_db::{CacheStamp, RequestRound, RequestUsage};

use crate::RuntimeError;
use crate::pricing;
use crate::round::TurnContext;
use crate::runtime::{Inner, Runtime};

/// Quem fez um request medido e para quê: a thread e a rodada, quando há, o `purpose` e o
/// provider e o modelo por onde ele saiu.
#[derive(Debug, Clone)]
pub struct Requested {
    pub thread: Option<ThreadId>,
    pub round: Option<RequestRound>,
    pub purpose: Purpose,
    /// O provider pelo qual o request saiu.
    pub access_provider: String,
    /// O vendor do modelo; sem ele, o dono pelo nome do modelo.
    pub model_provider: Option<String>,
    /// O id do modelo, com ou sem o sufixo `[...]`.
    pub model: String,
    /// O TTL de cache que o request pediu.
    pub requested_ttl: Option<CacheTtl>,
    /// Quando o request saiu.
    pub requested_at: Timestamp,
}

/// Grava no registro as tentativas medidas de um request e devolve o uso delas somado, com as
/// parcelas. Sem tentativa medida, não grava nada.
pub async fn record(
    inner: &Inner,
    requested: Requested,
    attempts: &[TokenUsage],
) -> Result<Option<TokenUsage>, RuntimeError> {
    record_stamped(inner, requested, attempts, None).await
}

/// Como [`record`], com a impressão de cache do request de conversa na tentativa que valeu.
async fn record_stamped(
    inner: &Inner,
    requested: Requested,
    attempts: &[TokenUsage],
    stamp: Option<CacheStamp>,
) -> Result<Option<TokenUsage>, RuntimeError> {
    // Sem o detalhe do provider, a gravação conta no TTL que o request pediu (J41).
    let attempts: Vec<_> = attempts
        .iter()
        .map(|usage| usage.resolved(requested.requested_ttl))
        .collect();
    let Some(total) = attempts.iter().copied().reduce(TokenUsage::plus) else {
        return Ok(None);
    };
    let model = bare_model(&requested.model).to_owned();
    let vendor = requested
        .model_provider
        .unwrap_or_else(|| model_vendor(&requested.access_provider, &model));
    let local_day = local_day(requested.requested_at, &inner.time_zone);
    // O preço e a retenção valem só na instância; um arquivo que não se lê não impede a gravação.
    let settings = inner.live_settings(None).unwrap_or_default();
    let price = pricing::lookup(
        &settings,
        &requested.access_provider,
        &vendor,
        &model,
        &local_day,
    );
    let requests: Vec<_> = (0_u32..)
        .zip(attempts)
        .map(|(attempt, usage)| RequestUsage {
            thread: requested.thread,
            round: requested.round,
            attempt,
            purpose: requested.purpose,
            access_provider: requested.access_provider.clone(),
            model_provider: vendor.clone(),
            model: model.clone(),
            pricing_tier: price
                .as_ref()
                .map_or(PricingTier::Standard, |price| price.tier_of(&usage)),
            usage,
            requested_ttl: requested.requested_ttl,
            requested_at: requested.requested_at,
            local_day: local_day.clone(),
        })
        .collect();
    let retention = settings
        .get::<u32>(RETENTION_SETTING)
        .ok()
        .flatten()
        .filter(|days| *days > 0)
        .map(|days| (local_day.clone(), first_kept_day(&local_day, days)));
    inner
        .db
        .run(move |db| {
            if let Some((today, keep_from)) = retention {
                db.prune_usage(&today, &keep_from)?;
            }
            match &stamp {
                Some(stamp) => db.record_stamped_requests(&requests, stamp),
                None => db.record_requests(&requests),
            }
        })
        .await?;
    Ok(Some(total))
}

/// Grava as tentativas medidas da rodada em curso da conversa, que saiu em `requested_at`, com a
/// impressão de cache do request quando uma tentativa valeu, e devolve o uso delas somado, para o
/// uso do turno.
pub async fn record_round(
    context: &TurnContext,
    requested_at: Timestamp,
    attempts: &[TokenUsage],
    stamp: Option<CacheStamp>,
) -> Result<Option<TokenUsage>, RuntimeError> {
    let turn = &context.turn;
    let requested = Requested {
        thread: Some(turn.thread_id),
        round: Some(context.request_round()),
        purpose: Purpose::Conversation,
        access_provider: turn.model.provider_id.clone(),
        model_provider: None,
        model: turn.model.model_id.clone(),
        requested_ttl: context.prompt_cache.map(|cache| cache.ttl),
        requested_at,
    };
    record_stamped(&context.inner, requested, attempts, stamp).await
}

/// O uso que ficou fora do registro num período (J24).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageGaps {
    /// As compactações pelo Jev cuja resposta veio sem uso.
    pub jev_compactions: u64,
}

impl Runtime {
    /// O uso que ficou fora do registro nos últimos `days` dias locais, contando hoje: o período
    /// começa à meia-noite do primeiro deles, no fuso do runtime. Com 0 dias, conta só hoje.
    pub async fn usage_gaps(&self, days: u32) -> Result<UsageGaps, RuntimeError> {
        let since = period_start(self.inner.clock.now(), &self.inner.time_zone, days);
        let jev_compactions = self
            .inner
            .db
            .run(move |db| db.compactions_without_usage(since))
            .await?;
        Ok(UsageGaps { jev_compactions })
    }
}

/// A meia-noite local do primeiro dos últimos `days` dias até `now`, contando o de `now`.
fn period_start(now: Timestamp, zone: &TimeZone, days: u32) -> Timestamp {
    let Ok(now) = jiff::Timestamp::from_millisecond(now.as_millis()) else {
        return Timestamp::from_millis(0);
    };
    let back = i64::from(days.saturating_sub(1));
    now.to_zoned(zone.clone())
        .date()
        .checked_sub(jiff::Span::new().days(back))
        .and_then(|first| first.to_zoned(zone.clone()))
        .map_or(Timestamp::from_millis(0), |start| {
            Timestamp::from_millis(start.timestamp().as_millisecond())
        })
}

/// A setting da retenção do uso, em dias locais; `0` guarda tudo (J21).
pub const RETENTION_SETTING: &str = "usage.retention_days";

/// O primeiro dia que a retenção de `days` dias guarda quando hoje é `today`, contando hoje.
pub fn first_kept_day(today: &str, days: u32) -> String {
    let back = i64::from(days.saturating_sub(1));
    today
        .parse::<jiff::civil::Date>()
        .ok()
        .and_then(|day| day.checked_sub(jiff::Span::new().days(back)).ok())
        .map_or_else(|| today.to_owned(), |day| day.to_string())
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
        ("kimi-", "moonshot"),
    ]
    .into_iter()
    .find(|(start, _)| name.starts_with(start))
    .map(|(_, vendor)| vendor);
    by_name.or(prefix).unwrap_or(access).to_owned()
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
