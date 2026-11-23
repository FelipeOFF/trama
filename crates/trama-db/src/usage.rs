//! O registro de uso (J19, J20, J41, J44): um registro por request ao modelo e a soma dele na
//! tabela diária, na mesma transação.

use rusqlite::{Transaction, params};
use trama_core::{
    CacheTtl, CacheWriteSplit, PricingTier, Purpose, ThreadId, Timestamp, TokenUsage, TurnId,
};

use crate::stored::{non_negative, parse, saturated};
use crate::{Db, DbError};

/// Um request ao modelo, como o registro de uso o guarda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestUsage {
    /// A thread do request, quando ele é de uma.
    pub thread: Option<ThreadId>,
    /// O turno e a rodada do request, quando ele é de um turno.
    pub round: Option<RequestRound>,
    /// A tentativa dentro da rodada, a partir de 0: cada tentativa que o provider mediu é um
    /// registro.
    pub attempt: u32,
    pub purpose: Purpose,
    /// O provider pelo qual o request saiu, como `opencode`.
    pub access_provider: String,
    /// O vendor do modelo, como `anthropic` para um modelo Claude pelo `OpenCode`.
    pub model_provider: String,
    /// O id do modelo no provider, sem o sufixo `[...]`.
    pub model: String,
    /// Os tokens, com a gravação de cache nas duas parcelas.
    pub usage: TokenUsage,
    pub pricing_tier: PricingTier,
    /// O TTL de cache que o request pediu, se pediu algum.
    pub requested_ttl: Option<CacheTtl>,
    /// Quando o request saiu.
    pub requested_at: Timestamp,
    /// A data local do request no fuso da pessoa, `AAAA-MM-DD` (J20).
    pub local_day: String,
}

/// O turno e a rodada de um request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestRound {
    pub turn: TurnId,
    /// A rodada dentro do turno, a partir de 0.
    pub index: u32,
}

/// Uma linha da tabela diária: o uso somado de um dia, provider de acesso, provider do modelo,
/// modelo, propósito, faixa e moeda.
#[derive(Debug, Clone, PartialEq)]
pub struct DailyUsage {
    pub local_day: String,
    pub access_provider: String,
    pub model_provider: String,
    pub model: String,
    pub purpose: Purpose,
    pub pricing_tier: PricingTier,
    /// A moeda do custo informado; vazia nas linhas sem custo informado.
    pub currency: String,
    pub request_count: u64,
    /// Os tokens somados, com a gravação de cache nas duas parcelas.
    pub usage: TokenUsage,
    /// Quantos requests gravaram cache.
    pub cache_write_requests: u64,
    /// O custo que o agente informou, na `currency`.
    pub reported_cost: Option<f64>,
}

/// O estado do registro de uso.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageState {
    /// Desde quando o Trama registra o uso.
    pub tracking_since: Timestamp,
    /// O dia da última poda pela retenção, se já houve uma.
    pub last_prune_day: Option<String>,
}

/// Grava o estado do registro na primeira abertura depois da migration, com o instante dela.
pub fn start_tracking(tx: &Transaction<'_>, now: Timestamp) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO usage_state (singleton, tracking_since) VALUES (1, ?1)
         ON CONFLICT (singleton) DO NOTHING",
        [now.as_millis()],
    )?;
    Ok(())
}

/// Grava o request e o soma no dia. Um request de uma thread que ainda não nasceu, como o do hook
/// `prompt` do primeiro prompt, fica sem a thread.
fn record(tx: &Transaction<'_>, request: &RequestUsage) -> Result<(), DbError> {
    let usage = request.usage.resolved(request.requested_ttl);
    let split = usage.cache_write_split.unwrap_or_default();
    let counts = [
        saturated(usage.input),
        saturated(usage.output),
        saturated(usage.cache_read),
        saturated(split.five_minutes),
        saturated(split.one_hour),
    ];
    tx.execute(
        "INSERT INTO request_usage (thread_id, turn_id, round, attempt, purpose, access_provider,
         model_provider, model, input_tokens, output_tokens, cache_read_tokens,
         cache_write_5m_tokens, cache_write_1h_tokens, pricing_tier, requested_ttl, requested_at,
         local_day)
         VALUES ((SELECT id FROM threads WHERE id = ?1), ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
                 ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            request.thread.map(|thread| thread.as_bytes().to_vec()),
            request.round.map(|round| round.turn.as_bytes().to_vec()),
            request.round.map(|round| round.index),
            request.attempt,
            request.purpose.as_str(),
            request.access_provider,
            request.model_provider,
            request.model,
            counts[0],
            counts[1],
            counts[2],
            counts[3],
            counts[4],
            request.pricing_tier.as_str(),
            request.requested_ttl.map(CacheTtl::as_str),
            request.requested_at.as_millis(),
            request.local_day,
        ],
    )?;
    tx.execute(
        "INSERT INTO usage_daily (local_day, access_provider, model_provider, model, purpose,
         pricing_tier, currency, request_count, input_tokens, output_tokens, cache_read_tokens,
         cache_write_5m_tokens, cache_write_1h_tokens, cache_write_requests)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, '', 1, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT (local_day, access_provider, model_provider, model, purpose, pricing_tier,
                      currency)
         DO UPDATE SET request_count = request_count + 1,
             input_tokens = input_tokens + excluded.input_tokens,
             output_tokens = output_tokens + excluded.output_tokens,
             cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
             cache_write_5m_tokens = cache_write_5m_tokens + excluded.cache_write_5m_tokens,
             cache_write_1h_tokens = cache_write_1h_tokens + excluded.cache_write_1h_tokens,
             cache_write_requests = cache_write_requests + excluded.cache_write_requests",
        params![
            request.local_day,
            request.access_provider,
            request.model_provider,
            request.model,
            request.purpose.as_str(),
            request.pricing_tier.as_str(),
            counts[0],
            counts[1],
            counts[2],
            counts[3],
            counts[4],
            i64::from(usage.cache_write > 0),
        ],
    )?;
    Ok(())
}

/// Os tokens gravados em colunas, com a gravação nas duas parcelas.
fn tokens(
    table: &'static str,
    [input, output, cache_read, five_minutes, one_hour]: [i64; 5],
) -> Result<TokenUsage, DbError> {
    let split = CacheWriteSplit {
        five_minutes: non_negative(table, five_minutes)?,
        one_hour: non_negative(table, one_hour)?,
    };
    Ok(TokenUsage {
        input: non_negative(table, input)?,
        output: non_negative(table, output)?,
        cache_read: non_negative(table, cache_read)?,
        cache_write: split.five_minutes.saturating_add(split.one_hour),
        cache_write_split: Some(split),
    })
}

impl Db {
    /// Grava os requests no registro e soma cada um na linha do dia dele, numa transação só.
    pub fn record_requests(&mut self, requests: &[RequestUsage]) -> Result<(), DbError> {
        self.write(|tx, _| requests.iter().try_for_each(|request| record(tx, request)))
    }

    /// Apaga, no máximo uma vez no dia `today`, a tabela diária e os registros por request dos
    /// dias anteriores a `keep_from`, e guarda `today` como o dia da poda (J21). Devolve se podou.
    pub fn prune_usage(&mut self, today: &str, keep_from: &str) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let last: Option<String> = tx.query_row(
                "SELECT last_prune_day FROM usage_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )?;
            if last.as_deref() == Some(today) {
                return Ok(false);
            }
            tx.execute("DELETE FROM usage_daily WHERE local_day < ?1", [keep_from])?;
            tx.execute(
                "DELETE FROM request_usage WHERE local_day < ?1",
                [keep_from],
            )?;
            tx.execute(
                "UPDATE usage_state SET last_prune_day = ?1 WHERE singleton = 1",
                [today],
            )?;
            Ok(true)
        })
    }

    /// Apaga a tabela diária e os registros por request e recomeça o registro em `now` (J44).
    pub fn clear_usage(&mut self, now: Timestamp) -> Result<(), DbError> {
        self.write(|tx, _| {
            tx.execute("DELETE FROM usage_daily", [])?;
            tx.execute("DELETE FROM request_usage", [])?;
            tx.execute(
                "UPDATE usage_state SET tracking_since = ?1, last_prune_day = NULL
                 WHERE singleton = 1",
                [now.as_millis()],
            )?;
            Ok(())
        })
    }

    /// Os requests da thread no registro, na ordem em que foram gravados.
    pub fn request_usage(&self, thread: ThreadId) -> Result<Vec<RequestUsage>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT thread_id, turn_id, round, attempt, purpose, access_provider, model_provider,
             model, input_tokens, output_tokens, cache_read_tokens, cache_write_5m_tokens,
             cache_write_1h_tokens, pricing_tier, requested_ttl, requested_at, local_day
             FROM request_usage WHERE thread_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([thread.as_bytes()], read_request)?;
        rows.map(|row| row?.into_request()).collect()
    }

    /// As linhas da tabela diária, pela chave.
    pub fn daily_usage(&self) -> Result<Vec<DailyUsage>, DbError> {
        self.daily_usage_from("")
    }

    /// As linhas da tabela diária a partir do dia local `first_day`, inclusive, pela chave.
    pub fn daily_usage_from(&self, first_day: &str) -> Result<Vec<DailyUsage>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT local_day, access_provider, model_provider, model, purpose, pricing_tier,
             currency, request_count, input_tokens, output_tokens, cache_read_tokens,
             cache_write_5m_tokens, cache_write_1h_tokens, cache_write_requests, reported_cost
             FROM usage_daily WHERE local_day >= ?1
             ORDER BY local_day, access_provider, model_provider, model, purpose, pricing_tier,
                      currency",
        )?;
        let rows = statement.query_map([first_day], read_daily)?;
        rows.map(|row| row?.into_daily()).collect()
    }

    /// Desde quando o Trama registra o uso e o dia da última poda.
    pub fn usage_state(&self) -> Result<UsageState, DbError> {
        let (since, pruned): (i64, Option<String>) = self.conn.query_row(
            "SELECT tracking_since, last_prune_day FROM usage_state WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(UsageState {
            tracking_since: Timestamp::from_millis(since),
            last_prune_day: pruned,
        })
    }
}

/// As colunas seguidas a partir de `start`.
fn columns<T: rusqlite::types::FromSql + Default + Copy, const N: usize>(
    row: &rusqlite::Row<'_>,
    start: usize,
) -> rusqlite::Result<[T; N]> {
    let mut values = [T::default(); N];
    for (offset, value) in values.iter_mut().enumerate() {
        *value = row.get(start + offset)?;
    }
    Ok(values)
}

/// Os textos seguidos a partir de `start`.
fn texts<const N: usize>(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<[String; N]> {
    let mut values: [String; N] = std::array::from_fn(|_| String::new());
    for (offset, value) in values.iter_mut().enumerate() {
        *value = row.get(start + offset)?;
    }
    Ok(values)
}

fn read_request(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRequest> {
    let [purpose, access_provider, model_provider, model] = texts(row, 4)?;
    Ok(RawRequest {
        thread: row.get(0)?,
        turn: row.get(1)?,
        round: row.get(2)?,
        attempt: row.get(3)?,
        purpose,
        access_provider,
        model_provider,
        model,
        counts: columns(row, 8)?,
        pricing_tier: row.get(13)?,
        requested_ttl: row.get(14)?,
        requested_at: row.get(15)?,
        local_day: row.get(16)?,
    })
}

fn read_daily(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawDaily> {
    let [
        local_day,
        access_provider,
        model_provider,
        model,
        purpose,
        pricing_tier,
        currency,
    ] = texts(row, 0)?;
    let [request_count] = columns(row, 7)?;
    let [cache_write_requests] = columns(row, 13)?;
    Ok(RawDaily {
        local_day,
        access_provider,
        model_provider,
        model,
        purpose,
        pricing_tier,
        currency,
        request_count,
        counts: columns(row, 8)?,
        cache_write_requests,
        reported_cost: row.get(14)?,
    })
}

struct RawRequest {
    thread: Option<Vec<u8>>,
    turn: Option<Vec<u8>>,
    round: Option<u32>,
    attempt: u32,
    purpose: String,
    access_provider: String,
    model_provider: String,
    model: String,
    counts: [i64; 5],
    pricing_tier: String,
    requested_ttl: Option<String>,
    requested_at: i64,
    local_day: String,
}

impl RawRequest {
    fn into_request(self) -> Result<RequestUsage, DbError> {
        let round = match (self.turn, self.round) {
            (Some(turn), Some(index)) => Some(RequestRound {
                turn: TurnId::from_bytes(&turn)?,
                index,
            }),
            _ => None,
        };
        Ok(RequestUsage {
            thread: self
                .thread
                .map(|thread| ThreadId::from_bytes(&thread))
                .transpose()?,
            round,
            attempt: self.attempt,
            purpose: parse("request_usage.purpose", &self.purpose)?,
            access_provider: self.access_provider,
            model_provider: self.model_provider,
            model: self.model,
            usage: tokens("request_usage", self.counts)?,
            pricing_tier: parse("request_usage.pricing_tier", &self.pricing_tier)?,
            requested_ttl: self
                .requested_ttl
                .map(|ttl| parse("request_usage.requested_ttl", &ttl))
                .transpose()?,
            requested_at: Timestamp::from_millis(self.requested_at),
            local_day: self.local_day,
        })
    }
}

struct RawDaily {
    local_day: String,
    access_provider: String,
    model_provider: String,
    model: String,
    purpose: String,
    pricing_tier: String,
    currency: String,
    request_count: i64,
    counts: [i64; 5],
    cache_write_requests: i64,
    reported_cost: Option<f64>,
}

impl RawDaily {
    fn into_daily(self) -> Result<DailyUsage, DbError> {
        Ok(DailyUsage {
            local_day: self.local_day,
            access_provider: self.access_provider,
            model_provider: self.model_provider,
            model: self.model,
            purpose: parse("usage_daily.purpose", &self.purpose)?,
            pricing_tier: parse("usage_daily.pricing_tier", &self.pricing_tier)?,
            currency: self.currency,
            request_count: non_negative("usage_daily.request_count", self.request_count)?,
            usage: tokens("usage_daily", self.counts)?,
            cache_write_requests: non_negative(
                "usage_daily.cache_write_requests",
                self.cache_write_requests,
            )?,
            reported_cost: self.reported_cost,
        })
    }
}
