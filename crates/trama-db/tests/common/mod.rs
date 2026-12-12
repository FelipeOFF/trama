//! O ambiente comum dos testes de integração: um banco temporário com o relógio parado e um
//! diretório aberto como workspace.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use tempfile::TempDir;
use trama_core::{
    ContentBlock, FixedClock, ModelRef, MutationVersion, Thread, Timestamp, Turn, TurnState,
};
use trama_db::{Db, Opened};

pub const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

/// Um banco novo num diretório temporário, com o relógio parado em [`START`].
pub fn temp_db() -> (TempDir, Arc<FixedClock>, Db) {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::at(START));
    let db = Db::open(&dir.path().join("trama.db"), clock.clone()).unwrap();
    (dir, clock, db)
}

/// Reverts the later imported-thread and usage changes before a fixture simulates a schema
/// older than 62.
pub fn undo_imported_threads(conn: &rusqlite::Connection) {
    conn.execute_batch(
        "ALTER TABLE request_usage DROP COLUMN metered_api;
         DROP TRIGGER turns_final_is_final;
         DROP TABLE imported_segments;
         DROP TABLE imported_threads;
         CREATE TRIGGER turns_final_is_final
         BEFORE UPDATE OF state ON turns
         WHEN OLD.state IN ('completed', 'cancelled', 'failed')
         BEGIN
             SELECT RAISE(ABORT, 'turno em estado final não muda');
         END;",
    )
    .unwrap();
}

pub struct Env {
    pub dir: TempDir,
    pub clock: Arc<FixedClock>,
    pub db: Db,
    /// O diretório `projeto`, aberto como workspace.
    pub opened: Opened,
}

pub fn env() -> Env {
    let (dir, clock, mut db) = temp_db();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let opened = db.open_workspace(&root).unwrap();
    Env {
        dir,
        clock,
        db,
        opened,
    }
}

impl Env {
    pub fn db_path(&self) -> PathBuf {
        self.dir.path().join("trama.db")
    }

    /// Reabre o banco no mesmo arquivo, como faria o app ao ser aberto de novo.
    pub fn reopen(&mut self) {
        self.db = Db::open(&self.db_path(), self.clock.clone()).unwrap();
    }

    /// Uma thread nova no checkout do workspace.
    pub fn thread(&mut self) -> Thread {
        self.db
            .create_thread(self.opened.checkout.id, Some("Thread"))
            .unwrap()
    }

    pub fn version(&self, thread: &Thread) -> MutationVersion {
        self.db.thread(thread.id).unwrap().mutation_version
    }

    /// Uma thread com um turno `pending` aberto pelo prompt "primeiro".
    pub fn prompted(&mut self) -> (Thread, Turn) {
        let thread = self.thread();
        let (turn, _) = self
            .db
            .submit_prompt(
                thread.id,
                text("primeiro"),
                model(),
                thread.mutation_version,
            )
            .unwrap()
            .turn()
            .unwrap();
        (thread, turn)
    }

    /// Uma thread com um turno aberto em `streaming`.
    pub fn streaming(&mut self) -> (Thread, Turn) {
        let (thread, turn) = self.prompted();
        let version = self.version(&thread);
        let turn = self
            .db
            .advance_turn(turn.id, TurnState::Streaming, None, version)
            .unwrap();
        (thread, turn)
    }
}

/// Builds fixture commands without the caller's repository-local environment.
pub fn git_command(dir: &Path) -> Command {
    static LOCAL_ENV_VARS: OnceLock<String> = OnceLock::new();
    let local = LOCAL_ENV_VARS.get_or_init(|| {
        let output = Command::new("git")
            .args(["rev-parse", "--local-env-vars"])
            .output()
            .unwrap();
        assert!(output.status.success(), "git local env vars: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    });
    let mut command = Command::new("git");
    for key in local.lines() {
        command.env_remove(key);
    }
    command
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .current_dir(dir);
    command
}

/// Roda o `git` em `dir`, com autor e branch padrão fixos, e devolve a saída padrão.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_command(dir).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

pub fn model() -> ModelRef {
    ModelRef::new("anthropic", "claude-opus-5-5")
}

pub fn text(value: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: value.to_owned(),
    }]
}
