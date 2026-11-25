//! Screenshots of the app with sample data (L21), for the review to compare with images 2, 3 and 8
//! of the M6 grill: the empty center with the τ, the sidebar with a thread open on its transcript
//! and grouped actions, and the composer with a draft.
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

use gpui::{AppContext as _, Image, ImageFormat, VisualTestAppContext, WindowHandle, px, size};
use trama_app::{Host, LocalAccount, TramaWindow};
use trama_core::external::SessionId;
use trama_core::{
    ContentBlock, FailureCategory, ModelRef, Reasoning, Role, StopReason, SystemClock, ThreadId,
    TurnId, TurnState,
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
    wait(&mut cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.loaded() && store.place().is_some()
        })
    })?;
    save(&mut cx, window, &out.join("thread.png"))?;
    window.update(&mut cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.add_image(
                    "pasted-screenshot",
                    Arc::new(Image::from_bytes(ImageFormat::Png, PASTED_IMAGE.to_vec())),
                );
                view.set_draft(DRAFT, window_cx, cx);
            });
        }
    })?;
    wait(&mut cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).can_send(cx))
    })?;
    save(&mut cx, window, &out.join("composer.png"))?;
    for name in ["empty-state", "thread", "composer"] {
        println!("{}", out.join(format!("{name}.png")).display());
    }
    Ok(())
}

/// The pasted image of the draft, as in image 8.
const PASTED_IMAGE: &[u8] = include_bytes!("../assets/pasted-screenshot.png");

/// The draft at the end of the transcript, as in image 8.
const DRAFT: &str = "\
Look how text can be typed here:
![image](pasted-screenshot)
And you can paste images and they show up

## look at the headings

It accepts markdown";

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
    // A git checkout on `main`, for the bar's "cortex / main".
    std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&cortex)
        .status()?;
    let trama = db.open_workspace(&trama)?.checkout.id;
    let cortex = db.open_workspace(&cortex)?.checkout.id;

    let hooks = db.create_thread(trama, Some("Ask whether delta has hooks"))?;
    turn(&mut db, hooks.id, Ending::Idle)?;
    let failed = db.create_thread(trama, Some("Port the settings schema check"))?;
    turn(&mut db, failed.id, Ending::Failed)?;
    let running = db.create_thread(cortex, Some("Review the open PRs of the backend"))?;
    turn(&mut db, running.id, Ending::Running)?;
    let status = db.create_thread(cortex, Some("Ask for current status in cortex"))?;
    status_transcript(&mut db, status.id)?;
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

/// The transcript of image 3: a question, the agent's thinking, its prose with inline code, two
/// groups of commands and reads, and a last command still open at the end.
fn status_transcript(db: &mut Db, thread: ThreadId) -> Result<()> {
    let version = db.thread(thread)?.mutation_version;
    let prompt = vec![text("How are we doing here?")];
    let model = ModelRef::new("anthropic", "kimi-for-coding");
    let Some((turn, _)) = db.submit_prompt(thread, prompt, model, version)?.turn() else {
        return Err("the sample thread had a turn open".into());
    };
    let version = db.thread(thread)?.mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)?;
    let thinking = |thought: &str| {
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: thought.to_owned(),
            signature: "sample".to_owned(),
        })
    };
    agent(
        db,
        thread,
        turn.id,
        vec![
            thinking("The person asks for the status; check the workspace first."),
            text("Let me check the current state of the workspace to answer."),
            tool("t1", "terminal", "git status --short"),
            thinking("Look at the submodules too."),
            tool("t2", "terminal", "cat .gitmodules"),
        ],
    )?;
    results(
        db,
        thread,
        turn.id,
        &[
            ("t1", " M cortex-api"),
            ("t2", "[submodule \"cortex-api\"]"),
        ],
    )?;
    agent(
        db,
        thread,
        turn.id,
        vec![
            text(
                "The workspace holds `cortex-api`, `cortex-frontend` and `cortex-infra`, listed in `.gitmodules`. Only **cortex-api** has local changes.\n\n```rust\nfn main() {\n    println!(\"cortex\");\n}\n```",
            ),
            tool("t3", "terminal", "ls .planning"),
            tool("t4", "read_file", ".planning/ROADMAP.md"),
            tool("t5", "read_file", ".planning/STATE.md"),
            thinking("Enough to sum up."),
            tool("t6", "read_file", ".planning/active-prs.md"),
        ],
    )?;
    results(
        db,
        thread,
        turn.id,
        &[
            ("t3", "phases\nquick"),
            ("t4", "# Roadmap"),
            ("t5", "# State"),
            ("t6", "# PRs"),
        ],
    )?;
    agent(
        db,
        thread,
        turn.id,
        vec![
            text("Now I have a good picture. Let me also check the phases directory for v1.12."),
            tool(
                "t7",
                "terminal",
                "ls .planning/phases/ 2>/dev/null; echo \"---\"; ls .planning/quick/ | tail -5",
            ),
        ],
    )?;
    results(
        db,
        thread,
        turn.id,
        &[(
            "t7",
            "27-brand-assets-ingestion    34-browser-os-chrome-theming\n28-design-tokens             35-shadcn-components-adaptation\n29-typography-scale          36-icon-set-review\n30-motion-guidelines         37-docs-site-refresh\n---\n260504-mfu-medium-followups\n260504-orm-query-interceptor",
        )],
    )?;
    let version = db.thread(thread)?.mutation_version;
    let state = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    db.close_turn(turn.id, None, state, None, version)?;
    Ok(())
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

fn tool(id: &str, name: &str, subject: &str) -> ContentBlock {
    let key = if name == "terminal" {
        "command"
    } else {
        "path"
    };
    ContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input: serde_json::json!({ key: subject }),
    }
}

fn agent(db: &mut Db, thread: ThreadId, turn: TurnId, content: Vec<ContentBlock>) -> Result<()> {
    let version = db.thread(thread)?.mutation_version;
    db.append_message(turn, Role::Assistant, content, version)?;
    Ok(())
}

fn results(db: &mut Db, thread: ThreadId, turn: TurnId, outputs: &[(&str, &str)]) -> Result<()> {
    let content = outputs
        .iter()
        .map(|(id, output)| ContentBlock::ToolResult {
            tool_use_id: (*id).to_owned(),
            content: (*output).to_owned(),
            is_error: false,
        })
        .collect();
    let version = db.thread(thread)?.mutation_version;
    db.append_message(turn, Role::User, content, version)?;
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
