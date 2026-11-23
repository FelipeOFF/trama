//! O registro de uso no banco (J19, J20, J41, J44): o registro por request, a soma na tabela
//! diária na mesma transação, o estado do registro e as parcelas da gravação nos turnos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common::{START, env, text};

use trama_core::{
    CacheParameters, CachePrint, CacheTtl, CacheWriteSplit, PricingTier, Purpose, StopReason,
    Thread, Timestamp, TokenUsage, Turn, TurnState,
};
use trama_db::{CacheStamp, DailyUsage, DbError, RequestRound, RequestUsage, TurnReply};

const fn tokens(input: u64, output: u64, cache_read: u64, five: u64, hour: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read,
        cache_write: five + hour,
        cache_write_split: Some(CacheWriteSplit {
            five_minutes: five,
            one_hour: hour,
        }),
    }
}

fn request(thread: &Thread, turn: &Turn, attempt: u32, usage: TokenUsage) -> RequestUsage {
    RequestUsage {
        thread: Some(thread.id),
        round: Some(RequestRound {
            turn: turn.id,
            index: 0,
        }),
        attempt,
        purpose: Purpose::Conversation,
        access_provider: "opencode".to_owned(),
        model_provider: "anthropic".to_owned(),
        model: "claude-sonnet-5".to_owned(),
        usage,
        pricing_tier: PricingTier::Standard,
        requested_ttl: None,
        requested_at: START,
        local_day: "2025-11-16".to_owned(),
    }
}

fn day(local_day: &str, purpose: Purpose, requests: u64, usage: TokenUsage) -> DailyUsage {
    DailyUsage {
        local_day: local_day.to_owned(),
        access_provider: "opencode".to_owned(),
        model_provider: "anthropic".to_owned(),
        model: "claude-sonnet-5".to_owned(),
        purpose,
        pricing_tier: PricingTier::Standard,
        currency: String::new(),
        request_count: requests,
        usage,
        cache_write_requests: 0,
        reported_cost: None,
    }
}

#[test]
fn each_request_is_a_record_and_the_same_key_adds_up_in_one_daily_row() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let first = request(&thread, &turn, 0, tokens(10, 2, 30, 5, 0));
    let second = request(&thread, &turn, 1, tokens(20, 3, 0, 0, 0));
    let next_day = RequestUsage {
        local_day: "2025-11-17".to_owned(),
        ..request(&thread, &turn, 2, tokens(1, 1, 0, 0, 7))
    };
    let title = RequestUsage {
        purpose: Purpose::Title,
        round: None,
        ..request(&thread, &turn, 0, tokens(4, 4, 0, 0, 0))
    };

    env.db
        .record_requests(&[first.clone(), second.clone()])
        .unwrap();
    env.db
        .record_requests(&[next_day.clone(), title.clone()])
        .unwrap();

    assert_eq!(
        env.db.request_usage(thread.id).unwrap(),
        [first, second, next_day, title]
    );
    assert_eq!(
        env.db.daily_usage().unwrap(),
        [
            DailyUsage {
                cache_write_requests: 1,
                ..day(
                    "2025-11-16",
                    Purpose::Conversation,
                    2,
                    tokens(30, 5, 30, 5, 0)
                )
            },
            day("2025-11-16", Purpose::Title, 1, tokens(4, 4, 0, 0, 0)),
            DailyUsage {
                cache_write_requests: 1,
                ..day(
                    "2025-11-17",
                    Purpose::Conversation,
                    1,
                    tokens(1, 1, 0, 0, 7)
                )
            },
        ]
    );
}

#[test]
fn a_write_without_the_detail_is_recorded_in_the_requested_ttl() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let undetailed = TokenUsage {
        cache_write: 40,
        cache_write_split: None,
        ..tokens(10, 2, 0, 0, 0)
    };
    let hour = RequestUsage {
        requested_ttl: Some(CacheTtl::OneHour),
        ..request(&thread, &turn, 0, undetailed)
    };

    env.db
        .record_requests(&[request(&thread, &turn, 0, undetailed), hour])
        .unwrap();

    let records = env.db.request_usage(thread.id).unwrap();
    let usages: Vec<_> = records.iter().map(|record| record.usage).collect();
    assert_eq!(usages, [tokens(10, 2, 0, 40, 0), tokens(10, 2, 0, 0, 40)]);
    assert_eq!(records[1].requested_ttl, Some(CacheTtl::OneHour));
}

#[test]
fn a_refused_request_leaves_neither_the_records_nor_the_day() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let broken = RequestUsage {
        local_day: "16/11/2025".to_owned(),
        ..request(&thread, &turn, 1, tokens(1, 1, 0, 0, 0))
    };

    let recorded = env
        .db
        .record_requests(&[request(&thread, &turn, 0, tokens(10, 2, 0, 0, 0)), broken]);

    assert!(matches!(recorded, Err(DbError::Sqlite(_))), "{recorded:?}");
    assert_eq!(env.db.request_usage(thread.id).unwrap(), []);
    assert_eq!(env.db.daily_usage().unwrap(), []);
}

#[test]
fn deleting_a_thread_deletes_its_records_and_keeps_the_day() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let used = tokens(10, 2, 0, 0, 0);
    env.db
        .record_requests(&[request(&thread, &turn, 0, used)])
        .unwrap();
    env.db
        .close_turn(turn.id, None, completed(), None, env.version(&thread))
        .unwrap();

    env.db.delete_thread(thread.id).unwrap();

    assert_eq!(env.db.request_usage(thread.id).unwrap(), []);
    assert_eq!(
        env.db.daily_usage().unwrap(),
        [day("2025-11-16", Purpose::Conversation, 1, used)]
    );
}

#[test]
fn the_tracking_starts_when_the_database_is_created() {
    let env = env();

    let state = env.db.usage_state().unwrap();

    assert_eq!(state.tracking_since, START);
    assert_eq!(state.last_prune_day, None);
    assert_eq!(env.db.daily_usage().unwrap(), []);
}

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

#[test]
fn a_turn_keeps_the_two_parcels_of_its_usage() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let used = tokens(10, 2, 3, 4, 5);

    let closed = env
        .db
        .close_turn(
            turn.id,
            Some(TurnReply::Append(text("Oi"))),
            completed(),
            Some(used),
            env.version(&thread),
        )
        .unwrap();

    assert_eq!(closed.usage, Some(used));
    assert_eq!(env.db.turn(turn.id).unwrap().usage, Some(used));
}

#[test]
fn upgrading_from_version_twenty_starts_the_tracking_empty_and_keeps_the_old_usage_without_parcels()
{
    let mut env = env();
    let (thread, turn) = env.streaming();
    let old = TokenUsage {
        input: 12,
        output: 7,
        cache_read: 3,
        cache_write: 9,
        cache_write_split: None,
    };
    env.db
        .close_turn(turn.id, None, completed(), Some(old), env.version(&thread))
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE usage_daily;
         DROP TABLE request_usage;
         DROP TABLE usage_state;
         ALTER TABLE turns DROP COLUMN cache_write_1h_tokens;
         ALTER TABLE turns DROP COLUMN cache_write_5m_tokens;
         DROP TABLE tool_environments;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         DROP TABLE turn_environments;
         DROP TABLE environment_state;
         ALTER TABLE thread_compactions DROP COLUMN without_usage;
         DELETE FROM schema_migrations WHERE version > 20;
         PRAGMA user_version = 20;",
    )
    .unwrap();
    env.clock.advance(60_000);

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(env.db.turn(turn.id).unwrap().usage, Some(old));
    assert_eq!(env.db.daily_usage().unwrap(), []);
    assert_eq!(env.db.request_usage(thread.id).unwrap(), []);
    assert_eq!(
        env.db.usage_state().unwrap().tracking_since,
        Timestamp::from_millis(START.as_millis() + 60_000)
    );
}

#[test]
fn reopening_keeps_the_tracking_start() {
    let mut env = env();
    env.clock.advance(60_000);

    env.reopen();

    assert_eq!(env.db.usage_state().unwrap().tracking_since, START);
}

#[test]
fn a_request_of_a_thread_not_yet_born_is_recorded_without_the_thread() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    let unborn = trama_core::ThreadId::new();
    // O hook `prompt` do primeiro prompt pede ao modelo antes de a thread nascer.
    let hook = RequestUsage {
        thread: Some(unborn),
        round: None,
        purpose: Purpose::HookPrompt,
        ..request(&thread, &turn, 0, tokens(4, 2, 0, 0, 0))
    };

    env.db.record_requests(&[hook]).unwrap();

    assert_eq!(env.db.request_usage(unborn).unwrap(), []);
    assert_eq!(
        env.db.daily_usage().unwrap(),
        [day(
            "2025-11-16",
            Purpose::HookPrompt,
            1,
            tokens(4, 2, 0, 0, 0)
        )]
    );
}

#[test]
fn upgrading_from_version_twenty_three_keeps_the_records_without_a_cache_print() {
    let mut env = env();
    let (thread, turn) = env.streaming();
    env.db
        .record_requests(&[request(&thread, &turn, 0, tokens(10, 2, 0, 5, 0))])
        .unwrap();
    let conn = rusqlite::Connection::open(env.db_path()).unwrap();
    conn.execute_batch(
        "DROP TABLE tool_environments;
         DROP TABLE agent_cost_baselines;
         DROP TABLE agent_turn_costs;
         ALTER TABLE turns DROP COLUMN agent_without_usage;
         ALTER TABLE request_usage DROP COLUMN currency;
         DROP TABLE turn_environments;
         ALTER TABLE request_usage DROP COLUMN explicit_cache_marker;
         ALTER TABLE request_usage DROP COLUMN cache_print;
         DELETE FROM schema_migrations WHERE version > 23;
         PRAGMA user_version = 23;",
    )
    .unwrap();

    env.reopen();

    assert_eq!(
        env.db.info().unwrap().schema_version,
        trama_db::SCHEMA_VERSION
    );
    assert_eq!(env.db.request_usage(thread.id).unwrap().len(), 1);
    assert_eq!(env.db.cache_stamps(thread.id).unwrap(), [None]);
    assert_eq!(
        env.db
            .cache_history(thread.id, "opencode", "claude-sonnet-5")
            .unwrap(),
        None
    );
    let stamp = CacheStamp {
        print: CachePrint {
            tools: Vec::new(),
            system: Vec::new(),
            parameters: CacheParameters {
                model: "claude-sonnet-5".to_owned(),
                effort: None,
                thinking: "\"unrequested\"".to_owned(),
                ttl: None,
            },
            messages: vec!["aa".to_owned()],
            compactions: 0,
        },
        explicit_marker: false,
    };
    let retried = [
        request(&thread, &turn, 0, tokens(1, 0, 0, 0, 0)),
        request(&thread, &turn, 1, tokens(2, 0, 0, 0, 0)),
    ];
    env.db.record_stamped_requests(&retried, &stamp).unwrap();
    assert_eq!(
        env.db.cache_stamps(thread.id).unwrap(),
        [None, None, Some(stamp.clone())]
    );
    let history = env
        .db
        .cache_history(thread.id, "opencode", "claude-sonnet-5")
        .unwrap()
        .unwrap();
    let previous = history.same_model.unwrap();
    assert_eq!(previous.print, stamp.print);
    assert_eq!(previous.usage.input, 2, "a tentativa que valeu é a última");
    // Uma impressão sem o marcador é recusada pelo schema.
    let refused = conn.execute(
        "UPDATE request_usage SET explicit_cache_marker = NULL WHERE cache_print IS NOT NULL",
        [],
    );
    assert!(refused.is_err());
}
