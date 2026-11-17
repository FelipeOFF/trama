//! Evolução do conteúdo das mensagens na leitura: o formato antigo volta na versão atual e é
//! regravado nela; o que não chega à versão atual falha com erro tipado e fica como estava.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::{Connection, params};
use tempfile::TempDir;
use trama_core::{
    ContentBlock, EvolutionError, FixedClock, MessageId, ModelRef, QueuedId, Role, Thread,
    Timestamp, Turn,
};
use trama_db::{Db, DbError, Opened};

const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

struct Env {
    dir: TempDir,
    db: Db,
    opened: Opened,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::at(START));
    let mut db = Db::open(&dir.path().join("trama.db"), clock).unwrap();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let opened = db.open_dir(&root).unwrap();
    Env { dir, db, opened }
}

impl Env {
    fn db_path(&self) -> PathBuf {
        self.dir.path().join("trama.db")
    }

    /// Uma thread com um turno aberto e uma mensagem `user`.
    fn prompted(&mut self) -> (Thread, Turn) {
        let thread = self
            .db
            .create_thread(self.opened.checkout.id, Some("Thread"))
            .unwrap();
        let (turn, _) = self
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
        (thread, turn)
    }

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

fn model() -> ModelRef {
    ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
    }
}

fn text(value: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: value.to_owned(),
    }]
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
    let version = env.db.thread(thread.id).unwrap().mutation_version;

    let transcript = env.db.load_transcript(thread.id).unwrap();

    let message = &transcript.turns[0].messages[1];
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(
        message.content,
        [
            ContentBlock::Thinking {
                thinking: "vou ler".to_owned(),
                signature: None,
            },
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
    assert_eq!(
        env.stored(old),
        (
            2,
            r#"{"blocks":[{"type":"thinking","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#
                .to_owned()
        )
    );
    assert_eq!(
        env.db.thread(thread.id).unwrap().mutation_version,
        version,
        "regravar no formato atual não muda o conteúdo da thread"
    );
    assert_eq!(env.db.load_transcript(thread.id).unwrap(), transcript);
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
    let version = env.db.thread(thread.id).unwrap().mutation_version;
    let queued = env
        .db
        .submit_prompt(thread.id, text("e os testes?"), model(), version)
        .unwrap()
        .queued()
        .unwrap();

    assert_eq!(
        env.stored(message.id),
        (
            2,
            r#"{"blocks":[{"type":"text","text":"leia o main"}]}"#.to_owned()
        )
    );
    assert_eq!(
        env.stored_queued(queued.id),
        (
            2,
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
    let newer = env.plant(&turn, 2, 3, newer_json);

    let error = env.db.load_transcript(thread.id).unwrap_err();

    assert!(
        matches!(
            error,
            DbError::Content(EvolutionError::TooNew {
                stored: 3,
                current: 2,
                ..
            })
        ),
        "{error:?}"
    );
    assert_eq!(env.stored(old), (1, old_json.to_owned()));
    assert_eq!(env.stored(newer), (3, newer_json.to_owned()));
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

    let queue = env.db.queue(thread.id).unwrap();

    assert_eq!(queue[0].content, text("e os testes?"));
    assert_eq!(
        env.stored_queued(queued),
        (
            2,
            r#"{"blocks":[{"type":"text","text":"e os testes?"}]}"#.to_owned()
        )
    );
}
