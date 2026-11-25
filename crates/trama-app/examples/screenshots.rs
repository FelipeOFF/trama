//! Screenshots of the app with sample data (L21), for the review to compare with images 2 and 3
//! of the M6 grill: the sidebar with a thread open, and the empty center with the τ.
//!
//! It opens a temporary instance, never the person's `~/.trama`, fills it with sample projects
//! and threads straight in the database, and renders the main window off screen with GPUI's
//! Metal renderer. Run it through `scripts/app_screenshots.sh`, which says where the files go.

// A script: it stops on the first failure and says so.
#![allow(clippy::print_stderr, clippy::print_stdout)]

#[path = "../../trama-llm/tests/common/keys.rs"]
#[allow(dead_code, clippy::unwrap_used)]
mod keys;
#[path = "../../trama-runtime/tests/common/machine.rs"]
#[allow(dead_code, clippy::unwrap_used, clippy::expect_used)]
mod machine;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, VisualTestAppContext, WindowHandle, px, size};
use trama_app::{Host, LocalAccount, TramaWindow};
use trama_core::external::SessionId;
use trama_core::{
    ContentBlock, FailureCategory, ModelRef, StopReason, SystemClock, ThreadId, TurnState,
};
use trama_db::Db;
use trama_runtime::{Instance, Options};

/// How long the script waits for the window before giving up.
const PATIENCE: Duration = Duration::from_secs(60);

type Result<T> = std::result::Result<T, trama_app::Error>;

fn main() {
    if let Err(error) = run() {
        eprintln!("screenshots failed: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: screenshots <output directory>")?,
    );
    std::fs::create_dir_all(&out)?;
    let dir = tempfile::tempdir()?;
    let instance = Instance::at(dir.path().join("instance"));
    let open = seed(dir.path(), &instance)?;
    let host = Arc::new(Host::open(instance, options(dir.path()))?);

    let mut cx = VisualTestAppContext::with_asset_source(
        gpui_platform::current_platform(false),
        Arc::new(assets::Assets),
    );
    // The runtime answers from its own threads.
    cx.executor().allow_parking();
    cx.update(trama_app::init)?;
    let account = Arc::new(LocalAccount::named("Felipe Oliveira"));
    let window: WindowHandle<TramaWindow> = cx
        .open_offscreen_window(size(px(1180.), px(780.)), |window, cx| {
            cx.new(|cx| TramaWindow::new(host, account, window, cx))
        })?;
    wait(&mut cx, window, |window, cx| {
        window.sidebar().read(cx).loaded()
    })?;

    save(&mut cx, window, &out.join("empty-state.png"))?;
    window.update(&mut cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(open, cx));
    })?;
    wait(&mut cx, window, |window, _| {
        window.open_thread_title().is_some()
    })?;
    save(&mut cx, window, &out.join("sidebar.png"))?;
    println!("{}", out.join("empty-state.png").display());
    println!("{}", out.join("sidebar.png").display());
    Ok(())
}

/// Runs the window until `done` holds, then lets it draw.
fn wait(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    done: impl Fn(&TramaWindow, &gpui::App) -> bool,
) -> Result<()> {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if window.read_with(cx, |window, cx| done(window, cx))? {
            break;
        }
        if started.elapsed() > PATIENCE {
            return Err("the window did not reach the expected state in time".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    window.update(cx, |_, window, _| window.refresh())?;
    cx.run_until_parked();
    Ok(())
}

fn save(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    path: &Path,
) -> Result<()> {
    let image = cx.capture_screenshot(window.into())?;
    image.save(path)?;
    Ok(())
}

/// The sample instance: two projects as in images 2 and 3, a thread with a child thread, a thread
/// running, one that failed and one idle. Returns the thread to open.
fn seed(dir: &Path, instance: &Instance) -> Result<ThreadId> {
    std::fs::create_dir_all(instance.dir())?;
    let mut db = Db::open(&instance.database(), SystemClock)?;
    let trama = dir.join("trama");
    let cortex = dir.join("cortex");
    std::fs::create_dir_all(&trama)?;
    std::fs::create_dir_all(&cortex)?;
    let trama = db.open_workspace(&trama)?.checkout.id;
    let cortex = db.open_workspace(&cortex)?.checkout.id;

    let hooks = db.create_thread(trama, Some("Ask whether delta has hooks"))?;
    turn(&mut db, hooks.id, Ending::Idle)?;
    let failed = db.create_thread(trama, Some("Port the settings schema check"))?;
    turn(&mut db, failed.id, Ending::Failed)?;
    let running = db.create_thread(cortex, Some("Review the open PRs of the backend"))?;
    turn(&mut db, running.id, Ending::Running)?;
    let status = db.create_thread(cortex, Some("Ask for current status in cortex"))?;
    turn(&mut db, status.id, Ending::Idle)?;
    let version = db.thread(status.id)?.mutation_version;
    let child = db.child_thread(status.id, &SessionId::new("sample-subagent"), version)?;
    let version = db.thread(child.id)?.mutation_version;
    db.rename_thread(child.id, Some("List the phases of the plan"), version)?;
    Ok(status.id)
}

enum Ending {
    Idle,
    Failed,
    Running,
}

/// Gives the thread a turn that ends as asked; a running one stays open.
fn turn(db: &mut Db, thread: ThreadId, ending: Ending) -> Result<()> {
    let version = db.thread(thread)?.mutation_version;
    let content = vec![ContentBlock::Text {
        text: "Sample prompt".to_owned(),
    }];
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let Some((turn, _)) = db.submit_prompt(thread, content, model, version)?.turn() else {
        return Err("the sample thread had a turn open".into());
    };
    let version = db.thread(thread)?.mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)?;
    let state = match ending {
        Ending::Running => return Ok(()),
        Ending::Idle => TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        Ending::Failed => TurnState::Failed {
            category: FailureCategory::ServerError,
            message: "sample failure".to_owned(),
            resume_at: None,
        },
    };
    let version = db.thread(thread)?.mutation_version;
    db.close_turn(turn.id, None, state, None, version)?;
    Ok(())
}

/// The runtime's options for the sample instance: a temporary home, the key in memory, no
/// provider and no reading of the real machine.
fn options(dir: &Path) -> Options {
    Options::default()
        .with_home(dir.join("home"))
        .with_system_root(dir.join("system"))
        .with_key_source(keys::MemoryKey::empty())
        .with_machine_sampler(machine::FakeMachine::default())
        .with_env(|_| None)
}
