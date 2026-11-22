// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]
#![allow(
    clippy::mutex_atomic,
    reason = "Condvar checks and waits under the same mutex to avoid lost wakeups."
)]

use std::sync::{Arc, Condvar, Mutex};

use futures_util::poll;

use serde_json::{Value, json};
use trama_core::{ContentBlock, ModelRef, Redactions, SystemClock};
use trama_llm::{CancellationToken, ToolDefinition};

use super::Calls;
use crate::bridge::Bridge;
use crate::tools::{
    INTERRUPTED, NestedInstructions, Pages, TerminalContext, Tool, ToolContext, ToolFuture,
    ToolOutput, ToolSet,
};

/// Uma tool que nunca termina sozinha: a que grava a própria saída de cancelamento termina com ela
/// quando o turno a cancela; a outra fica presa, como numa leitura do disco.
struct Endless {
    name: &'static str,
    /// Se a chamada grava a própria saída de cancelamento.
    own_output: bool,
}

impl Tool for Endless {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.to_owned(),
            description: "Never ends on its own.".to_owned(),
            input_schema: json!({ "type": "object" }),
        }
    }

    fn summary(&self, _: &Value) -> String {
        String::new()
    }

    fn records_cancellation(&self) -> bool {
        self.own_output
    }

    fn run(&self, _: Value, context: ToolContext) -> ToolFuture {
        let own_output = self.own_output;
        Box::pin(async move {
            if !own_output {
                std::future::pending::<()>().await;
            }
            context.cancel.cancelled().await;
            ToolOutput::error("shown so far\nCommand was interrupted by the user")
        })
    }
}

async fn calls() -> (tempfile::TempDir, Calls) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let db = Bridge::open(
        root.join("trama.db"),
        Arc::new(SystemClock),
        Redactions::new(),
    )
    .await
    .unwrap();
    let checkout = root.clone();
    let turn = db
        .run(move |db| {
            let opened = db.open_workspace(&checkout)?;
            let thread = db.create_thread(opened.checkout.id, None)?;
            Ok(db
                .submit_prompt(
                    thread.id,
                    Vec::new(),
                    ModelRef::new("test", "test"),
                    thread.mutation_version,
                )?
                .turn()
                .unwrap()
                .0)
        })
        .await
        .unwrap();
    let tools = ToolSet::new(vec![
        Arc::new(Endless {
            name: "terminal",
            own_output: true,
        }),
        Arc::new(Endless {
            name: "reader",
            own_output: false,
        }),
    ]);
    let context = ToolContext {
        workspace_root: root.clone(),
        root,
        pages: Pages::new(db, turn.thread_id, turn.id),
        instructions: NestedInstructions::default(),
        cancel: CancellationToken::new(),
        terminal: TerminalContext::default(),
        settings: None,
        skills: None,
        hooks: None,
        redactions: trama_core::Redactions::new(),
    };
    (dir, Calls::new(Arc::new(tools), context))
}

fn result(id: &str, content: &str) -> ContentBlock {
    ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error: true,
    }
}

#[tokio::test]
async fn cancelling_waits_for_each_call_to_record_its_cancellation_output() {
    let (_dir, mut calls) = calls().await;
    calls.start(0, "toolu_1", "terminal", json!({}));
    calls.start(1, "toolu_2", "reader", json!({}));

    calls.cancel().await;

    assert!(!calls.is_running());
    assert_eq!(
        calls.results(),
        [
            result(
                "toolu_1",
                "shown so far\nCommand was interrupted by the user"
            ),
            result("toolu_2", INTERRUPTED),
        ]
    );
}

#[tokio::test]
async fn aborting_drops_the_running_calls_without_output() {
    let (_dir, mut calls) = calls().await;
    calls.start(0, "toolu_1", "terminal", json!({}));

    calls.abort().await;

    assert_eq!(calls.results(), []);
}

/// Libera a escrita mesmo quando uma asserção falha, sem deixar a thread de bloqueio presa.
struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Release {
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        self.open();
    }
}

struct BlockingEdit {
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Arc<(Mutex<bool>, Condvar)>,
}

impl BlockingEdit {
    fn new() -> (Self, tokio::sync::oneshot::Receiver<()>, Release) {
        let (entered, receiver) = tokio::sync::oneshot::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        (
            Self {
                entered: Mutex::new(Some(entered)),
                release: Arc::clone(&release),
            },
            receiver,
            Release(release),
        )
    }
}

impl Tool for BlockingEdit {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "edit_file".to_owned(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn summary(&self, _: &Value) -> String {
        String::new()
    }

    fn edits_files(&self) -> bool {
        true
    }

    fn run(&self, _: Value, context: ToolContext) -> ToolFuture {
        let entered = self.entered.lock().unwrap().take().unwrap();
        let release = Arc::clone(&self.release);
        crate::tools::blocking(move || {
            entered.send(()).unwrap();
            let (mutex, condition) = &*release;
            let guard = condition
                .wait_while(mutex.lock().unwrap(), |open| !*open)
                .unwrap();
            drop(guard);
            std::fs::write(context.root.join("edited.txt"), "saved").unwrap();
            Ok("Saved the edit.".to_owned())
        })
    }
}

#[tokio::test]
async fn cancelling_an_edit_waits_for_its_real_result_instead_of_detaching_the_write() {
    let (_dir, calls) = calls().await;
    let (edit, entered, release) = BlockingEdit::new();
    let mut future = super::execution(&edit, json!({}), calls.context.clone());
    assert!(poll!(&mut future).is_pending());
    entered.await.unwrap();

    calls.context.cancel.cancel();
    assert!(
        poll!(&mut future).is_pending(),
        "the cancellation detached a running write"
    );
    release.open();
    assert_eq!(future.await, ToolOutput::ok("Saved the edit."));
    assert_eq!(
        std::fs::read_to_string(calls.context.root.join("edited.txt")).unwrap(),
        "saved"
    );
}

#[tokio::test]
async fn retry_waits_for_an_in_flight_edit_and_keeps_its_result() {
    let (_dir, mut calls) = calls().await;
    let (edit, entered, release) = BlockingEdit::new();
    calls.tools = Arc::new(ToolSet::new(vec![Arc::new(edit)]));
    calls.start(0, "edit", "edit_file", json!({}));
    entered.await.unwrap();
    let cancel = calls.context.cancel.clone();
    let stopped = tokio::spawn(async move {
        calls.abort().await;
        calls.results()
    });
    cancel.cancelled().await;
    release.open();

    assert_eq!(
        stopped.await.unwrap(),
        [ContentBlock::ToolResult {
            tool_use_id: "edit".to_owned(),
            content: "Saved the edit.".to_owned(),
            is_error: false,
        }]
    );
}

#[tokio::test]
async fn a_cancelled_native_edit_writes_nothing() {
    let (_dir, calls) = calls().await;
    let context = calls.context.clone();
    context.cancel.cancel();
    let tools = ToolSet::native();
    for (name, input) in [
        (
            "edit_file",
            json!({ "path": "new.txt", "edits": [{ "old_string": "", "new_string": "new" }] }),
        ),
        (
            "apply_patch",
            json!("*** Begin Patch\n*** Add File: new.txt\n+new\n*** End Patch"),
        ),
    ] {
        let output = tools.get(name).unwrap().run(input, context.clone()).await;
        assert!(output.is_error, "{output:?}");
        assert!(!context.root.join("new.txt").exists());
    }
}

#[tokio::test]
async fn overlapping_checkouts_share_the_reservation_until_their_read_and_write_finish() {
    let (_dir, calls) = calls().await;
    let root = calls.context.root.clone();
    let checkout = root.join("api");
    std::fs::create_dir(&checkout).unwrap();
    let file = checkout.join("counter.txt");
    let mut nested = calls.context.clone();
    nested.root = checkout;
    std::fs::write(&file, "a").unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let release = Release(Arc::new((Mutex::new(false), Condvar::new())));
    let blocked = Arc::clone(&release.0);
    let mut first = crate::tools::mutation::run(nested, move |context| {
        let path = context.root.join("counter.txt");
        let text = std::fs::read_to_string(&path).unwrap();
        entered.send(()).unwrap();
        let guard = blocked
            .1
            .wait_while(blocked.0.lock().unwrap(), |open| !*open)
            .unwrap();
        drop(guard);
        std::fs::write(path, text + "b").unwrap();
        Ok(ToolOutput::ok("first"))
    });
    assert!(poll!(&mut first).is_pending());
    waiting.await.unwrap();
    let competing = crate::tools::path::resolve(&root, ".").unwrap();
    assert_eq!(
        competing.try_lock().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    let mut second = crate::tools::mutation::run(calls.context.clone(), move |context| {
        let path = context.root.join("api/counter.txt");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, text + "c").unwrap();
        Ok(ToolOutput::ok("second"))
    });
    assert!(poll!(&mut second).is_pending());
    release.open();
    assert!(!first.await.is_error);
    assert!(!second.await.is_error);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "abc");
    competing.try_lock().unwrap();
}

#[tokio::test]
async fn a_detached_checkout_remains_writable_when_its_workspace_root_disappears() {
    let (_dir, calls) = calls().await;
    let mut context = calls.context.clone();
    context.workspace_root = context.root.join("missing-workspace");
    let tools = ToolSet::native();
    let output = tools
        .get("edit_file")
        .unwrap()
        .run(
            json!({ "path": "new.txt", "edits": [{ "old_string": "", "new_string": "new" }] }),
            context.clone(),
        )
        .await;

    assert!(!output.is_error, "{output:?}");
    assert_eq!(
        std::fs::read_to_string(context.root.join("new.txt")).unwrap(),
        "new"
    );
}

#[tokio::test]
async fn an_edit_cancelled_while_waiting_for_the_checkout_does_not_write_after_release() {
    let (_dir, calls) = calls().await;
    let locked = crate::tools::path::resolve(&calls.context.root, ".").unwrap();
    locked.try_lock().unwrap();
    let tools = ToolSet::native();
    let mut edit = tools.get("edit_file").unwrap().run(
        json!({ "path": "new.txt", "edits": [{ "old_string": "", "new_string": "new" }] }),
        calls.context.clone(),
    );
    assert!(poll!(&mut edit).is_pending());
    calls.context.cancel.cancel();
    assert!(edit.await.is_error);
    drop(locked);
    assert!(!calls.context.root.join("new.txt").exists());
}

struct ReadThenPause(Mutex<Option<tokio::sync::oneshot::Sender<()>>>);

impl Tool for ReadThenPause {
    fn definition(&self) -> ToolDefinition {
        crate::tools::read_file::ReadFile.definition()
    }
    fn summary(&self, _: &Value) -> String {
        String::new()
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        let read = self.0.lock().unwrap().take().unwrap();
        Box::pin(async move {
            let output = crate::tools::read_file::ReadFile.run(input, context).await;
            read.send(()).unwrap();
            std::future::pending::<()>().await;
            output
        })
    }
}

#[tokio::test]
async fn instructions_from_a_discarded_read_are_attached_to_the_next_completed_read() {
    let (_dir, mut calls) = calls().await;
    std::fs::create_dir(calls.context.root.join("src")).unwrap();
    std::fs::write(calls.context.root.join("src/AGENTS.md"), "Local rules.").unwrap();
    std::fs::write(calls.context.root.join("src/a.txt"), "a").unwrap();
    calls.context.instructions = NestedInstructions::new(&calls.context.root, &[], []);
    let (sent, read) = tokio::sync::oneshot::channel();
    calls.tools = Arc::new(ToolSet::new(vec![Arc::new(ReadThenPause(Mutex::new(
        Some(sent),
    )))]));
    calls.start(0, "lost", "read_file", json!({"path": "src/a.txt"}));
    read.await.unwrap();
    calls.abort().await;
    assert!(calls.results().is_empty());

    let mut context = calls.context.clone();
    context.cancel = CancellationToken::new();
    let mut next = Calls::new(Arc::new(ToolSet::native()), context);
    for index in 0..2 {
        next.start(
            index,
            &format!("read_{index}"),
            "read_file",
            json!({"path": "src/a.txt"}),
        );
        let finished = next.next().await;
        next.keep(finished).await;
    }
    let results = next.results();
    for (index, block) in results.iter().enumerate() {
        let ContentBlock::ToolResult {
            content, is_error, ..
        } = block
        else {
            panic!("missing result");
        };
        assert!(!is_error);
        assert_eq!(content.contains("Local rules."), index == 0, "{content}");
    }
    assert_eq!(results.len(), 2);
}
