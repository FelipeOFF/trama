//! O uso dos turnos de agente ACP (J25, J43): os tokens que o agente informou, gravados como
//! requests, e o custo, que é o acumulado da sessão. Cada turno grava a diferença entre o acumulado
//! e a base da sessão naquela moeda, e a base passa a ser o acumulado. Os tokens de um turno sem
//! custo são uma estimativa provisória: o próximo acumulado da sessão já os cobre, e eles passam
//! para a moeda dele.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{PricingTier, Purpose, ThreadId, Timestamp, TurnId};

use crate::compactions::compactions_without_usage_in;
use crate::stored::{non_negative, parse};
use crate::usage::{
    DayAddition, RawDaily, UsageState, add_to_day, daily_from, read_daily, record_in, state_of,
};
use crate::{DailyUsage, Db, DbError, RequestUsage};

/// O custo acumulado da sessão do agente no fim de um turno, numa moeda.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentCost {
    /// A sessão ACP do turno.
    pub session_id: String,
    /// O código da moeda, como `USD`.
    pub currency: String,
    /// O acumulado da sessão nessa moeda.
    pub cumulative: f64,
}

/// O que um turno de agente ACP informou de uso, para gravar no fim dele.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentTurnUsage {
    pub thread: ThreadId,
    pub turn: TurnId,
    /// O agente, o provider de acesso.
    pub access_provider: String,
    /// O provider do modelo do turno.
    pub model_provider: String,
    /// O modelo do turno, sem o sufixo `[...]`, que leva o custo.
    pub model: String,
    /// A sessão ACP do turno.
    pub session_id: String,
    /// Os tokens informados, um request por modelo.
    pub requests: Vec<RequestUsage>,
    /// O custo acumulado da sessão, quando o agente informou um no turno.
    pub cost: Option<AgentCost>,
    /// Quando o turno terminou.
    pub requested_at: Timestamp,
    /// A data local do fim do turno, `AAAA-MM-DD`.
    pub local_day: String,
}

/// O custo que um turno de agente gravou: a diferença do acumulado da sessão.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentTurnCost {
    pub turn: TurnId,
    pub currency: String,
    pub amount: f64,
    pub model: String,
    pub local_day: String,
}

/// O uso de uma thread somado como uma linha da tabela diária: os requests dela e o custo que os
/// agentes informaram nos turnos dela.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadUsage {
    pub thread: ThreadId,
    pub usage: DailyUsage,
}

/// A diferença do acumulado `cumulative` sobre a base: um acumulado menor que a base é uma conta
/// zerada pelo agente, e conta inteiro.
fn difference(cumulative: f64, base: Option<f64>) -> f64 {
    match base {
        Some(base) if cumulative >= base => cumulative - base,
        _ => cumulative,
    }
}

/// Grava a diferença do custo do turno, move a base da sessão e soma a diferença na linha do dia
/// do modelo do turno, na moeda do agente. Devolve a diferença.
fn record_cost(
    tx: &Transaction<'_>,
    usage: &AgentTurnUsage,
    cost: &AgentCost,
) -> Result<f64, DbError> {
    let thread = usage.thread.as_bytes().to_vec();
    let base: Option<f64> = tx
        .query_row(
            "SELECT amount FROM agent_cost_baselines
             WHERE thread_id = ?1 AND session_id = ?2 AND currency = ?3",
            params![thread, cost.session_id, cost.currency],
            |row| row.get(0),
        )
        .optional()?;
    let amount = difference(cost.cumulative, base);
    tx.execute(
        "INSERT INTO agent_cost_baselines (thread_id, session_id, currency, amount)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, session_id, currency) DO UPDATE SET amount = excluded.amount",
        params![thread, cost.session_id, cost.currency, cost.cumulative],
    )?;
    tx.execute(
        "INSERT INTO agent_turn_costs (turn_id, thread_id, access_provider, model_provider, model,
         currency, amount, requested_at, local_day)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (turn_id, currency) DO UPDATE SET amount = amount + excluded.amount",
        params![
            usage.turn.as_bytes().to_vec(),
            thread,
            usage.access_provider,
            usage.model_provider,
            usage.model,
            cost.currency,
            amount,
            usage.requested_at.as_millis(),
            usage.local_day,
        ],
    )?;
    add_to_day(
        tx,
        &DayAddition {
            local_day: &usage.local_day,
            access_provider: &usage.access_provider,
            metered_api: false,
            model_provider: &usage.model_provider,
            model: &usage.model,
            purpose: Purpose::Conversation,
            pricing_tier: PricingTier::Standard,
            currency: &cost.currency,
            acp_agent: true,
            requests: 0,
            counts: [0; 5],
            cache_write_requests: 0,
            reported_cost: Some(amount),
        },
    )?;
    Ok(amount)
}

/// Guarda os requests de um turno sem custo como a estimativa provisória da sessão dele.
fn hold_provisional(
    tx: &Transaction<'_>,
    usage: &AgentTurnUsage,
    requests: &[i64],
) -> Result<(), DbError> {
    let mut statement = tx.prepare(
        "INSERT INTO agent_provisional_usage (request_id, thread_id, session_id)
         VALUES (?1, ?2, ?3)",
    )?;
    for request in requests {
        statement.execute(params![
            request,
            usage.thread.as_bytes().to_vec(),
            usage.session_id
        ])?;
    }
    Ok(())
}

/// Uma linha da tabela diária que a estimativa provisória de uma sessão soma.
struct Provisional {
    local_day: String,
    access_provider: String,
    model_provider: String,
    model: String,
    purpose: String,
    pricing_tier: String,
    requests: i64,
    counts: [i64; 5],
    cache_write_requests: i64,
}

/// Passa a estimativa provisória da sessão para a moeda do custo que a cobre (J43): os registros
/// dela saem da moeda vazia, na tabela de requests e na diária, e deixam de ser precificados.
fn settle_provisional(
    tx: &Transaction<'_>,
    usage: &AgentTurnUsage,
    currency: &str,
) -> Result<(), DbError> {
    let thread = usage.thread.as_bytes().to_vec();
    let held = "SELECT request_id FROM agent_provisional_usage
                WHERE thread_id = ?1 AND session_id = ?2";
    let groups: Vec<Provisional> = {
        let mut statement = tx.prepare(&format!(
            "SELECT local_day, access_provider, model_provider, model, purpose, pricing_tier,
                    count(*), sum(input_tokens), sum(output_tokens), sum(cache_read_tokens),
                    sum(cache_write_5m_tokens), sum(cache_write_1h_tokens),
                    sum(cache_write_5m_tokens + cache_write_1h_tokens > 0)
             FROM request_usage WHERE currency = '' AND id IN ({held})
             GROUP BY local_day, access_provider, model_provider, model, purpose, pricing_tier"
        ))?;
        let rows = statement.query_map(params![thread, usage.session_id], |row| {
            Ok(Provisional {
                local_day: row.get(0)?,
                access_provider: row.get(1)?,
                model_provider: row.get(2)?,
                model: row.get(3)?,
                purpose: row.get(4)?,
                pricing_tier: row.get(5)?,
                requests: row.get(6)?,
                counts: [
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ],
                cache_write_requests: row.get(12)?,
            })
        })?;
        rows.collect::<Result<_, _>>()?
    };
    for group in &groups {
        tx.execute(
            "UPDATE usage_daily SET request_count = request_count - ?7,
                 input_tokens = input_tokens - ?8, output_tokens = output_tokens - ?9,
                 cache_read_tokens = cache_read_tokens - ?10,
                 cache_write_5m_tokens = cache_write_5m_tokens - ?11,
                 cache_write_1h_tokens = cache_write_1h_tokens - ?12,
                 cache_write_requests = cache_write_requests - ?13
             WHERE local_day = ?1 AND access_provider = ?2 AND model_provider = ?3 AND model = ?4
               AND purpose = ?5 AND pricing_tier = ?6 AND currency = '' AND metered_api = 0",
            params![
                group.local_day,
                group.access_provider,
                group.model_provider,
                group.model,
                group.purpose,
                group.pricing_tier,
                group.requests,
                group.counts[0],
                group.counts[1],
                group.counts[2],
                group.counts[3],
                group.counts[4],
                group.cache_write_requests,
            ],
        )?;
        add_to_day(
            tx,
            &DayAddition {
                local_day: &group.local_day,
                access_provider: &group.access_provider,
                metered_api: false,
                model_provider: &group.model_provider,
                model: &group.model,
                purpose: parse("request_usage.purpose", &group.purpose)?,
                pricing_tier: parse("request_usage.pricing_tier", &group.pricing_tier)?,
                currency,
                acp_agent: true,
                requests: group.requests,
                counts: group.counts,
                cache_write_requests: group.cache_write_requests,
                reported_cost: None,
            },
        )?;
    }
    tx.execute(
        "DELETE FROM usage_daily
         WHERE currency = '' AND request_count = 0 AND reported_cost IS NULL",
        [],
    )?;
    tx.execute(
        &format!("UPDATE request_usage SET currency = ?3 WHERE currency = '' AND id IN ({held})"),
        params![thread, usage.session_id, currency],
    )?;
    tx.execute(
        "DELETE FROM agent_provisional_usage WHERE thread_id = ?1 AND session_id = ?2",
        params![thread, usage.session_id],
    )?;
    Ok(())
}

/// As linhas somadas dos requests e do custo dos agentes, por thread, a partir do dia local `?1`,
/// com os nomes de [`crate::usage::DAILY_COLUMNS`]; `{threads}` filtra as threads.
const THREAD_ROWS: &str = "
    SELECT thread_id, local_day, access_provider, model_provider, model, purpose, pricing_tier,
           currency, max(acp_agent) AS acp_agent, count(*) AS request_count,
           sum(input_tokens) AS input_tokens, sum(output_tokens) AS output_tokens,
           sum(cache_read_tokens) AS cache_read_tokens,
           sum(cache_write_5m_tokens) AS cache_write_5m_tokens,
           sum(cache_write_1h_tokens) AS cache_write_1h_tokens,
           sum(cache_write_5m_tokens + cache_write_1h_tokens > 0) AS cache_write_requests,
           NULL AS reported_cost, metered_api
    FROM request_usage
    WHERE local_day >= ?1 AND {threads}
    GROUP BY thread_id, local_day, access_provider, model_provider, model, purpose, pricing_tier,
             currency, metered_api
    UNION ALL
    SELECT thread_id, local_day, access_provider, model_provider, model, ?2, ?3, currency, 1, 0,
           0, 0, 0, 0, 0, 0, sum(amount), 0
    FROM agent_turn_costs
    WHERE local_day >= ?1 AND {threads}
    GROUP BY thread_id, local_day, access_provider, model_provider, model, currency
    ORDER BY 1, 2, 3, 4, 5, 6, 7, 8";

fn read_thread_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Vec<u8>, RawDaily)> {
    Ok((row.get("thread_id")?, read_daily(row)?))
}

/// O uso por thread a partir do dia local `first_day`: o de todas as threads que existem, ou só
/// o de `thread`.
fn thread_rows(
    conn: &Connection,
    first_day: &str,
    thread: Option<ThreadId>,
) -> Result<Vec<ThreadUsage>, DbError> {
    let threads = if thread.is_some() {
        "thread_id = ?4"
    } else {
        // Um registro de uma thread que não chegou a nascer fica só no dia.
        "thread_id IN (SELECT id FROM threads)"
    };
    let mut statement = conn.prepare(&THREAD_ROWS.replace("{threads}", threads))?;
    let conversation = Purpose::Conversation.as_str();
    let standard = PricingTier::Standard.as_str();
    let rows = match thread {
        Some(thread) => statement.query_map(
            params![
                first_day,
                conversation,
                standard,
                thread.as_bytes().to_vec()
            ],
            read_thread_row,
        )?,
        None => statement.query_map(params![first_day, conversation, standard], read_thread_row)?,
    };
    rows.map(|row| {
        let (thread, raw) = row?;
        Ok(ThreadUsage {
            thread: ThreadId::from_bytes(&thread)?,
            usage: raw.into_daily()?,
        })
    })
    .collect()
}

/// Quantos turnos de agente terminados a partir de `since` ficaram sem uso nem custo, em todas as
/// threads ou só em `thread`.
fn agent_turns_without_usage_in(
    conn: &Connection,
    since: Timestamp,
    thread: Option<ThreadId>,
) -> Result<u64, DbError> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM turns
         WHERE agent_without_usage = 1 AND coalesce(finished_at, started_at) >= ?1
           AND (?2 IS NULL OR thread_id = ?2)",
        params![
            since.as_millis(),
            thread.map(|thread| thread.as_bytes().to_vec())
        ],
        |row| row.get(0),
    )?;
    non_negative("turns.agent_without_usage", count)
}

/// O primeiro dia local com uso registrado da thread, nos requests ou no custo dos agentes.
fn first_thread_day(conn: &Connection, thread: ThreadId) -> Result<Option<String>, DbError> {
    Ok(conn.query_row(
        "SELECT min(day) FROM (
             SELECT min(local_day) AS day FROM request_usage WHERE thread_id = ?1
             UNION ALL
             SELECT min(local_day) FROM agent_turn_costs WHERE thread_id = ?1)",
        [thread.as_bytes()],
        |row| row.get(0),
    )?)
}

/// O uso que ficou fora do registro num período (J24, J25).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageGapCounts {
    /// As compactações pelo Jev cuja resposta veio sem uso.
    pub jev_compactions: u64,
    /// Os turnos de agente ACP em que o agente não informou uso nem custo.
    pub acp_turns: u64,
}

/// As lacunas a partir de `start` ou do `tracking_since`, o que vier depois: o `trama usage clear`
/// recomeça o registro, e o que ficou antes dele não conta.
fn gaps_in(
    conn: &Connection,
    state: &UsageState,
    start: Timestamp,
    thread: Option<ThreadId>,
) -> Result<UsageGapCounts, DbError> {
    let since = start.max(state.tracking_since);
    Ok(UsageGapCounts {
        jev_compactions: compactions_without_usage_in(conn, since, thread)?,
        acp_turns: agent_turns_without_usage_in(conn, since, thread)?,
    })
}

/// O que o relatório do uso lê do banco, num instante só (J23, J43, J44).
#[derive(Debug, Clone, PartialEq)]
pub struct UsageSnapshot {
    pub state: UsageState,
    /// As linhas da tabela diária do período; vazias no relatório de uma thread.
    pub daily: Vec<DailyUsage>,
    /// As linhas por thread do período: as de todas as threads na visão por thread, as da thread
    /// no relatório de uma thread, e nenhuma nos outros.
    pub threads: Vec<ThreadUsage>,
    /// O primeiro dia com uso registrado da thread, no relatório de uma thread.
    pub first_thread_day: Option<String>,
    /// O uso que ficou fora do registro no período, só da thread no relatório de uma thread.
    pub gaps: UsageGapCounts,
}

impl Db {
    /// Grava o uso de um turno de agente numa transação só: os tokens como requests, somados no
    /// dia; a diferença do custo acumulado da sessão, somada no dia na moeda do agente; e, sem
    /// nada informado, a marca de turno sem uso. Sem custo, os tokens ficam como a estimativa
    /// provisória da sessão; com custo, a estimativa provisória dos turnos anteriores da sessão
    /// passa para a moeda dele, que já os cobre (J43). Devolve a diferença do custo gravada.
    pub fn record_agent_turn(&mut self, usage: &AgentTurnUsage) -> Result<Option<f64>, DbError> {
        self.write(|tx, _| {
            let currency = usage
                .cost
                .as_ref()
                .map_or("", |cost| cost.currency.as_str());
            let requests = usage
                .requests
                .iter()
                .map(|request| record_in(tx, request, currency, true))
                .collect::<Result<Vec<_>, _>>()?;
            let amount = if let Some(cost) = &usage.cost {
                settle_provisional(tx, usage, &cost.currency)?;
                Some(record_cost(tx, usage, cost)?)
            } else {
                hold_provisional(tx, usage, &requests)?;
                None
            };
            if usage.requests.is_empty() && usage.cost.is_none() {
                tx.execute(
                    "UPDATE turns SET agent_without_usage = 1 WHERE id = ?1",
                    [usage.turn.as_bytes()],
                )?;
            }
            Ok(amount)
        })
    }

    /// O custo que os turnos de agente da thread gravaram, na ordem dos turnos.
    pub fn agent_turn_costs(&self, thread: ThreadId) -> Result<Vec<AgentTurnCost>, DbError> {
        let mut statement = self.conn.prepare(
            "SELECT turn_id, currency, amount, model, local_day FROM agent_turn_costs
             WHERE thread_id = ?1 ORDER BY requested_at, rowid",
        )?;
        let rows = statement.query_map([thread.as_bytes()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?;
        rows.map(|row| {
            let (turn, currency, amount, model, local_day) = row?;
            Ok(AgentTurnCost {
                turn: TurnId::from_bytes(&turn)?,
                currency,
                amount,
                model,
                local_day,
            })
        })
        .collect()
    }

    /// Quantos turnos de agente terminados a partir de `since` ficaram sem uso nem custo.
    pub fn agent_turns_without_usage(&self, since: Timestamp) -> Result<u64, DbError> {
        agent_turns_without_usage_in(&self.conn, since, None)
    }

    /// As lacunas do registro a partir de `start`, ou do `tracking_since` se ele vem depois.
    pub fn usage_gaps(&self, start: Timestamp) -> Result<UsageGapCounts, DbError> {
        self.read(|tx| gaps_in(tx, &state_of(tx)?, start, None))
    }

    /// O uso do período que começa no dia local `first_day` e na hora `start`, num instante só: a
    /// tabela diária, as linhas por thread quando `by_thread` e as lacunas.
    pub fn usage_snapshot(
        &self,
        first_day: &str,
        start: Timestamp,
        by_thread: bool,
    ) -> Result<UsageSnapshot, DbError> {
        self.read(|tx| {
            let state = state_of(tx)?;
            Ok(UsageSnapshot {
                daily: daily_from(tx, first_day)?,
                threads: if by_thread {
                    thread_rows(tx, first_day, None)?
                } else {
                    Vec::new()
                },
                first_thread_day: None,
                gaps: gaps_in(tx, &state, start, None)?,
                state,
            })
        })
    }

    /// O uso da `thread` num instante só, a partir do dia local `first_day` ou, sem ele, do
    /// primeiro dia com uso dela, com as lacunas dela a partir da hora que `start` dá para o
    /// primeiro dia. Uma thread que não existe falha.
    pub fn thread_usage_snapshot(
        &self,
        thread: ThreadId,
        first_day: Option<&str>,
        start: impl FnOnce(&str) -> Timestamp,
    ) -> Result<UsageSnapshot, DbError> {
        self.read(|tx| {
            crate::threads::load_thread(tx, thread)?;
            let state = state_of(tx)?;
            let first_recorded = first_thread_day(tx, thread)?;
            let from = first_day
                .map(str::to_owned)
                .or_else(|| first_recorded.clone())
                .unwrap_or_default();
            Ok(UsageSnapshot {
                daily: Vec::new(),
                threads: thread_rows(tx, &from, Some(thread))?,
                first_thread_day: first_recorded,
                gaps: gaps_in(tx, &state, start(&from), Some(thread))?,
                state,
            })
        })
    }
}
