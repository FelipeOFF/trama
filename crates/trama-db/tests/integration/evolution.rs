//! Evolução do conteúdo das mensagens na leitura: o formato antigo volta na versão atual e é
//! regravado nela sem subir a `mutation_version` (D29); o que não chega à versão atual falha com
//! erro tipado e fica como estava.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::{Env, START, env, model, text};
use rusqlite::{Connection, params};
use trama_core::{
    ContentBlock, EvolutionError, MessageId, QueuedId, Reasoning, Role, Thread, Turn,
};
use trama_db::DbError;

impl Env {
    /// Grava uma mensagem `assistant` no fim do turno direto no banco, com o conteúdo como veio.
    fn plant(&self, turn: &Turn, seq: u32, version: u32, json: &str) -> MessageId {
        let id = MessageId::new();
        Connection::open(self.db_path())
            .unwrap()
            .execute(
                "INSERT INTO messages (id, thread_id, turn_id, seq, role, content_json,
                 content_version, created_at) VALUES (?1, ?2, ?3, ?4, 'assistant', ?5, ?6, ?7)",
                params![
                    id.as_bytes(),
                    turn.thread_id.as_bytes(),
                    turn.id.as_bytes(),
                    seq,
                    json,
                    version,
                    START.as_millis()
                ],
            )
            .unwrap();
        id
    }

    /// Põe uma mensagem na fila da thread direto no banco, com o conteúdo como veio.
    fn plant_queued(&self, thread: &Thread, version: u32, json: &str) -> QueuedId {
        let id = QueuedId::new();
        Connection::open(self.db_path())
            .unwrap()
            .execute(
                "INSERT INTO queued_messages (id, thread_id, seq, content_json, content_version,
                 created_at) VALUES (?1, ?2, 0, ?3, ?4, ?5)",
                params![
                    id.as_bytes(),
                    thread.id.as_bytes(),
                    json,
                    version,
                    START.as_millis()
                ],
            )
            .unwrap();
        id
    }

    /// A versão e o JSON gravados da mensagem.
    fn stored(&self, id: MessageId) -> (u32, String) {
        self.row("messages", id.as_bytes())
    }

    /// A versão e o JSON gravados da mensagem na fila.
    fn stored_queued(&self, id: QueuedId) -> (u32, String) {
        self.row("queued_messages", id.as_bytes())
    }

    fn row(&self, table: &str, id: &[u8; 16]) -> (u32, String) {
        Connection::open(self.db_path())
            .unwrap()
            .query_row(
                &format!("SELECT content_version, content_json FROM {table} WHERE id = ?1"),
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }
}

#[test]
fn a_message_stored_in_the_old_format_reads_at_the_current_version_and_is_rewritten_in_it() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let old = env.plant(
        &turn,
        1,
        1,
        r#"[{"type":"thinking","thinking":"vou ler"},{"type":"text","text":"li o main"}]"#,
    );
    let version = env.version(&thread);

    let transcript = env.db.load_transcript(thread.id).unwrap();

    let message = &transcript.turns[0].messages[1];
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(
        message.content,
        [
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "vou ler".to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
    assert_eq!(
        env.stored(old),
        (
            10,
            r#"{"blocks":[{"type":"thinking","format":"plain","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#
                .to_owned()
        )
    );
    assert_eq!(
        env.version(&thread),
        version,
        "D29: regravar o payload evoluído na leitura não sobe a mutation_version"
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), transcript);
}

#[test]
fn a_message_stored_before_reasoning_had_a_format_keeps_its_signature_and_is_rewritten() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let signature = "EqQBCgIYAhIM1gbcDa9GJwZA2b+/RxUjzkypQ2mUEVM36O2Txu==";
    let old = env.plant(
        &turn,
        1,
        2,
        &format!(
            r#"{{"blocks":[{{"type":"thinking","thinking":"","signature":"{signature}"}},{{"type":"text","text":"li o main"}}]}}"#
        ),
    );
    let version = env.version(&thread);

    let transcript = env.db.load_transcript(thread.id).unwrap();

    assert_eq!(
        transcript.turns[0].messages[1].content,
        [
            ContentBlock::Thinking(Reasoning::Anthropic {
                thinking: String::new(),
                signature: signature.to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
    assert_eq!(
        env.stored(old),
        (
            10,
            format!(
                r#"{{"blocks":[{{"type":"thinking","format":"anthropic","thinking":"","signature":"{signature}"}},{{"type":"text","text":"li o main"}}]}}"#
            )
        )
    );
    assert_eq!(
        env.version(&thread),
        version,
        "D29: regravar o payload evoluído na leitura não sobe a mutation_version"
    );
}

#[test]
fn a_message_stored_before_external_content_reads_the_same_and_is_rewritten_at_the_current_version()
{
    let mut env = env();
    let (thread, turn) = env.prompted();
    let v3 = r#"{"blocks":[{"type":"thinking","format":"plain","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#;
    let old = env.plant(&turn, 1, 3, v3);
    let version = env.version(&thread);

    let transcript = env.db.load_transcript(thread.id).unwrap();

    assert_eq!(
        transcript.turns[0].messages[1].content,
        [
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "vou ler".to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
    assert_eq!(env.stored(old), (10, v3.to_owned()));
    assert_eq!(
        env.version(&thread),
        version,
        "D29: regravar o payload evoluído na leitura não sobe a mutation_version"
    );
}

#[test]
fn messages_and_queued_messages_are_written_at_the_current_version() {
    let mut env = env();
    let thread = env
        .db
        .create_thread(env.opened.checkout.id, Some("Thread"))
        .unwrap();
    let (_, message) = env
        .db
        .submit_prompt(
            thread.id,
            text("leia o main"),
            model(),
            thread.mutation_version,
        )
        .unwrap()
        .turn()
        .unwrap();
    let version = env.version(&thread);
    let queued = env
        .db
        .submit_prompt(thread.id, text("e os testes?"), model(), version)
        .unwrap()
        .queued()
        .unwrap();

    assert_eq!(
        env.stored(message.id),
        (
            10,
            r#"{"blocks":[{"type":"text","text":"leia o main"}]}"#.to_owned()
        )
    );
    assert_eq!(
        env.stored_queued(queued.id),
        (
            10,
            r#"{"blocks":[{"type":"text","text":"e os testes?"}]}"#.to_owned()
        )
    );
}

#[test]
fn content_that_cannot_reach_the_current_version_fails_typed_and_nothing_is_rewritten() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let old_json = r#"[{"type":"text","text":"antiga"}]"#;
    let newer_json = r#"{"blocks":[],"anexos":[]}"#;
    let old = env.plant(&turn, 1, 1, old_json);
    let newer = env.plant(&turn, 2, 11, newer_json);

    let error = env.db.load_transcript(thread.id).unwrap_err();

    assert!(
        matches!(
            error,
            DbError::Content(EvolutionError::TooNew {
                stored: 11,
                current: 10,
                ..
            })
        ),
        "{error:?}"
    );
    assert_eq!(env.stored(old), (1, old_json.to_owned()));
    assert_eq!(env.stored(newer), (11, newer_json.to_owned()));
}

#[test]
fn an_old_payload_without_the_old_shape_fails_typed_and_stays_as_it_was() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let broken_json = r#"{"type":"text","text":"um bloco solto, não uma lista"}"#;
    let broken = env.plant(&turn, 1, 1, broken_json);

    let error = env.db.load_transcript(thread.id).unwrap_err();

    assert!(
        matches!(
            error,
            DbError::Content(EvolutionError::Malformed { version: 1, .. })
        ),
        "{error:?}"
    );
    assert_eq!(env.stored(broken), (1, broken_json.to_owned()));
}

#[test]
fn a_queued_message_stored_in_the_old_format_reads_at_the_current_version_and_is_rewritten_in_it() {
    let mut env = env();
    let (thread, _) = env.prompted();
    let queued = env.plant_queued(&thread, 1, r#"[{"type":"text","text":"e os testes?"}]"#);
    let version = env.version(&thread);

    let queue = env.db.queue(thread.id).unwrap();

    assert_eq!(queue[0].content, text("e os testes?"));
    assert_eq!(
        env.version(&thread),
        version,
        "D29: regravar o payload evoluído na leitura não sobe a mutation_version"
    );
    assert_eq!(
        env.stored_queued(queued),
        (
            10,
            r#"{"blocks":[{"type":"text","text":"e os testes?"}]}"#.to_owned()
        )
    );
}

#[test]
fn every_old_message_of_a_long_transcript_is_rewritten_at_the_current_version() {
    let mut env = env();
    let (thread, turn) = env.prompted();
    let old: Vec<_> = (1..=1_001)
        .map(|seq| env.plant(&turn, seq, 1, r#"[{"type":"text","text":"antiga"}]"#))
        .collect();

    let transcript = env.db.load_transcript(thread.id).unwrap();

    assert_eq!(transcript.turns[0].messages.len(), 1_002);
    for id in [old[0], old[999], old[1_000]] {
        assert_eq!(
            env.stored(id),
            (
                10,
                r#"{"blocks":[{"type":"text","text":"antiga"}]}"#.to_owned()
            )
        );
    }
    let still_old: u32 = Connection::open(env.db_path())
        .unwrap()
        .query_row(
            "SELECT count(*) FROM messages WHERE content_version = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(still_old, 0);
}
