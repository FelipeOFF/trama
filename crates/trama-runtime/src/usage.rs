//! O registro de uso dos requests ao modelo (J19, J20, J24, J26, J41): cada tentativa que o
//! provider mediu vira um registro, somado na tabela diária, no dia local do request. As rodadas
//! da conversa e os pedidos auxiliares gravam pelo mesmo caminho, cada um com o seu `purpose`.

use jiff::tz::TimeZone;
use trama_core::{
    AgentUsage, CacheTtl, PricingTier, Purpose, ThreadId, Timestamp, TokenUsage, Turn,
};
use trama_db::{AgentCost, AgentTurnUsage, CacheStamp, RequestRound, RequestUsage, UsageGapCounts};
use trama_llm::pricing::{canonical_model, catalog_models, prices};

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
    attempts: &Attempts,
) -> Result<Option<TokenUsage>, RuntimeError> {
    record_stamped(inner, requested, attempts, None).await
}

/// Como [`record`], com a impressão de cache do request de conversa na tentativa que valeu.
async fn record_stamped(
    inner: &Inner,
    requested: Requested,
    attempts: &Attempts,
    stamp: Option<CacheStamp>,
) -> Result<Option<TokenUsage>, RuntimeError> {
    // Sem o detalhe do provider, a gravação conta no TTL que o request pediu (J41).
    let metered_api = attempts.metered_api;
    let attempts: Vec<_> = attempts
        .tokens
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
        .map(|(attempt, usage)| {
            request_usage(
                Recorded {
                    thread: requested.thread,
                    round: requested.round,
                    attempt,
                    purpose: requested.purpose,
                    access_provider: &requested.access_provider,
                    metered_api,
                    model_provider: &vendor,
                    model: &model,
                    requested_ttl: requested.requested_ttl,
                    requested_at: requested.requested_at,
                    local_day: &local_day,
                },
                usage,
                price.as_ref(),
            )
        })
        .collect();
    pruned_then(inner, &settings, &local_day, move |db| match &stamp {
        Some(stamp) => db.record_stamped_requests(&requests, stamp),
        None => db.record_requests(&requests),
    })
    .await?;
    Ok(Some(total))
}

/// De onde vem um registro de request, sem o uso e a faixa.
struct Recorded<'a> {
    thread: Option<ThreadId>,
    round: Option<RequestRound>,
    attempt: u32,
    purpose: Purpose,
    access_provider: &'a str,
    metered_api: bool,
    model_provider: &'a str,
    model: &'a str,
    requested_ttl: Option<CacheTtl>,
    requested_at: Timestamp,
    local_day: &'a str,
}

/// O registro de um request com o uso dele e a faixa pelo preço que vale, `standard` sem preço
/// (J42).
fn request_usage(
    recorded: Recorded<'_>,
    usage: TokenUsage,
    price: Option<&pricing::ModelPrice>,
) -> RequestUsage {
    RequestUsage {
        thread: recorded.thread,
        round: recorded.round,
        attempt: recorded.attempt,
        purpose: recorded.purpose,
        access_provider: recorded.access_provider.to_owned(),
        metered_api: recorded.metered_api,
        model_provider: recorded.model_provider.to_owned(),
        model: recorded.model.to_owned(),
        pricing_tier: price.map_or(PricingTier::Standard, |price| price.tier_of(&usage)),
        usage,
        requested_ttl: recorded.requested_ttl,
        requested_at: recorded.requested_at,
        local_day: recorded.local_day.to_owned(),
    }
}

/// Poda o registro pela retenção das settings, no dia `today`, e grava com `write`, na mesma ida
/// ao banco.
async fn pruned_then(
    inner: &Inner,
    settings: &crate::settings::Settings,
    today: &str,
    write: impl FnOnce(&mut trama_db::Db) -> Result<(), trama_db::DbError> + Send + 'static,
) -> Result<(), RuntimeError> {
    let retention = retention(settings, today);
    inner
        .db
        .run(move |db| {
            if let Some((today, keep_from)) = retention {
                db.prune_usage(&today, &keep_from)?;
            }
            write(db)
        })
        .await?;
    Ok(())
}

/// O dia de hoje e o primeiro que a retenção guarda, quando há uma.
fn retention(settings: &crate::settings::Settings, today: &str) -> Option<(String, String)> {
    kept_from(settings, today).map(|keep_from| (today.to_owned(), keep_from))
}

/// O primeiro dia que a retenção das settings guarda quando hoje é `today`; `None` sem retenção.
fn kept_from(settings: &crate::settings::Settings, today: &str) -> Option<String> {
    settings
        .get::<u32>(RETENTION_SETTING)
        .ok()
        .flatten()
        .filter(|days| *days > 0)
        .map(|days| first_kept_day(today, days))
}

/// O dia desde o qual o registro está completo quando hoje é `today` (J44): o mais recente entre o
/// dia do `tracking_since` e o primeiro que a retenção guarda.
pub fn recorded_since(
    settings: &crate::settings::Settings,
    tracking_since: Timestamp,
    zone: &TimeZone,
    today: &str,
) -> String {
    let tracked = local_day(tracking_since, zone);
    kept_from(settings, today)
        .into_iter()
        .chain([tracked])
        .max()
        .unwrap_or_default()
}

/// Grava o uso que o agente informou no fim do turno ACP `turn`, na sessão `session_id` (J25,
/// J43): um request por modelo do `_meta` ou, sem ele, o `usage` do fim do prompt no modelo do
/// turno, e a diferença do custo acumulado da sessão. Sem nada informado, o turno fica marcado
/// como sem uso.
pub async fn record_agent_turn(
    inner: &Inner,
    turn: &Turn,
    session_id: String,
    reported: AgentUsage,
) -> Result<(), RuntimeError> {
    let access = turn.model.provider_id.clone();
    let model = bare_model(&turn.model.model_id).to_owned();
    let now = inner.clock.now();
    let local_day = local_day(now, &inner.time_zone);
    let settings = inner.live_settings(None).unwrap_or_default();
    // O `_meta` por modelo vence; o `usage` do fim do prompt conta no modelo do turno.
    let counted: Vec<(String, TokenUsage)> = if reported.models.is_empty() {
        reported
            .turn
            .map(|usage| (model.clone(), usage))
            .into_iter()
            .collect()
    } else {
        reported
            .models
            .iter()
            // O `trama-acp` já tirou o sufixo `[...]` do modelo.
            .map(|count| (count.model.clone(), count.tokens))
            .collect()
    };
    // Cada modelo informado é um registro da rodada 0, com a posição dele na lista como a
    // tentativa.
    let requests = (0_u32..)
        .zip(counted)
        .map(|(attempt, (name, usage))| {
            // Sem o detalhe do TTL, a gravação conta como 5 min (J41).
            let usage = usage.resolved(None);
            let vendor = agent_model_vendor(&access, &name);
            let price = pricing::lookup(&settings, &access, &vendor, &name, &local_day);
            request_usage(
                Recorded {
                    thread: Some(turn.thread_id),
                    round: Some(RequestRound {
                        turn: turn.id,
                        index: 0,
                    }),
                    attempt,
                    purpose: Purpose::Conversation,
                    access_provider: &access,
                    metered_api: false,
                    model_provider: &vendor,
                    model: &name,
                    requested_ttl: None,
                    requested_at: now,
                    local_day: &local_day,
                },
                usage,
                price.as_ref(),
            )
        })
        .collect();
    // Um custo negativo ou sem moeda não se soma a nada: fica de fora, e os tokens seguem.
    let cost = reported.cost.and_then(|cost| {
        let cumulative = cost.amount.as_f64().filter(|amount| *amount >= 0.0)?;
        (!cost.currency.trim().is_empty()).then(|| AgentCost {
            session_id: session_id.clone(),
            currency: cost.currency,
            cumulative,
        })
    });
    let usage = AgentTurnUsage {
        thread: turn.thread_id,
        turn: turn.id,
        model_provider: agent_model_vendor(&access, &model),
        access_provider: access,
        model,
        session_id,
        requests,
        cost,
        requested_at: now,
        local_day: local_day.clone(),
    };
    pruned_then(inner, &settings, &local_day, move |db| {
        db.record_agent_turn(&usage).map(drop)
    })
    .await
}

/// O provider do modelo que um agente informou: o vendor do modelo quando o catálogo embutido o
/// reconhece, e o próprio agente nos outros casos.
pub fn agent_model_vendor(agent: &str, model: &str) -> String {
    let priced = prices().iter().map(|price| (price.vendor, price.model));
    catalog_models()
        .into_iter()
        .chain(priced)
        .find(|(vendor, id)| canonical_model(vendor, model) == *id)
        .map_or_else(|| agent.to_owned(), |(vendor, _)| vendor.to_owned())
}

/// Grava as tentativas medidas da rodada em curso da conversa, que saiu em `requested_at` pedindo
/// o `requested_ttl`, com a impressão de cache do request quando uma tentativa valeu, e devolve o
/// uso delas somado, para o uso do turno.
pub async fn record_round(
    context: &TurnContext,
    requested_at: Timestamp,
    requested_ttl: Option<CacheTtl>,
    attempts: &Attempts,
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
        requested_ttl,
        requested_at,
    };
    record_stamped(&context.inner, requested, attempts, stamp).await
}

/// O uso que o provider mediu e como cobrou os requests que o informaram.
#[derive(Debug, Default)]
pub struct Attempts {
    pub tokens: Vec<TokenUsage>,
    pub metered_api: bool,
}

impl From<Vec<TokenUsage>> for Attempts {
    fn from(tokens: Vec<TokenUsage>) -> Self {
        Self {
            tokens,
            metered_api: false,
        }
    }
}

/// O uso que ficou fora do registro num período (J24).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageGaps {
    /// As compactações pelo Jev cuja resposta veio sem uso.
    pub jev_compactions: u64,
    /// Os turnos de agente ACP em que o agente não informou uso nem custo.
    pub acp_turns: u64,
}

impl Runtime {
    /// O uso que ficou fora do registro nos últimos `days` dias locais, contando hoje: o período
    /// começa à meia-noite do primeiro deles, no fuso do runtime, ou no `tracking_since`, se ele
    /// vem depois (J44). Com 0 dias, conta só hoje.
    pub async fn usage_gaps(&self, days: u32) -> Result<UsageGaps, RuntimeError> {
        let start = period_start(self.inner.clock.now(), &self.inner.time_zone, days);
        let gaps = self.inner.db.run(move |db| db.usage_gaps(start)).await?;
        Ok(UsageGaps::from(gaps))
    }
}

impl From<UsageGapCounts> for UsageGaps {
    fn from(gaps: UsageGapCounts) -> Self {
        Self {
            jev_compactions: gaps.jev_compactions,
            acp_turns: gaps.acp_turns,
        }
    }
}

/// A meia-noite local do dia `day`, `AAAA-MM-DD`, no fuso `zone`; o começo do tempo para um dia
/// que não se lê.
pub fn day_start(day: &str, zone: &TimeZone) -> Timestamp {
    day.parse::<jiff::civil::Date>()
        .ok()
        .and_then(|day| day.to_zoned(zone.clone()).ok())
        .map_or(Timestamp::from_millis(0), |start| {
            Timestamp::from_millis(start.timestamp().as_millisecond())
        })
}

/// A meia-noite local do primeiro dos últimos `days` dias até `now`, contando o de `now`.
pub fn period_start(now: Timestamp, zone: &TimeZone, days: u32) -> Timestamp {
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

pub use trama_core::bare_model;

/// O vendor do modelo, o provider do modelo no registro: o dono dos providers próprios e, nos que
/// revendem modelos de outros (`OpenCode`, Copilot, `OpenRouter` e os custom), o dono pelo nome do
/// modelo, como o `vendor_identity` da referência. Sem um dono conhecido, o provider de acesso.
pub fn model_vendor(access: &str, model: &str) -> String {
    if let Some(own) = crate::providers::own_vendor(access) {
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
