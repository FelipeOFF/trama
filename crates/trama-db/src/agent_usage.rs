//! O uso dos turnos de agente ACP (J25, J43): os tokens que o agente informou, gravados como
//! requests, e o custo, que é o acumulado da sessão. Cada turno grava a diferença entre o acumulado
//! e a base da sessão naquela moeda, e a base passa a ser o acumulado.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{ThreadId, Timestamp, TurnId};

use crate::stored::non_negative;
use crate::usage::{RawDaily, read_daily_at, record_in};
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
    tx.execute(
        "INSERT INTO usage_daily (local_day, access_provider, model_provider, model, purpose,
         pricing_tier, currency, request_count, input_tokens, output_tokens, cache_read_tokens,
         cache_write_5m_tokens, cache_write_1h_tokens, cache_write_requests, reported_cost)
         VALUES (?1, ?2, ?3, ?4, 'conversation', 'standard', ?5, 0, 0, 0, 0, 0, 0, 0, ?6)
         ON CONFLICT (local_day, access_provider, model_provider, model, purpose, pricing_tier,
                      currency)
         DO UPDATE SET reported_cost = coalesce(reported_cost, 0) + excluded.reported_cost",
        params![
            usage.local_day,
            usage.access_provider,
            usage.model_provider,
            usage.model,
            cost.currency,
            amount,
        ],
    )?;
    Ok(amount)
}

/// As linhas somadas dos requests e do custo dos agentes, por thread, a partir do dia local
/// `first_day`, de todas as threads ou só de `thread`.
const THREAD_ROWS: &str = "
    SELECT thread_id, local_day, access_provider, model_provider, model, purpose, pricing_tier,
           currency, count(*), sum(input_tokens), sum(output_tokens), sum(cache_read_tokens),
           sum(cache_write_5m_tokens), sum(cache_write_1h_tokens),
           sum(cache_write_5m_tokens + cache_write_1h_tokens > 0), NULL
    FROM request_usage
    WHERE thread_id IS NOT NULL AND local_day >= ?1 AND (?2 IS NULL OR thread_id = ?2)
    GROUP BY thread_id, local_day, access_provider, model_provider, model, purpose, pricing_tier,
             currency
    UNION ALL
    SELECT thread_id, local_day, access_provider, model_provider, model, 'conversation',
           'standard', currency, 0, 0, 0, 0, 0, 0, 0, sum(amount)
    FROM agent_turn_costs
    WHERE local_day >= ?1 AND (?2 IS NULL OR thread_id = ?2)
    GROUP BY thread_id, local_day, access_provider, model_provider, model, currency
    ORDER BY 1, 2, 3, 4, 5, 6, 7, 8";

fn read_thread_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Vec<u8>, RawDaily)> {
    Ok((row.get(0)?, read_daily_at(row, 1)?))
}

impl Db {
    /// Grava o uso de um turno de agente numa transação só: os tokens como requests, somados no
    /// dia; a diferença do custo acumulado da sessão, somada no dia na moeda do agente; e, sem
    /// nada informado, a marca de turno sem uso. Devolve a diferença do custo gravada.
    pub fn record_agent_turn(&mut self, usage: &AgentTurnUsage) -> Result<Option<f64>, DbError> {
        self.write(|tx, _| {
            let currency = usage
                .cost
                .as_ref()
                .map_or("", |cost| cost.currency.as_str());
            for request in &usage.requests {
                record_in(tx, request, currency)?;
            }
            let amount = usage
                .cost
                .as_ref()
                .map(|cost| record_cost(tx, usage, cost))
                .transpose()?;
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
        let count: i64 = self.conn.query_row(
            "SELECT count(*) FROM turns
             WHERE agent_without_usage = 1 AND coalesce(finished_at, started_at) >= ?1",
            [since.as_millis()],
            |row| row.get(0),
        )?;
        non_negative("turns.agent_without_usage", count)
    }

    /// O uso por thread a partir do dia local `first_day`, de todas as threads ou só de
    /// `thread`, somado como as linhas da tabela diária: os requests e o custo que os agentes
    /// informaram. Uma thread apagada não aparece.
    pub fn thread_usage_from(
        &self,
        first_day: &str,
        thread: Option<ThreadId>,
    ) -> Result<Vec<ThreadUsage>, DbError> {
        let mut statement = self.conn.prepare(THREAD_ROWS)?;
        let thread = thread.map(|thread| thread.as_bytes().to_vec());
        let rows = statement.query_map(params![first_day, thread], read_thread_row)?;
        rows.map(|row| {
            let (thread, raw) = row?;
            Ok(ThreadUsage {
                thread: ThreadId::from_bytes(&thread)?,
                usage: raw.into_daily()?,
            })
        })
        .collect()
    }

    /// O primeiro dia local com uso registrado da thread, nos requests ou no custo dos agentes.
    pub fn first_thread_usage_day(&self, thread: ThreadId) -> Result<Option<String>, DbError> {
        Ok(self.conn.query_row(
            "SELECT min(day) FROM (
                 SELECT min(local_day) AS day FROM request_usage WHERE thread_id = ?1
                 UNION ALL
                 SELECT min(local_day) FROM agent_turn_costs WHERE thread_id = ?1)",
            [thread.as_bytes()],
            |row| row.get(0),
        )?)
    }
}
