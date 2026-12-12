//! What the app's tests share: an instance in a temporary directory with the runtime inside the
//! app, the provider's fake server of trama-llm's tests in place of Anthropic, and a way to wait
//! for what the window shows.
//!
//! The server and the scripts are the same files as trama-llm's and trama-runtime's tests,
//! included by path. The key of the credentials stays in the test's memory, never in the
//! keychain, and the home directory is temporary.

// Each test file uses only part of this module.
#![allow(dead_code, unused_imports)]

pub mod agent;
#[path = "../../../trama-llm/tests/common/anthropic.rs"]
pub mod anthropic;
#[path = "../../../trama-llm/tests/common/keys.rs"]
pub mod keys;
#[path = "../../../trama-runtime/tests/common/machine.rs"]
pub mod machine;
#[path = "../../../trama-runtime/tests/common/mcp.rs"]
pub mod mcp;
#[path = "../../../trama-llm/tests/common/openai.rs"]
pub mod openai;
#[path = "../../../trama-llm/tests/common/server.rs"]
pub mod server;
#[path = "../../../trama-llm/tests/common/websocket.rs"]
pub mod websocket;
#[path = "../../../trama-acp/tests/common/xprotect.rs"]
pub mod xprotect;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::Notify;
use trama_app::{AccountProvider, Host, LocalAccount, ThreadView, TramaWindow};
use trama_core::{ContentBlock, Message, MessageId, Role, ThreadId, Timestamp, TurnId};
use trama_runtime::{Instance, Options, Prompt, Runtime, TurnHandle};

pub use keys::MemoryKey;
pub use server::{Piece, Reply, TestServer};

/// How long a test waits for what it expects before giving up. Loose for a loaded machine: the
/// limit only declares the failure.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// The key the instance's environment gives Anthropic.
pub const KEY: &str = "test-key";

/// The name of the person in the tests, as `git config` would give it.
pub const PERSON: &str = "Felipe Oliveira";

/// A transcript message with one text block, for the Messages API scripts.
pub fn message(role: Role, text: &str) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        created_at: Timestamp::from_millis(0),
    }
}

/// An SSE event line: `event:` with the name and `data:` with the JSON, ending in a blank line.
pub fn sse(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// A reply of the agent with the text.
pub fn answer(text: &str) -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &anthropic::text_block(0, &[text])
            + &anthropic::message_end("end_turn", 3),
    )
}

/// A reply of the agent that waits for the test to release it.
pub fn held(text: &str) -> (Reply, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let mut reply = answer(text);
    reply.body.insert(0, Piece::Wait(Arc::clone(&release)));
    (reply, release)
}

/// A reply of the agent that streams the text and then hangs, with the connection open, until
/// the turn gives it up.
pub fn hanging(text: &str) -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &anthropic::block_start(0, serde_json::json!({ "type": "text", "text": "" }))
            + &anthropic::delta(0, serde_json::json!({ "type": "text_delta", "text": text })),
    )
    .ending(server::Ending::Hang)
}

/// A thinking block of the Messages API, with its signature.
pub fn thinking_block(index: usize, text: &str) -> String {
    anthropic::block_start(
        index,
        serde_json::json!({ "type": "thinking", "thinking": "", "signature": "" }),
    ) + &anthropic::delta(
        index,
        serde_json::json!({ "type": "thinking_delta", "thinking": text }),
    ) + &anthropic::delta(
        index,
        serde_json::json!({ "type": "signature_delta", "signature": "signature-1" }),
    ) + &anthropic::block_stop(index)
}

/// A tool call block of the Messages API, with its whole input.
pub fn tool_use_block(index: usize, id: &str, name: &str, input: &Value) -> String {
    anthropic::block_start(
        index,
        serde_json::json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
    ) + &anthropic::delta(
        index,
        serde_json::json!({ "type": "input_json_delta", "partial_json": input.to_string() }),
    ) + &anthropic::block_stop(index)
}

/// An instance in a temporary directory, with a `project` directory, the fake server in place of
/// Anthropic and the app's host on it.
pub struct Env {
    pub dir: TempDir,
    /// The tokio runtime of the server and of the other processes' runtimes.
    pub tokio: tokio::runtime::Runtime,
    pub server: TestServer,
    pub keys: MemoryKey,
    pub host: Arc<Host>,
    /// The fake Claude Agent the runtimes start, if the test has one, and whether its switch is
    /// on from the start.
    agent: Option<PathBuf>,
    agent_on: bool,
}

impl Env {
    pub fn new() -> Self {
        Self::with(|options| options)
    }

    /// Like [`Env::new`], with the Claude Agent on the fake agent.
    pub fn with_agent(agent: &agent::FakeAgent) -> Self {
        Self::build(Some(agent.executable()), true, |options| options)
    }

    /// Like [`Env::with_agent`], with the Claude Agent's switch off until the settings file turns
    /// it on.
    pub fn with_agent_off(agent: &agent::FakeAgent) -> Self {
        Self::build(Some(agent.executable()), false, |options| options)
    }

    /// Like [`Env::new`], with the runtime's options adjusted, as with a fixed clock.
    pub fn with(adjust: impl FnOnce(Options) -> Options) -> Self {
        Self::build(None, false, adjust)
    }

    fn build(
        agent: Option<PathBuf>,
        agent_on: bool,
        adjust: impl FnOnce(Options) -> Options,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("project")).unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let server = tokio.block_on(TestServer::start());
        server.always(
            "GET",
            "/v1/models",
            anthropic::listing(vec![anthropic::listed("claude-opus-5-5", 32_000)]),
        );
        let keys = MemoryKey::empty();
        let host = Host::open(
            Instance::at(dir.path().join("instance")),
            adjust(options(&server, &dir, &keys, agent.clone(), agent_on)),
        )
        .unwrap();
        Self {
            dir,
            tokio,
            server,
            keys,
            host: Arc::new(host),
            agent,
            agent_on,
        }
    }

    pub fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The instance's settings file.
    pub fn settings_file(&self) -> PathBuf {
        self.host.runtime().instance().settings()
    }

    pub fn runtime(&self) -> &Runtime {
        self.host.runtime()
    }

    /// Opens a directory as a workspace and starts a thread in it with the prompt, in the app's
    /// own runtime.
    pub fn start_in(&self, dir: PathBuf, prompt: &str) -> TurnHandle {
        self.start_prompt(dir, Prompt::text(prompt))
    }

    /// Starts a thread in the directory with the prompt, as it is.
    pub fn start_prompt(&self, dir: PathBuf, prompt: Prompt) -> TurnHandle {
        let runtime = self.runtime().clone();
        self.tokio
            .block_on(self.host.spawn(async move {
                let opened = runtime.open_workspace(dir).await.unwrap();
                runtime
                    .start_thread(opened.opened.checkout.id, prompt)
                    .await
                    .unwrap()
            }))
            .unwrap()
    }

    /// Starts a thread in the project, in the app's own runtime.
    pub fn start(&self, prompt: &str) -> TurnHandle {
        self.start_in(self.project(), prompt)
    }

    /// Waits for the turn to end.
    pub fn finish(&self, handle: TurnHandle) {
        self.tokio.block_on(async {
            tokio::time::timeout(PATIENCE, async move {
                let mut handle = handle;
                while handle.next_event().await.is_some() {}
                handle.outcome().await.unwrap()
            })
            .await
            .expect("the turn did not end in time")
        });
    }

    /// Starts a thread in the project and waits for its turn to end.
    pub fn answered(&self, prompt: &str) -> ThreadId {
        let handle = self.start(prompt);
        let thread = handle.thread();
        self.finish(handle);
        thread
    }

    /// Creates a thread without a project, in the app's own runtime (#155).
    pub fn without_project(&self) -> ThreadId {
        let runtime = self.runtime().clone();
        self.tokio
            .block_on(
                self.host.spawn(async move {
                    runtime.create_thread_without_project().await.unwrap().id
                }),
            )
            .unwrap()
    }

    /// Sends the prompt to the thread from the runtime, as another view would, and waits for the
    /// turn it opens to end.
    pub fn prompt(&self, thread: ThreadId, text: &str) {
        let runtime = self.runtime().clone();
        let prompt = Prompt::text(text);
        let sent = self
            .tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.prompt_thread(thread, prompt).await.unwrap() }),
            )
            .unwrap();
        let trama_runtime::Sent::Started(handle) = sent else {
            panic!("the prompt did not open a turn");
        };
        self.finish(handle);
    }

    /// The thread as the runtime lists it now.
    pub fn summary(&self, thread: ThreadId) -> trama_runtime::ThreadSummary {
        let runtime = self.runtime().clone();
        self.tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.workspace_threads().await.unwrap() }),
            )
            .unwrap()
            .into_iter()
            .flat_map(|project| project.threads)
            .find(|summary| summary.thread.id == thread)
            .expect("the runtime lists the thread")
    }

    /// Records that the person opened the thread, so it is no longer unread and stays in its
    /// place in the sidebar, out of "Unread" (#144).
    pub fn seen(&self, thread: ThreadId) {
        let runtime = self.runtime().clone();
        self.tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.mark_thread_opened(thread).await.unwrap() }),
            )
            .unwrap();
    }

    /// The thread as the runtime lists it now, with a project or without.
    pub fn summary_anywhere(&self, thread: ThreadId) -> trama_runtime::ThreadSummary {
        let runtime = self.runtime().clone();
        let listed = self
            .tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.instance_threads().await.unwrap() }),
            )
            .unwrap();
        listed
            .projects
            .into_iter()
            .flat_map(|project| project.threads)
            .chain(listed.threads)
            .find(|summary| summary.thread.id == thread)
            .expect("the runtime lists the thread")
    }

    /// What the thread's open turn waits for, as the runtime tells it.
    pub fn waiting_on(&self, thread: ThreadId) -> Option<trama_runtime::WaitingOn> {
        self.summary(thread).waiting_on
    }

    /// Whether the runtime counts the thread as unread.
    pub fn is_unread(&self, thread: ThreadId) -> bool {
        self.summary(thread).unread
    }

    /// The options of the test runtimes, for another host on the same instance.
    pub fn options(&self) -> Options {
        options(
            &self.server,
            &self.dir,
            &self.keys,
            self.agent.clone(),
            self.agent_on,
        )
    }

    /// Another runtime on the same instance, as another process's.
    pub fn other_runtime(&self) -> Runtime {
        self.other_runtime_with(|options| options)
    }

    pub fn other_runtime_with(&self, adjust: impl FnOnce(Options) -> Options) -> Runtime {
        let instance = Instance::at(self.runtime().instance().dir());
        let options = options(
            &self.server,
            &self.dir,
            &self.keys,
            self.agent.clone(),
            self.agent_on,
        );
        self.tokio
            .block_on(Runtime::open_with(instance, adjust(options)))
            .unwrap()
    }

    /// The workspace of the project.
    pub fn workspace(&self) -> trama_core::WorkspaceId {
        let runtime = self.runtime().clone();
        let dir = self.project();
        self.tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.existing_workspace(dir).await.unwrap().unwrap() }),
            )
            .unwrap()
            .workspace
            .id
    }

    /// The checkout of the project, opened as a workspace.
    pub fn workspace_checkout(&self) -> trama_core::CheckoutId {
        let runtime = self.runtime().clone();
        let dir = self.project();
        self.tokio
            .block_on(
                self.host
                    .spawn(async move { runtime.open_workspace(dir).await.unwrap() }),
            )
            .unwrap()
            .opened
            .checkout
            .id
    }

    /// Another host on the same instance, as the app's after a restart.
    pub fn restarted_host(&self) -> Arc<Host> {
        Arc::new(
            Host::open(
                Instance::at(self.runtime().instance().dir()),
                self.options(),
            )
            .unwrap(),
        )
    }

    /// Opens the main window with the person of [`PERSON`].
    pub fn open<'a>(
        &self,
        cx: &'a mut TestAppContext,
    ) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
        self.open_as(cx, Arc::new(LocalAccount::named(PERSON)))
    }

    /// Opens the main window with the account.
    pub fn open_as<'a>(
        &self,
        cx: &'a mut TestAppContext,
        account: Arc<dyn AccountProvider>,
    ) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
        // The runtime answers from its own threads.
        cx.executor().allow_parking();
        cx.update(|cx| {
            trama_app::init(cx).unwrap_or_else(|error| panic!("the app sets up: {error}"));
        });
        open_window(cx, Arc::clone(&self.host), account)
    }
}

/// Opens another main window of the app, already set up, on the host.
pub fn open_window(
    cx: &mut TestAppContext,
    host: Arc<Host>,
    account: Arc<dyn AccountProvider>,
) -> (Entity<TramaWindow>, &mut VisualTestContext) {
    let (window, cx) = cx.add_window_view(|window, cx| TramaWindow::new(host, account, window, cx));
    until(cx, |cx| loaded(&window, cx));
    (window, cx)
}

/// Whether the sidebar's first read came back.
pub fn loaded(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, cx| window.sidebar().read(cx).loaded())
}

/// Runs the window until `done` holds, waiting for the runtime's threads in between, or fails
/// after the patience.
#[track_caller]
pub fn until(cx: &mut VisualTestContext, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "the window did not reach the expected state in time"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the window shows an element with the debug selector.
pub fn shows(cx: &mut VisualTestContext, selector: String) -> bool {
    cx.debug_bounds(Box::leak(selector.into_boxed_str()))
        .is_some()
}

/// Where the element with the debug selector is, which must be shown.
pub fn bounds(cx: &mut VisualTestContext, selector: String) -> gpui::Bounds<gpui::Pixels> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
        .unwrap_or_else(|| panic!("the window shows {leaked}"))
}

/// Opens the thread from the sidebar and waits for its transcript.
pub fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// Where the character at the transcript's byte offset is drawn, a line high.
pub fn character(
    view: &Entity<ThreadView>,
    offset: usize,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<gpui::Pixels> {
    use gpui::EntityInputHandler as _;
    let (editor, offset) = view.read_with(cx, |view, cx| {
        let utf16 = view.transcript_text(cx)[..offset].encode_utf16().count();
        (view.editor().clone(), utf16)
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let element = *editor.last_bounds().expect("the editor was drawn");
            editor
                .bounds_for_range(offset..offset, element, window, cx)
                .expect("the offset is on screen")
        })
    })
}

pub fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

pub fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

pub fn draft(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::draft_text)
}

/// Whether the fake provider got a turn request whose last message has the text.
pub fn asked(env: &Env, text: &str) -> bool {
    env.server.requests().iter().any(|request| {
        request.path.starts_with("/v1/messages")
            && request.json()["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .is_some_and(|message| message.to_string().contains(text))
    })
}

/// The options of the test runtimes: the temporary home and the test's key, and Anthropic on the
/// fake server.
fn options(
    server: &TestServer,
    dir: &TempDir,
    keys: &MemoryKey,
    agent: Option<PathBuf>,
    agent_on: bool,
) -> Options {
    let base_url = server.base_url();
    let home = dir.path().join("home");
    // A test with the fake Claude Agent turns its switch on: an agent that is off refuses the
    // turn (L176).
    let options = if agent.is_some() && agent_on {
        Options::default().with_setting("agents.claude-agent.enabled", true)
    } else {
        Options::default()
    };
    let no_agent = agent.unwrap_or_else(|| dir.path().join("agent-not-configured"));
    options
        // The machine's own Ollama or LM Studio stay out of the tests (#213).
        .with_local_model_servers(false)
        .with_home(home.clone())
        .with_system_root(dir.path().join("system"))
        .with_key_source(keys.clone())
        // No test reads the real machine.
        .with_machine_sampler(machine::FakeMachine::default())
        .with_agent_environment([
            ("PATH", std::ffi::OsString::from("/usr/bin:/bin")),
            ("HOME", home.into_os_string()),
        ])
        .with_env(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            // A test without an agent fails locally if it tries to use one; it never installs it.
            "TRAMA_CLAUDE_ACP_EXECUTABLE" => Some(no_agent.display().to_string()),
            _ => None,
        })
}
