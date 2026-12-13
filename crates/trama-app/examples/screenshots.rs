//! Screenshots of the app with sample data (L21), for the review to compare with images 2, 3 and 8
//! of the M6 grill: the empty center with the τ, the sidebar with a thread open on its transcript
//! and grouped actions, the composer with a draft, and what needs the person (#138): a request
//! as a card in the transcript, the usage limit with the time the turn resumes, and an unread
//! thread; and the thread without a project (#155): the "New Thread in" menu with "No Project",
//! and the open thread, whose bar shows no checkout; an earlier prompt edited in place, with
//! the warning that sending removes the later messages (#141); and the fork (#142): the send
//! menu with "Send to Fork", the transcript's menu with "Fork Thread" and "Start Review", and the
//! fork open below the thread it came from, in its own copy of the checkout, with the
//! introduction "This fork is isolated from its parent thread" (L43); and the thread's context
//! menu in the sidebar (#143): its items, "Copy Options", a thread renamed in its row, the
//! "Pinned" and "Bookmarks" sections with a merge indicator, "Thread Details" and the
//! confirmation of "Delete"; and the tags (#145): the dots in the rows, the thread's menu with
//! the color shortcuts and "More Tags…", the menu with the favorite tags (#158), the tag manager
//! and its editor, "Show Tag Names" and the grouping by tag; and the local Inbox (#152): the open
//! request, a turn that finished and one
//! that failed, under "All" and under "Unread"; and "New Thread in" (#156): the menu with the
//! projects and "No Project", the project's menu with "New Thread in…" and the empty thread it
//! opens in the project; and the inline terminal (#146): the `@terminal:` picker with the
//! project under "New Terminal" (#174), a shell in place of the draft, beside the avatar, with
//! its header, and then in the background, with the composer bar's "Background Terminals" menu; and the composer's prefixes
//! (#147, #173): the `@` picker with its categories, the mentions filtered by a typed letter with
//! the folders and files of the checkout, and the `/` picker with the commands and the skills; and the Destaques (#149): the transcript's
//! menu with "Highlight Selection", the note of a new highlight, and the right-side drawer with
//! the Highlights panel, empty and then with the thread's highlights tinted in the transcript;
//! and the filter menu as print 25 (#172): its rows with the choice in effect, and the Sort by
//! and Projects submenus; and the command palette (#178): empty, filtering and in the Ask mode.
//!
//! It opens a temporary instance, never the person's `~/.trama`, fills it with sample projects
//! and threads straight in the database, and renders the main window off screen with GPUI's
//! Metal renderer. The request comes from a real turn, on the fake provider server of the tests,
//! on this machine only. Run it through `scripts/app_screenshots.sh`, which says where the files
//! go.

// A script: it stops on the first failure and says so.
#![allow(clippy::print_stderr, clippy::print_stdout)]

#[path = "../../trama-llm/tests/common/keys.rs"]
#[allow(dead_code, clippy::unwrap_used)]
mod keys;
#[path = "../../trama-runtime/tests/common/machine.rs"]
#[allow(dead_code, clippy::unwrap_used, clippy::expect_used)]
mod machine;
#[path = "../../trama-llm/tests/common/server.rs"]
#[allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::redundant_pub_crate
)]
mod server;
#[path = "../../trama-llm/tests/common/websocket.rs"]
#[allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::redundant_pub_crate
)]
mod websocket;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Image, ImageFormat, VisualTestAppContext, WindowHandle, px, size};
use serde_json::{Value, json};
use server::{Piece, Reply, TestServer};
use trama_app::file_pane::FilePane;
use trama_app::file_tab::FileRef;
use trama_app::llm_onboarding::{Choice, Step};
use trama_app::pane_layout::Direction;
use trama_app::{Host, LocalAccount, TramaWindow};
use trama_core::external::SessionId;
use trama_core::{
    Clock as _, ContentBlock, FailureCategory, ModelRef, Reasoning, Role, StopReason, SystemClock,
    ThreadId, Timestamp, TurnId, TurnState,
};
use trama_db::Db;
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::{Instance, Options, Prompt, SpawnRequest};

/// The screenshots the script saves, in order.
const SCREENS: [&str; 141] = [
    "llm-onboarding",
    "llm-onboarding-claude-agent",
    "llm-providers",
    "llm-providers-custom-provider",
    "empty-state",
    "user-menu",
    "thread",
    "thread-caret-first-line",
    "composer",
    "composer-image-folded",
    "composer-attachment",
    "edit-message",
    "send-to-fork-menu",
    "thread-menu",
    "fork",
    "request",
    "usage-limit",
    "new-thread-menu",
    "no-project-thread",
    "sidebar-thread-menu",
    "sidebar-copy-options",
    "sidebar-rename",
    "sidebar-pinned",
    "thread-details",
    "delete-confirmation",
    "sidebar-filter-menu",
    "sidebar-filter-submenu",
    "sidebar-unread",
    "sidebar-group-time",
    "sidebar-show-more",
    "sidebar-group-state",
    "sidebar-manual-order",
    "sidebar-show-more-children",
    "sidebar-unarchive-menu",
    "sidebar-tags",
    "sidebar-tags-menu",
    "sidebar-favorite-tags-menu",
    "sidebar-tag-manager",
    "sidebar-tag-editor",
    "sidebar-tag-names",
    "sidebar-group-tag",
    "inbox",
    "inbox-unread",
    "inbox-mark-read",
    "new-thread-in-menu",
    "project-menu",
    "project-actions-menu",
    "projects-removed",
    "filter-projects",
    "pinned-actions-menu",
    "new-thread-in-project",
    "work-in-menu",
    "empty-thread-draft",
    "empty-thread-caret-first-line",
    "empty-thread-select-all",
    "empty-thread-context-breakdown",
    "terminal-picker",
    "inline-terminal",
    "background-terminals-menu",
    "agent-background-terminal",
    "agent-background-terminals-menu",
    "mention-picker",
    "mention-typing",
    "slash-picker",
    "mention-help-link",
    "drawing",
    "drawing-source",
    "drawing-invalid",
    "mermaid-frame",
    "mermaid-node",
    "project-panel",
    "project-panel-selection",
    "project-panel-menu",
    "project-panel-new-entry",
    "project-panel-entry-error",
    "file-language-offline",
    "file-language-highlighted",
    "file-pane-code",
    "file-pane-outline",
    "file-pane-search",
    "file-pane-markdown",
    "file-editor-overlap",
    "file-editor-markdown",
    "file-editor-read-only",
    "file-editor-deleted",
    "file-revision-menu",
    "file-revision-recorded",
    "changes-panel",
    "diff-folded",
    "file-editor-vim-search",
    "file-editor-vim-command",
    "file-pane-split",
    "file-pane-zoom",
    "highlight-menu",
    "highlight-note",
    "highlights-panel",
    "highlight-reveal",
    "highlights-keys",
    "add-project-menu",
    "add-project-header-menu",
    "add-project-header-search",
    "clone-project-modal",
    "clone-project-failed",
    "add-project-search",
    "attached-project",
    "context-menu",
    "model-selector",
    "model-selector-search",
    "model-selector-default",
    "effort-menu",
    "agent-mode-menu",
    "agent-options-menu",
    "land-menu",
    "land-thread",
    "land-result",
    "composer-vim-normal",
    "composer-vim-visual",
    "composer-vim-insert",
    "composer-vim-search",
    "transcript-rail",
    "transcript-rail-card",
    "subagents-sidebar",
    "subagent-thread",
    "subagents-list",
    "native-subagent-card",
    "native-subagent-tab",
    "native-subagent-thread",
    "native-subagent-running",
    "native-subagent-header-stop",
    "native-subagent-stopped",
    "comment-writing",
    "pending-comments-one",
    "comment-draft-restored",
    "pending-comments-three",
    "pending-comments-folded",
    "comment-only-turn",
    "comment-reply-streaming",
    "comment-sent",
    "command-palette",
    "command-palette-filtering",
    "command-palette-ask",
];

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
    let seeded = seed(dir.path(), &instance)?;
    let open = seeded.open;
    let tokio = tokio::runtime::Runtime::new()?;
    let server = tokio.block_on(TestServer::start());
    server.always(
        "GET",
        "/v1/models",
        Reply::json(200, json!({ "data": [model()], "has_more": false })),
    );
    server.reply(merge_call());
    sample_skill(dir.path())?;
    let (host, _subscriptions) = open_host(instance, dir.path(), &server, &tokio)?;

    let mut cx = VisualTestAppContext::with_asset_source(
        gpui_platform::current_platform(false),
        Arc::new(trama_app::Assets),
    );
    // The runtime answers from its own threads.
    cx.executor().allow_parking();
    cx.update(trama_app::init)?;
    let account = Arc::new(LocalAccount::named("Felipe Oliveira"));
    let window: WindowHandle<TramaWindow> = cx
        .open_offscreen_window(size(px(1180.), px(780.)), |window, cx| {
            cx.new(|cx| TramaWindow::new(Arc::clone(&host), account, window, cx))
        })?;
    wait(&mut cx, window, |window, cx| {
        window.sidebar().read(cx).loaded()
    })?;

    onboarding_screens(&mut cx, window, &host, &out)?;
    save(&mut cx, window, &out.join("empty-state.png"))?;
    user_menu_screen(&mut cx, window, &out)?;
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
    thread_screens(&mut cx, window, &out)?;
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
    image_screens(&mut cx, window, &out)?;
    edit_screen(&mut cx, window, &out)?;
    fork_screens(&mut cx, window, open, &out)?;

    let handle = attention_screens(&mut cx, window, &host, &tokio, &seeded, &out)?;
    no_project_screens(&mut cx, window, &seeded, &out)?;
    menu_screens(&mut cx, window, &seeded, &out)?;
    grouping_screens(&mut cx, window, &host, &tokio, &seeded, &out)?;
    tag_screens(&mut cx, window, &host, &tokio, &seeded, &out)?;
    inbox_screens(&mut cx, window, &host, &tokio, &server, &seeded, &out)?;
    new_thread_in_screens(&mut cx, window, &out)?;
    empty_draft_screens(&mut cx, window, &out)?;
    terminal_screens(&mut cx, window, &out)?;
    prefix_screens(&mut cx, window, &out)?;
    drawing_screens(&mut cx, window, &host, &tokio, &server, &seeded, &out)?;
    project_panel_screens(&mut cx, window, &host, &server, &seeded, &out)?;
    highlight_screens(&mut cx, window, &out)?;
    attached_project_screens(&mut cx, window, &host, &tokio, &seeded, dir.path(), &out)?;
    composer_bar_screens(&mut cx, window, &host, &seeded, &out)?;
    land_screens(&mut cx, window, &server, &seeded, &out)?;
    vim_screens(&mut cx, window, &out)?;
    rail_screen(&mut cx, window, &host, &seeded, &out)?;
    subagent_screens(&mut cx, window, &host, &seeded, &out)?;
    native_subagent_screens(&mut cx, window, &host, &tokio, &seeded, &out)?;
    agent_terminal_screens(&mut cx, window, &host, &tokio, &server, &out)?;
    comment_screens(&mut cx, window, &host, &tokio, &server, &seeded, &out)?;
    palette_screens(&mut cx, window, &server, &seeded, dir.path(), &out)?;
    revision_screens(&mut cx, window, &host, &tokio, &server, &seeded, &out)?;
    // Last: the subagent it leaves stopped and its parent's requests aside stay out of the way.
    native_subagent_control_screens(&mut cx, window, &host, &tokio, &server, &seeded, &out)?;
    drop(handle);
    print_screens(&out);
    Ok(())
}

/// The path of each screenshot taken, one per line.
fn print_screens(out: &Path) {
    for name in SCREENS {
        println!("{}", out.join(format!("{name}.png")).display());
    }
}

/// The onboarding "Choose your LLM provider" of the first opening (#214): the choices and the
/// Claude Agent's setup, then closed with "Set Up Later".
fn onboarding_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, window_cx, cx| {
        window.show_onboarding_on_first_open(window_cx, cx);
    })?;
    wait(cx, window, |window, _| window.onboarding_open())?;
    save(cx, window, &out.join("llm-onboarding.png"))?;
    let choose = |cx: &mut VisualTestAppContext, choice: Choice| {
        window.update(cx, |window, _, cx| {
            if let Some(onboarding) = window.onboarding().cloned() {
                onboarding.update(cx, |onboarding, cx| onboarding.choose(choice, cx));
            }
        })
    };
    choose(cx, Choice::ClaudeAgent)?;
    wait(cx, window, |window, cx| {
        window
            .onboarding()
            .is_some_and(|onboarding| matches!(onboarding.read(cx).step(), Step::ClaudeAgent(_)))
    })?;
    save(cx, window, &out.join("llm-onboarding-claude-agent.png"))?;
    window.update(cx, |window, _, cx| {
        if let Some(onboarding) = window.onboarding().cloned() {
            onboarding.update(
                cx,
                trama_app::llm_onboarding::LlmOnboarding::back_to_choices,
            );
        }
    })?;
    choose(cx, Choice::Later)?;
    wait(cx, window, |window, _| !window.onboarding_open())?;
    llm_providers_screens(cx, host, out)
}

/// Settings › LLM Providers (#228), as ⌘, opens it: the page, then the form of a custom provider
/// from the `LiteLLM` preset.
fn llm_providers_screens(
    cx: &mut VisualTestAppContext,
    host: &Arc<Host>,
    out: &Path,
) -> Result<()> {
    use trama_app::settings_window;
    cx.update(|cx| settings_window::open(host, cx));
    let started = Instant::now();
    let handle = loop {
        cx.run_until_parked();
        if let Some(handle) = cx.update(|cx| settings_window::current(cx)) {
            let page = handle.read_with(cx, |window, _| window.page().clone())?;
            if page.read_with(cx, |page, _| page.keys_loaded() && page.catalog_loaded()) {
                break handle;
            }
        }
        if started.elapsed() > PATIENCE {
            return Err("the settings window did not open in time".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let shot = |cx: &mut VisualTestAppContext, name: &str| -> Result<()> {
        handle.update(cx, |_, window, _| window.refresh())?;
        cx.run_until_parked();
        cx.capture_screenshot(handle.into())?
            .save(out.join(format!("{name}.png")))?;
        Ok(())
    };
    shot(cx, "llm-providers")?;
    let page = handle.read_with(cx, |window, _| window.page().clone())?;
    handle.update(cx, |_, window, cx| {
        page.update(cx, |page, cx| {
            page.open_custom_form(Some(trama_runtime::CustomPreset::LiteLlm), window, cx);
        });
    })?;
    shot(cx, "llm-providers-custom-provider")?;
    handle.update(cx, |_, window, _| window.remove_window())?;
    cx.run_until_parked();
    Ok(())
}

/// The account menu of the sidebar's footer (#167), open over the empty center.
fn user_menu_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let toggle = |cx: &mut VisualTestAppContext| {
        window.update(cx, |window, window_cx, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| sidebar.toggle_user_menu(window_cx, cx));
        })
    };
    toggle(cx)?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).user_menu_open()
    })?;
    save(cx, window, &out.join("user-menu.png"))?;
    toggle(cx)?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).user_menu_open()
    })?;
    Ok(())
}

/// The screenshots of the thread's context menu in the sidebar (#143).
fn menu_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    use trama_app::sidebar::MenuItem;
    let thread = seeded.open;
    let at = gpui::point(px(150.), px(250.));
    let sidebar = |cx: &mut VisualTestAppContext,
                   change: &dyn Fn(
        &mut trama_app::Sidebar,
        &mut gpui::Window,
        &mut gpui::Context<trama_app::Sidebar>,
    )|
     -> Result<()> {
        window.update(cx, |window, window_cx, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| change(sidebar, window_cx, cx));
        })?;
        Ok(())
    };
    sidebar(cx, &|sidebar, _, cx| {
        sidebar.open_thread_menu(thread, at, false, cx);
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).thread_menu_items().is_empty()
    })?;
    save(cx, window, &out.join("sidebar-thread-menu.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.choose(thread, MenuItem::CopyOptions, window, cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("sidebar-copy-options.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.choose(thread, MenuItem::Rename, window, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).renaming() == Some(thread)
    })?;
    save(cx, window, &out.join("sidebar-rename.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.cancel_rename(cx);
        sidebar.choose(thread, MenuItem::Pin, window, cx);
        sidebar.choose(seeded.waiting, MenuItem::Bookmark, window, cx);
    })?;
    wait(cx, window, |window, cx| {
        let data = window.sidebar().read(cx).data();
        data.thread(thread).is_some_and(|row| row.marks.pinned)
            && data
                .thread(seeded.waiting)
                .is_some_and(|row| row.marks.bookmarked)
    })?;
    save(cx, window, &out.join("sidebar-pinned.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.choose(thread, MenuItem::ViewDetails, window, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).details().is_some()
    })?;
    save(cx, window, &out.join("thread-details.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.dismiss_dialog(cx);
        sidebar.choose(seeded.without_project, MenuItem::Delete, window, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).dialog().is_some()
    })?;
    save(cx, window, &out.join("delete-confirmation.png"))?;
    sidebar(cx, &|sidebar, _, cx| {
        sidebar.dismiss_dialog(cx);
    })
}

/// The screenshots of the sidebar's groupings (#144): the filter menu, the "Unread" section, the
/// grouping by time with older threads, the limit per project with "Show more", the grouping by
/// state with an archived thread, and a thread dragged to the top of its project.
fn grouping_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    use trama_app::thread_list::{GroupBy, SortBy};
    let sidebar =
        |cx: &mut VisualTestAppContext,
         change: &dyn Fn(&mut trama_app::Sidebar, &mut gpui::Context<trama_app::Sidebar>)|
         -> Result<()> {
            window.update(cx, |window, _, cx| {
                window
                    .sidebar()
                    .update(cx, |sidebar, cx| change(sidebar, cx));
            })?;
            Ok(())
        };
    let older = older_threads(host, seeded)?;
    let runtime = host.runtime().clone();
    let waiting = seeded.waiting;
    tokio.block_on(async move { runtime.mark_thread_unread(waiting).await })?;
    sidebar(cx, &|sidebar, cx| sidebar.reload(cx))?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .thread(waiting)
            .is_some_and(|row| row.unread)
    })?;
    save(cx, window, &out.join("sidebar-unread.png"))?;
    sidebar(cx, &|sidebar, cx| sidebar.toggle_filter_menu(cx))?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).filter_menu_open()
    })?;
    save(cx, window, &out.join("sidebar-filter-menu.png"))?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.open_filter_submenu(Some(trama_app::sidebar::FilterSubmenu::SortBy), cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).filter_submenu().is_some()
    })?;
    save(cx, window, &out.join("sidebar-filter-submenu.png"))?;
    // The Subthreads submenu with "Merge", and the limit of children at 10 (#180).
    for (submenu, file) in [
        (
            trama_app::sidebar::FilterSubmenu::Subthreads,
            "sidebar-filter-subthreads.png",
        ),
        (
            trama_app::sidebar::FilterSubmenu::SubthreadsPerThread,
            "sidebar-filter-subthreads-per-thread.png",
        ),
    ] {
        sidebar(cx, &|sidebar, cx| {
            sidebar.open_filter_submenu(Some(submenu), cx);
        })?;
        wait(cx, window, |window, cx| {
            window.sidebar().read(cx).filter_submenu() == Some(submenu)
        })?;
        save(cx, window, &out.join(file))?;
    }
    sidebar(cx, &|sidebar, cx| {
        sidebar.toggle_filter_menu(cx);
        sidebar.set_group_by(GroupBy::Time, cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("sidebar-group-time.png"))?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.set_group_by(GroupBy::Project, cx);
        sidebar.set_threads_per_project(Some(5), cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("sidebar-show-more.png"))?;
    let runtime = host.runtime().clone();
    let archived = older[3];
    tokio.block_on(async move { runtime.archive_thread(archived).await })?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.set_threads_per_project(None, cx);
        sidebar.set_group_by(GroupBy::State, cx);
        sidebar.reload(cx);
    })?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .archived
            .iter()
            .any(|row| row.id == archived)
    })?;
    save(cx, window, &out.join("sidebar-group-state.png"))?;
    manual_order_screen(cx, window, &older, out)?;
    sidebar(cx, &|sidebar, cx| sidebar.set_sort_by(SortBy::Creation, cx))?;
    subthread_screens(cx, window, host, seeded, archived, out)
}

/// The screenshots of the tags (#145): three tags on two threads, as dots in their rows; the
/// thread's menu with the color shortcuts and "More Tags…" open; the tag manager and the editor
/// of a tag; "Show Tag Names"; and the grouping by tag.
fn tag_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    use trama_app::sidebar::MenuItem;
    use trama_app::thread_list::GroupBy;
    use trama_core::TagColor;
    let sidebar = |cx: &mut VisualTestAppContext,
                   change: &dyn Fn(
        &mut trama_app::Sidebar,
        &mut gpui::Window,
        &mut gpui::Context<trama_app::Sidebar>,
    )|
     -> Result<()> {
        window.update(cx, |window, window_cx, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| change(sidebar, window_cx, cx));
        })?;
        Ok(())
    };
    let runtime = host.runtime().clone();
    let (open, waiting, loose) = (seeded.open, seeded.waiting, seeded.without_project);
    let (parser, review) = tokio.block_on(async move {
        let parser = runtime.create_tag("Parser", TagColor::Orange).await?;
        let docs = runtime.create_tag("Docs", TagColor::Lime).await?;
        let review = runtime.create_tag("Review", TagColor::Purple).await?;
        runtime.set_thread_tag(open, parser.id, true).await?;
        runtime.set_thread_tag(open, review.id, true).await?;
        runtime.set_thread_tag(waiting, docs.id, true).await?;
        runtime.set_thread_tag(loose, parser.id, true).await?;
        Ok::<_, trama_runtime::RuntimeError>((parser.id, review.id))
    })?;
    sidebar(cx, &|sidebar, _, cx| {
        sidebar.dismiss_dialog(cx);
        sidebar.set_group_by(GroupBy::Project, cx);
        sidebar.reload(cx);
    })?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .thread(open)
            .is_some_and(|row| row.tags.len() == 2)
    })?;
    save(cx, window, &out.join("sidebar-tags.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.open_thread_menu(open, gpui::point(px(150.), px(120.)), false, cx);
        sidebar.choose(open, MenuItem::MoreTags, window, cx);
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).thread_menu_items().is_empty()
    })?;
    save(cx, window, &out.join("sidebar-tags-menu.png"))?;
    favorite_tags_screen(cx, window, host, open, [review, parser], out)?;
    sidebar(cx, &|sidebar, _, cx| sidebar.open_tag_manager(cx))?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).tag_manager_open()
    })?;
    save(cx, window, &out.join("sidebar-tag-manager.png"))?;
    sidebar(cx, &|sidebar, window, cx| {
        sidebar.edit_tag(Some(parser), window, cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("sidebar-tag-editor.png"))?;
    sidebar(cx, &|sidebar, _, cx| {
        sidebar.close_tag_manager(cx);
        sidebar.toggle_show_tag_names(cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).settings().list.show_tag_names
    })?;
    save(cx, window, &out.join("sidebar-tag-names.png"))?;
    sidebar(cx, &|sidebar, _, cx| {
        sidebar.toggle_show_tag_names(cx);
        sidebar.set_group_by(GroupBy::Tag, cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("sidebar-group-tag.png"))
}

/// The screenshot of the favorite tags (#158): the agent sets them, and the thread's menu shows
/// their dots, in the list's order, in place of the color shortcuts. The key goes away after it.
fn favorite_tags_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    thread: trama_core::ThreadId,
    tags: [trama_core::TagId; 2],
    out: &Path,
) -> Result<()> {
    let settings = host.runtime().instance().settings();
    let favorites = |list: Option<&[trama_core::TagId]>| {
        trama_runtime::edit_settings_file(&settings, |root| {
            let list_settings = root
                .entry("thread_list")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(object) = list_settings.as_object_mut() {
                match list {
                    Some(ids) => {
                        object.insert(
                            "favorite_tags".to_owned(),
                            ids.iter().map(ToString::to_string).collect(),
                        );
                    }
                    None => {
                        object.remove("favorite_tags");
                    }
                }
            }
        })
    };
    favorites(Some(&tags))?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.open_thread_menu(thread, gpui::point(px(150.), px(120.)), false, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .settings()
            .list
            .favorite_tags
            .is_some()
    })?;
    save(cx, window, &out.join("sidebar-favorite-tags-menu.png"))?;
    favorites(None)?;
    Ok(())
}

/// The screenshots of the child threads and the archive (L53): the limit of children under a
/// parent with its own "Show more", and the menu of an archived thread with "Unarchive".
fn subthread_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    seeded: &Seeded,
    archived: ThreadId,
    out: &Path,
) -> Result<()> {
    use trama_app::sidebar::Row;
    use trama_app::thread_list::GroupBy;
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let parent = seeded.open;
    for number in 101..107 {
        let version = db.thread(parent)?.mutation_version;
        let session = SessionId::new(format!("sample-review-{number}"));
        let child = db.child_thread(parent, &session, version)?;
        let version = db.thread(child.id)?.mutation_version;
        db.rename_thread(child.id, Some(&format!("Review PR #{number}")), version)?;
    }
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(GroupBy::Project, cx);
            sidebar.set_subthreads_per_thread(Some(5), cx);
            sidebar.reload(cx);
        });
    })?;
    let more =
        |window: &TramaWindow, cx: &gpui::App| {
            window.sidebar().read(cx).rows().iter().any(
                |row| matches!(row, Row::MoreChildren { parent: shown, .. } if *shown == parent),
            )
        };
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .all_threads()
            .filter(|row| row.parent == Some(parent))
            .count()
            > 5
    })?;
    if !window.read_with(cx, |window, cx| more(window, cx))? {
        window.update(cx, |window, _, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| sidebar.toggle_children(parent, cx));
        })?;
    }
    wait(cx, window, more)?;
    save(cx, window, &out.join("sidebar-show-more-children.png"))?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_subthreads_per_thread(None, cx);
            sidebar.set_group_by(GroupBy::State, cx);
            sidebar.open_thread_menu(archived, gpui::point(px(120.), px(735.)), false, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).thread_menu_items().is_empty()
    })?;
    save(cx, window, &out.join("sidebar-unarchive-menu.png"))
}

/// Threads in cortex created days and months ago, for the grouping by time and the limit per
/// project.
fn older_threads(host: &Arc<Host>, seeded: &Seeded) -> Result<Vec<ThreadId>> {
    let now = SystemClock.now().as_millis();
    let day = 24 * 60 * 60 * 1000;
    let mut older = Vec::new();
    for (days, title) in [
        (1, "Check the deploy of the gateway"),
        (3, "Plan the cache eviction"),
        (40, "Measure the cold start"),
        (400, "Draft the onboarding guide"),
        (12, "Trace the slow login"),
    ] {
        let clock = trama_core::FixedClock::at(Timestamp::from_millis(now - days * day));
        let mut db = Db::open(&host.runtime().instance().database(), clock)?;
        older.push(db.create_thread(seeded.cortex, Some(title))?.id);
    }
    Ok(older)
}

/// The screenshot of an older thread dragged to the top of its project.
fn manual_order_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    older: &[ThreadId],
    out: &Path,
) -> Result<()> {
    use trama_app::thread_list::{GroupBy, SortBy};
    let (first, dragged) = (older[0], older[2]);
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.set_group_by(GroupBy::Project, cx));
    })?;
    let block = window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .read(cx)
            .sections()
            .into_iter()
            .flat_map(|section| section.blocks)
            .find(|block| {
                block.project.is_some() && block.threads.iter().any(|node| node.row.id == first)
            })
            .map(|block| block.group)
    })?;
    let block = block.ok_or("the project of the older threads is listed")?;
    let top = window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .read(cx)
            .sections()
            .iter()
            .find_map(|section| {
                section
                    .blocks
                    .iter()
                    .find(|found| found.group == block)
                    .and_then(|found| found.threads.first().map(|node| node.row.id))
            })
    })?;
    let top = top.ok_or("the project has threads")?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.move_thread(dragged, top, &block, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).settings().list.sort_by == SortBy::Manual
    })?;
    save(cx, window, &out.join("sidebar-manual-order.png"))?;
    Ok(())
}

/// The screenshots of the images and the pasted text (L40): the pasted image folded under its
/// "image ⌄" label, and a large paste kept as an attachment, as its chip in the draft.
fn image_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.toggle_image("pasted-screenshot", window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).image_folded("pasted-screenshot"))
    })?;
    save(cx, window, &out.join("composer-image-folded.png"))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.toggle_image("pasted-screenshot", window_cx, cx);
                view.set_draft(ATTACHMENT_DRAFT, window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).draft_text(cx) == ATTACHMENT_DRAFT)
    })?;
    save(cx, window, &out.join("composer-attachment.png"))?;
    Ok(())
}

/// A draft with a large paste kept as an attachment (L40).
const ATTACHMENT_DRAFT: &str = "\
The build fails with this log:
[pasted-text.txt · 214 lines](attachment://paste-1)
What changed since yesterday?";

/// The screenshot of an earlier prompt edited in place (#141), with the reference's warning; the
/// edit is given up afterwards, so the thread reads as before.
fn edit_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft("", window_cx, cx);
                if let Some(end) = view
                    .document()
                    .prompts
                    .first()
                    .map(|prompt| prompt.range.end)
                {
                    view.move_caret_to(end, window_cx, cx);
                }
            });
        }
    })?;
    cx.simulate_keystrokes(window.into(), "space");
    cx.simulate_input(window.into(), "Also check the open pull requests.");
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).shows_edit_warning(cx))
    })?;
    save(cx, window, &out.join("edit-message.png"))?;
    cx.simulate_keystrokes(window.into(), "escape");
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).edited_message().is_none())
    })
}

/// The screenshots of the fork (#142): the send menu with "Send to Fork", the transcript's menu
/// with "Fork Thread" and "Start Review", and the fork made from the first turn, open below the
/// thread it came from, with the introduction of its isolated copy.
fn fork_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    origin: ThreadId,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft("Try it with a streaming parser instead.", window_cx, cx);
                view.toggle_send_menu(cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).can_send(cx))
    })?;
    save(cx, window, &out.join("send-to-fork-menu.png"))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.toggle_send_menu(cx);
                view.set_draft("", window_cx, cx);
                view.open_thread_menu(0, gpui::point(px(420.), px(96.)), cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).thread_menu_open())
    })?;
    save(cx, window, &out.join("thread-menu.png"))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.fork_selected(window_cx, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() != origin
                && store.loaded()
                && store.place().is_some()
                && view.shows_fork_introduction(cx)
        })
    })?;
    save(cx, window, &out.join("fork.png"))
}

/// The screenshots of what needs the person (#138): a turn whose merge tool asks the person, which
/// nobody reads, as a turn of another view, and the thread waiting for the usage limit. Returns
/// the turn's handle, to keep its request open until the end.
fn attention_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    out: &Path,
) -> Result<trama_runtime::TurnHandle> {
    // A turn whose merge tool asks the person; nobody reads it, as a turn of another view.
    let runtime = host.runtime().clone();
    let place = seeded.request_project.clone();
    let handle = tokio.block_on(host.spawn(async move {
        let checkout = runtime.open_workspace(place).await?.opened.checkout.id;
        runtime
            .start_thread(checkout, Prompt::text("Merge the settings fix"))
            .await
    }))??;
    let asking = handle.thread();
    wait(cx, window, |window, cx| {
        let sidebar = window.sidebar().read(cx);
        sidebar
            .data()
            .thread(asking)
            .is_some_and(|row| row.waiting_on.is_some())
    })?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(asking, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == asking && !store.requests().is_empty()
        })
    })?;
    save(cx, window, &out.join("request.png"))?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(seeded.waiting, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == seeded.waiting && store.usage_limit().is_some()
        })
    })?;
    save(cx, window, &out.join("usage-limit.png"))?;
    Ok(handle)
}

/// The screenshots of the thread without a project (#155): the "New Thread in" menu of the
/// "Threads" section, and the thread open, with no checkout in the bar.
fn no_project_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.select(seeded.without_project, cx);
            sidebar.toggle_new_thread_menu(trama_app::sidebar_settings::THREADS_GROUP, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).new_thread_menu_open()
            && window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == seeded.without_project
                    && store.loaded()
                    && store.place().is_some()
            })
    })?;
    save(cx, window, &out.join("new-thread-menu.png"))?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_new_thread_menu(trama_app::sidebar_settings::THREADS_GROUP, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).new_thread_menu_open()
    })?;
    save(cx, window, &out.join("no-project-thread.png"))?;
    Ok(())
}

/// The screenshots of "New Thread in" (#156): the menu of the "Projects" section with the
/// projects and "No Project", the project's context menu with "New Thread in…", and the empty
/// thread it opens in the project, whose bar shows the project's checkout. They come last: the new
/// thread would change the screens after them.
fn new_thread_in_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    use trama_app::thread_list::GroupBy;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(GroupBy::Project, cx);
            sidebar.toggle_new_thread_menu(trama_app::sidebar_settings::THREADS_GROUP, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).new_thread_menu_open()
    })?;
    save(cx, window, &out.join("new-thread-in-menu.png"))?;
    let cortex = window.update(cx, |window, _, cx| {
        let sidebar = window.sidebar().read(cx);
        sidebar
            .data()
            .projects
            .iter()
            .find(|project| project.name == "cortex")
            .map(|project| project.id)
    })?;
    let Some(cortex) = cortex else {
        return Err("the sample instance has no cortex project".into());
    };
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_new_thread_menu(trama_app::sidebar_settings::THREADS_GROUP, cx);
            sidebar.open_project_menu(cortex, gpui::point(px(120.), px(505.)), true, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        !window.sidebar().read(cx).new_thread_menu_open()
    })?;
    save(cx, window, &out.join("project-menu.png"))?;
    project_actions_screens(cx, window, cortex, out)?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.new_thread_in(cortex, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.open_thread_title() == Some("Untitled Thread")
            && window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.loaded() && store.place().is_some()
            })
    })?;
    save(cx, window, &out.join("new-thread-in-project.png"))?;
    // The "Work In" menu of the empty thread's checkout chip (#160).
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_work_in_menu(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).work_in_menu_open())
    })?;
    save(cx, window, &out.join("work-in-menu.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_work_in_menu(native, cx));
        }
    })?;
    Ok(())
}

/// The project row's "…" menu, as print 8 of 28/11, every project removed with "All projects
/// removed", "All Projects" in the filter menu's Projects submenu (#172), and the "…" of Pinned with "Unpin All" (#160).
fn project_actions_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    cortex: trama_core::WorkspaceId,
    out: &Path,
) -> Result<()> {
    use trama_app::sidebar::ListActions;
    let sidebar =
        |cx: &mut VisualTestAppContext,
         change: &dyn Fn(&mut trama_app::Sidebar, &mut gpui::Context<trama_app::Sidebar>)|
         -> Result<()> {
            window.update(cx, |window, _, cx| {
                window.sidebar().update(cx, change);
            })?;
            Ok(())
        };
    let width = window.update(cx, |window, _, cx| window.sidebar().read(cx).width())?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.open_project_menu(cortex, gpui::point(px(width - 60.), px(500.)), false, cx);
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("project-actions-menu.png"))?;
    let projects = window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .projects
            .iter()
            .map(|project| project.id)
            .collect::<Vec<_>>()
    })?;
    sidebar(cx, &|sidebar, cx| {
        for project in &projects {
            sidebar.remove_project(*project, cx);
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .contains(&trama_app::sidebar::Row::ProjectsRemoved)
    })?;
    save(cx, window, &out.join("projects-removed.png"))?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.toggle_filter_menu(cx);
        sidebar.open_filter_submenu(Some(trama_app::sidebar::FilterSubmenu::Projects), cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).filter_submenu().is_some()
    })?;
    save(cx, window, &out.join("filter-projects.png"))?;
    sidebar(cx, &|sidebar, cx| {
        sidebar.toggle_filter_menu(cx);
        sidebar.show_all_projects(cx);
        sidebar.open_list_actions(ListActions::Pinned, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).list_actions_open()
    })?;
    save(cx, window, &out.join("pinned-actions-menu.png"))?;
    sidebar(cx, &|sidebar, cx| sidebar.close_list_actions(cx))?;
    Ok(())
}

/// The draft of the empty thread (#166): the avatar beside its first line, and ⌘A selecting only
/// the draft, and the context breakdown before its first request, with Tool Definitions apart
/// (#181). The draft is emptied again for the screens that follow.
fn empty_draft_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    const TYPED: &str = "Plan the parser rewrite\nKeep the public API as it is";
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft(TYPED, window_cx, cx);
                view.focus_composer(window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).draft_text(cx) == TYPED)
    })?;
    save(cx, window, &out.join("empty-thread-draft.png"))?;
    first_line_caret_screen(cx, window, "empty-thread-caret-first-line", out)?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft(TYPED, window_cx, cx);
                view.focus_composer(window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).draft_text(cx) == TYPED)
    })?;
    cx.simulate_keystrokes(window.into(), "cmd-a");
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).selected_range(cx) == (0..TYPED.len()))
    })?;
    save(cx, window, &out.join("empty-thread-select-all.png"))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.set_draft("", window_cx, cx));
        }
    })?;
    empty_breakdown_screen(cx, window, out)
}

/// The open thread, then with a draft of one line.
fn thread_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    save(cx, window, &out.join("thread.png"))?;
    first_line_caret_screen(cx, window, "thread-caret-first-line", out)
}

/// A draft of one line, whose caret sits on the row of the avatar (#237): the caret shows right
/// after the text. The draft is emptied again for the screens that follow.
fn first_line_caret_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    name: &str,
    out: &Path,
) -> Result<()> {
    const ONE_LINE: &str = "Aqui";
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft(ONE_LINE, window_cx, cx);
                view.focus_composer(window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).draft_text(cx) == ONE_LINE)
    })?;
    save(cx, window, &out.join(format!("{name}.png")))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.set_draft("", window_cx, cx));
        }
    })?;
    Ok(())
}

/// The context breakdown of the empty thread, whose tool definitions are estimated before its
/// first request (#181). The menu closes again for the screens that follow.
fn empty_breakdown_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let toggle = |cx: &mut VisualTestAppContext| {
        window.update(cx, |window, _, cx| {
            if let Some(view) = window.thread_view() {
                view.update(cx, |view, cx| {
                    view.toggle_context_menu(cx);
                    view.toggle_context_breakdown(cx);
                });
            }
        })
    };
    window.update(cx, |window, _, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.store()
                    .update(cx, trama_app::ThreadStore::load_context);
            });
        }
    })?;
    toggle(cx)?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .store()
                .read(cx)
                .context_usage()
                .is_some_and(|usage| usage.breakdown.tool_definitions > 0)
        })
    })?;
    save(cx, window, &out.join("empty-thread-context-breakdown.png"))?;
    toggle(cx)?;
    Ok(())
}

/// The inline terminal (#146): a shell open in the empty thread's transcript, which ran what the
/// person typed, and then the same shell in the background, with the composer bar's "Background
/// Terminals" menu and the count in the sidebar.
fn terminal_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let inline = |window: &TramaWindow, cx: &gpui::App| {
        window.thread_view().and_then(|view| {
            view.read(cx)
                .terminals()
                .read(cx)
                .inline(cx)
                .first()
                .cloned()
        })
    };
    // The `@terminal:` picker, as print 28 (#174): the thread's project under "New Terminal".
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.set_draft("@terminal:", native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .picker_labels(cx)
                .is_some_and(|labels| labels.iter().any(|label| label == "cortex"))
        })
    })?;
    save(cx, window, &out.join("terminal-picker.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft("", native, cx);
                view.open_terminal(cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| inline(window, cx).is_some())?;
    let Some(terminal) = window.read_with(cx, |window, cx| inline(window, cx))? else {
        return Err("the inline terminal did not open".into());
    };
    window.update(cx, |_, _, cx| {
        terminal
            .read(cx)
            .write(b"mkdir -p src && touch Cargo.toml README.md src/main.rs\rls\recho \"Hello from $(basename \"$PWD\")\"\r");
    })?;
    wait(cx, window, |_, cx| {
        terminal
            .read(cx)
            .screen_text()
            .contains("Hello from cortex")
    })?;
    save(cx, window, &out.join("inline-terminal.png"))?;
    window.update(cx, |window, native, cx| {
        let id = terminal.read(cx).id();
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.terminals().update(cx, |terminals, cx| {
                    terminals.set_background(id, true, cx);
                });
                view.toggle_terminal_menu(native, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        inline(window, cx).is_none()
            && window
                .sidebar()
                .read(cx)
                .data()
                .all_threads()
                .any(|row| row.background_terminals == 1)
    })?;
    save(cx, window, &out.join("background-terminals-menu.png"))?;
    Ok(())
}

/// The agent's background commands (#175): a turn starts a dev server and the tests in the
/// background, the next turn tells the agent the tests exited, as "Received a terminal update"
/// unfolded in the transcript, with the sidebar's icon counting the dev server; then the composer
/// bar's menu with the dev server spawned by the agent.
fn agent_terminal_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    out: &Path,
) -> Result<()> {
    let Some(thread) = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })?
    else {
        return Err("no thread is open".into());
    };
    // The terminal of the person's screens above ends, with its menu, so the counts are the
    // agent's.
    host.runtime().stop_terminals(thread);
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                if view.terminal_menu_open() {
                    view.toggle_terminal_menu(native, cx);
                }
            });
        }
    })?;
    agent_terminal_turns(host, tokio, server, thread)?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .document()
                .text
                .contains("Received a terminal update")
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                let key = view
                    .document()
                    .blocks
                    .iter()
                    .find_map(|placed| match &placed.block {
                        trama_app::transcript::Block::Fold { key, label, .. }
                            if label.contains("terminal update") =>
                        {
                            Some(key.clone())
                        }
                        _ => None,
                    });
                if let Some(key) = key {
                    view.toggle_fold(&key, native, cx);
                }
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .document()
                .text
                .contains("Background terminal exited with code 0")
        }) && window
            .sidebar()
            .read(cx)
            .data()
            .all_threads()
            .any(|row| row.background_terminals == 1)
    })?;
    save(cx, window, &out.join("agent-background-terminal.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_terminal_menu(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).terminal_menu_open())
    })?;
    save(cx, window, &out.join("agent-background-terminals-menu.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_terminal_menu(native, cx));
        }
    })?;
    Ok(())
}

/// The two turns of the agent's background commands' screens (#175): the first starts a dev
/// server and the tests in the background, and the second, which the notice of the tests that
/// ended opens by itself (L86), tells the agent.
fn agent_terminal_turns(
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    thread: trama_core::ThreadId,
) -> Result<()> {
    let dev =
        r"printf 'VITE v5.4.2  ready in 312 ms\n  Local:   http://localhost:5173/\n'; sleep 3600";
    let tests = r"sleep 2; printf 'running 42 tests\ntest result: ok. 42 passed; 0 failed\n'";
    server.reply(background_calls(&[dev, tests]));
    server.reply(answer(
        "The dev server and the tests run in the background. I'll read the tests when they end.",
    ));
    server.reply(answer(
        "All 42 tests passed, and the dev server is up at http://localhost:5173/.",
    ));
    let prompt = |text: &'static str| -> Result<()> {
        let runtime = host.runtime().clone();
        let sent = tokio.block_on(host.spawn(async move {
            runtime
                .prompt_thread(
                    thread,
                    Prompt::text(text).with_model(trama_runtime::ModelSpec::new(
                        "anthropic",
                        "claude-opus-5-5",
                    )),
                )
                .await
        }))??;
        if let trama_runtime::Sent::Started(mut handle) = sent {
            tokio.block_on(async { while handle.next_event().await.is_some() {} });
        }
        Ok(())
    };
    prompt("Start the dev server and run the tests")?;
    let runtime = host.runtime().clone();
    let agent_terminals = move || -> Vec<trama_runtime::TerminalInfo> {
        runtime
            .terminals(thread)
            .into_iter()
            .filter(|info| info.agent.is_some())
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !agent_terminals().iter().any(|info| !info.running) {
        if Instant::now() > deadline {
            return Err("the agent's tests did not end".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // With the thread idle, the notice opens the turn that answers by itself (L86).
    let runtime = host.runtime().clone();
    while !tokio.block_on(host.spawn({
        let runtime = runtime.clone();
        async move {
            runtime.transcript(thread).await.is_ok_and(|transcript| {
                transcript.turns.len() >= 2
                    && transcript
                        .turns
                        .iter()
                        .all(|record| record.turn.state.is_final())
            })
        }
    }))? {
        if Instant::now() > deadline {
            return Err("the notice opened no turn".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The agent's calls of `terminal` that start each command in the background.
fn background_calls(commands: &[&str]) -> Reply {
    let message = json!({
        "id": "msg_1", "type": "message", "role": "assistant", "content": [],
        "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 12, "output_tokens": 1 },
    });
    let mut body = event(
        "message_start",
        &json!({ "type": "message_start", "message": message }),
    );
    for (index, command) in commands.iter().enumerate() {
        let tool = json!({ "type": "tool_use", "id": format!("toolu_bg{index}"),
                           "name": "terminal", "input": {} });
        let input = json!({ "command": command, "background": true }).to_string();
        body += &event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": index, "content_block": tool }),
        );
        body += &event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": index,
                     "delta": { "type": "input_json_delta", "partial_json": input } }),
        );
        body += &event(
            "content_block_stop",
            &json!({ "type": "content_block_stop", "index": index }),
        );
    }
    body += &event(
        "message_delta",
        &json!({ "type": "message_delta",
                 "delta": { "stop_reason": "tool_use", "stop_sequence": null },
                 "usage": { "output_tokens": 3 } }),
    );
    body += &event("message_stop", &json!({ "type": "message_stop" }));
    Reply::sse(body)
}

/// The command palette (#178), as the print of 28/11: empty over the open thread, with the recent
/// files, the quick actions and the recent threads; filtering commands, threads and files by a
/// typed text; and in the Ask mode, with the answer of the model and the command it names.
fn palette_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    server: &TestServer,
    seeded: &Seeded,
    dir: &Path,
    out: &Path,
) -> Result<()> {
    use trama_app::command_palette::{Ask, File, Row};
    let open = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(open, cx));
        // Opened before, as from the palette: the last first.
        for path in ["src/routes.rs", "Cargo.toml", "README.md"] {
            window.remember_recent_file(File {
                root: dir.join("cortex"),
                path: path.to_owned(),
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).store().read(cx).thread() == open)
    })?;
    window.update(cx, |window, native, cx| {
        window.toggle_command_palette(native, cx);
    })?;
    wait(cx, window, |window, _| window.command_palette().is_some())?;
    save(cx, window, &out.join("command-palette.png"))?;
    let palette = |cx: &mut VisualTestAppContext,
                   change: &dyn Fn(
        &mut trama_app::command_palette::CommandPalette,
        &mut gpui::Window,
        &mut gpui::Context<trama_app::command_palette::CommandPalette>,
    )| {
        window.update(cx, |window, native, cx| {
            if let Some(palette) = window.command_palette() {
                palette.update(cx, |palette, cx| change(palette, native, cx));
            }
        })
    };
    palette(cx, &|palette, native, cx| {
        palette.set_query("rout", native, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.command_palette().is_some_and(|palette| {
            palette
                .read(cx)
                .rows()
                .iter()
                .any(|row| matches!(row, Row::File(_)))
        })
    })?;
    save(cx, window, &out.join("command-palette-filtering.png"))?;
    server.reply(answer(
        "Use Add Project (⌘O) to add a folder as a project; its threads then show under it in the \
         sidebar.\nCOMMANDS: trama_app::OpenProject",
    ));
    palette(cx, &|palette, native, cx| {
        palette.toggle_ask(native, cx);
        palette.set_query("How do I add a folder?", native, cx);
        palette.confirm(cx);
    })?;
    wait(cx, window, |window, cx| {
        window
            .command_palette()
            .is_some_and(|palette| matches!(palette.read(cx).ask(), Some(Ask::Answered(_))))
    })?;
    save(cx, window, &out.join("command-palette-ask.png"))?;
    window.update(cx, |window, native, cx| {
        window.toggle_command_palette(native, cx);
    })?;
    Ok(())
}

/// A skill of the sample person and files of the sample project, for the pickers of the
/// composer (#147).
fn sample_skill(dir: &Path) -> Result<()> {
    let cortex = dir.join("cortex");
    std::fs::create_dir_all(cortex.join("src"))?;
    for file in ["src/main.rs", "src/routes.rs", "Cargo.toml", "README.md"] {
        std::fs::write(cortex.join(file), "")?;
    }
    // The folders of print 26 (#173), for the mentions filtered by a typed letter.
    for name in [
        "db", "mcp", "llm", "jev", "cli", "app", "acp", "sync", "hooks", "fuzzy", "remote",
        "runtime",
    ] {
        let tests = cortex.join(format!("crates/cortex-{name}/tests"));
        std::fs::create_dir_all(&tests)?;
        std::fs::write(tests.join("main.rs"), "")?;
    }
    let skill = dir.join("home/.agents/skills/release-notes");
    std::fs::create_dir_all(&skill)?;
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: release-notes\ndescription: Writes the release notes from the merged changes\n---\nWrite the release notes.\n",
    )?;
    Ok(())
}

/// The screenshots of the composer's prefixes (#147, #173): the `@` picker with its categories,
/// the mentions filtered by a typed letter, as print 26, and the `/` picker over the draft.
fn prefix_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let shows = |window: &TramaWindow, cx: &gpui::App, label: &str| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .picker_labels(cx)
                .is_some_and(|labels| labels.iter().any(|item| item == label))
        })
    };
    let draft = |cx: &mut VisualTestAppContext, text: &str| {
        window.update(cx, |window, native, cx| {
            if let Some(view) = window.thread_view() {
                view.update(cx, |view, cx| view.set_draft(text, native, cx));
            }
        })
    };
    // The terminals' menu of the screen before closes first.
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                if view.terminal_menu_open() {
                    view.toggle_terminal_menu(native, cx);
                }
            });
        }
    })?;
    draft(cx, "Check the entry point in @")?;
    wait(cx, window, |window, cx| {
        shows(window, cx, "Trama") && shows(window, cx, "Terminals")
    })?;
    save(cx, window, &out.join("mention-picker.png"))?;
    draft(cx, "@t")?;
    wait(cx, window, |window, cx| {
        shows(window, cx, "crates/cortex-db/tests/")
    })?;
    save(cx, window, &out.join("mention-typing.png"))?;
    draft(cx, "/")?;
    wait(cx, window, |window, cx| shows(window, cx, "/release-notes"))?;
    save(cx, window, &out.join("slash-picker.png"))?;
    // "Ask about using Trama" points to the built-in `trama-help` skill (L85).
    let help = format!(
        "{} How do I change the theme?",
        trama_runtime::documentation_mention()
    );
    draft(cx, &help)?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).draft_text(cx).contains("trama-help"))
    })?;
    save(cx, window, &out.join("mention-help-link.png"))?;
    draft(cx, "")?;
    Ok(())
}

/// The diagram of the drawing screens' answer.
const DIAGRAM: &str = "flowchart LR\n  Draft --> Review --> Merge\n  Review -->|changes| Draft";

/// The drawn blocks of the transcript (#148): an answer with a Mermaid diagram and a display
/// formula, the diagram under its "Source" tab, and an answer whose diagram and formula do not
/// draw, shown as code.
fn drawing_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.without_project;
    let prompt = |text: &'static str| -> Result<()> {
        let runtime = host.runtime().clone();
        let sent = tokio.block_on(host.spawn(async move {
            runtime
                .prompt_thread(
                    thread,
                    Prompt::text(text).with_model(trama_runtime::ModelSpec::new(
                        "anthropic",
                        "claude-opus-5-5",
                    )),
                )
                .await
        }))??;
        if let trama_runtime::Sent::Started(mut handle) = sent {
            tokio.block_on(async { while handle.next_event().await.is_some() {} });
        }
        Ok(())
    };
    let settled = |window: &TramaWindow, cx: &gpui::App, last: &str| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() == thread
                && store.loaded()
                && view.document().text.contains(last)
                && view.pending_drawings() == 0
        })
    };
    server.reply(answer(&format!(
        "The review loop:\n\n```mermaid\n{DIAGRAM}\n```\n\nAnd the share of the work each \
         review takes:\n\n$$\nr = \\frac{{1}}{{n}}\\sum_{{i=1}}^{{n}} \\frac{{t_i}}{{T}}\n$$\n\nBoth \
         stay in the transcript as source."
    )));
    prompt("Draw the review loop")?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| settled(window, cx, "as source."))?;
    save(cx, window, &out.join("drawing.png"))?;
    let show_source = |cx: &mut VisualTestAppContext, show: bool| {
        window.update(cx, |window, native, cx| {
            if let Some(view) = window.thread_view() {
                view.update(cx, |view, cx| {
                    view.show_drawing_source(DIAGRAM, show, native, cx);
                });
            }
        })
    };
    show_source(cx, true)?;
    wait(cx, window, |window, cx| settled(window, cx, "as source."))?;
    save(cx, window, &out.join("drawing-source.png"))?;
    show_source(cx, false)?;
    server.reply(answer(
        "This one does not draw:\n\n```mermaid\nflowchart LR\n  Draft -->\n```\n\n$$\n\\frac{1}{\n$$\n\nSo it stays code.",
    ));
    prompt("Draw a broken one")?;
    wait(cx, window, |window, cx| {
        settled(window, cx, "So it stays code.")
    })?;
    save(cx, window, &out.join("drawing-invalid.png"))?;
    server.reply(answer(&format!(
        "Mermaid diagram — flowchart TD with few nodes:\n\n```mermaid\n{FLOWCHART}\n```\n\nKeep \
         labels quoted."
    )));
    prompt("Draw the turn loop")?;
    wait(cx, window, |window, cx| {
        settled(window, cx, "labels quoted.")
    })?;
    // The caret on the diagram, with the frame at the top of the view (#176).
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                let text = view.transcript_text(cx);
                if let Some(fence) = text.rfind("```mermaid") {
                    view.select_transcript(fence..fence, native, cx);
                }
                view.editor().update(cx, |editor, cx| {
                    editor.request_autoscroll(editor::scroll::Autoscroll::top_relative(2.), cx);
                });
            });
        }
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("mermaid-frame.png"))?;
    // ↩ to its first node and ⇥ to the next.
    cx.simulate_keystrokes(window.into(), "enter tab");
    cx.run_until_parked();
    save(cx, window, &out.join("mermaid-node.png"))?;
    cx.simulate_keystrokes(window.into(), "escape");
    Ok(())
}

/// A flowchart like the one in the reference's print of 28/11 (#176).
const FLOWCHART: &str = "flowchart TD\n  P[\"prompt do usuário\"] --> Q[\"prompt_submit / queue                          (trama-db)\"]\n  Q --> O[\"owner: loop de turnos\"]\n  O --> T[\"provider_turn:                          prepara round\"]\n  T --> C[\"Compactor: jev / nativo / resumo\"]\n  T -->                          R[\"Round: stream + tool calls\"]\n  R --> L[\"trama-llm: SSE/WS por                          provider\"]\n  R --> B[\"tool_batch: ferramentas em paralelo\"]\n  B --> R\n                           R --> S[\"recorder: grava no SQLite\"]";

/// The screenshots of the right-side drawer (#199): the drawer with the Project panel, the file
/// tree of the checkout, and a file selected in it; then the file pane's (#200).
fn project_panel_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.store().read(cx).thread() == thread
                && view.document().text.contains(HIGHLIGHTED_FIRST)
                && view.store().read(cx).place().is_some()
        })
    })?;
    window.update(cx, |window, native, cx| {
        window.toggle_right_panel(trama_app::right_drawer::RightPanel::Project, native, cx);
    })?;
    wait(cx, window, |window, cx| {
        window.project_panel().read(cx).rows().len() > 1
    })?;
    save(cx, window, &out.join("project-panel.png"))?;
    window.update(cx, |window, _, cx| {
        window.project_panel().update(cx, |panel, cx| {
            if let Some(root) = panel.root().map(Path::to_path_buf) {
                panel.reveal(&root, Path::new("src/main.rs"), cx);
            }
        });
    })?;
    wait(cx, window, |window, cx| {
        let panel = window.project_panel().read(cx);
        panel.selected() == Some(Path::new("src/main.rs"))
            && panel.rows().iter().any(|row| row.label == "main.rs")
    })?;
    save(cx, window, &out.join("project-panel-selection.png"))?;
    project_panel_action_screens(cx, window, out)?;
    file_pane_screens(cx, window, host, server, out)
}

/// The actions of the tree (#203): the menu of a file, the field of a new file at the top of its
/// folder, and the reference's error under it for a name that is there.
fn project_panel_action_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    window.update(cx, |window, native, cx| {
        let right = f32::from(native.viewport_size().width);
        window.project_panel().update(cx, |panel, cx| {
            if let Some(index) = panel
                .rows()
                .iter()
                .position(|row| row.path == Path::new("src/main.rs"))
            {
                let at = gpui::point(px(right - 200.), px(140.));
                panel.deploy_context_menu(index, at, native, cx);
            }
        });
    })?;
    wait(cx, window, |window, cx| {
        window.project_panel().read(cx).context_menu().is_some()
    })?;
    save(cx, window, &out.join("project-panel-menu.png"))?;
    window.update(cx, |window, native, cx| {
        window.project_panel().update(cx, |panel, cx| {
            if let Some(menu) = panel.context_menu().cloned() {
                menu.update(cx, |menu, cx| menu.cancel(&menu::Cancel, native, cx));
            }
            panel.start_new(trama_app::project_entry::EntryKind::File, native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.project_panel().read(cx).editing().is_some()
    })?;
    cx.simulate_input(window.into(), "routes.rs");
    save(cx, window, &out.join("project-panel-new-entry.png"))?;
    cx.simulate_keystrokes(window.into(), "cmd-a backspace");
    cx.simulate_input(window.into(), "main.rs");
    cx.simulate_keystrokes(window.into(), "enter");
    wait(cx, window, |window, cx| {
        window.project_panel().read(cx).edit_error().is_some()
    })?;
    save(cx, window, &out.join("project-panel-entry-error.png"))?;
    cx.simulate_keystrokes(window.into(), "escape");
    wait(cx, window, |window, cx| {
        window.project_panel().read(cx).editing().is_none()
    })?;
    Ok(())
}

/// A source file and a guide for the file pane's screenshots (#200), in files the tree already
/// lists: the offscreen window does not run the tree's refresh timer.
const SAMPLE_SOURCE: &str = "use std::net::TcpListener;\n\n/// The port the server listens on.\nconst PORT: u16 = 8000;\n\nfn main() {\n    let listener = TcpListener::bind((\"127.0.0.1\", PORT)).expect(\"the port is free\");\n    for stream in listener.incoming() {\n        handle(stream);\n    }\n}\n\nfn handle(stream: std::io::Result<std::net::TcpStream>) {\n    if let Ok(stream) = stream {\n        println!(\"connection from {:?}\", stream.peer_addr());\n    }\n}\n";
const SAMPLE_GUIDE: &str = "# cortex\n\n## Repository Overview\n\nA small HTTP server with its routes in `src/routes.rs`.\n\n## Build & Run Commands\n\n```bash\ncargo run  # listens on port 8000\ncargo test\n```\n\n- Keep the routes small.\n- Write a test for each route.\n";

/// The screenshots of the file pane (#200): a source file open from the tree, colored, with the
/// symbol at the caret, its outline picker and its search, and a Markdown file rendered in a
/// second tab. The tabs close after, for the screens that follow.
fn file_pane_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    server: &TestServer,
    out: &Path,
) -> Result<()> {
    let root = window
        .read_with(cx, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .root()
                .map(Path::to_path_buf)
        })?
        .ok_or("the Project panel has no checkout")?;
    std::fs::write(root.join("src/main.rs"), SAMPLE_SOURCE)?;
    std::fs::write(root.join("README.md"), SAMPLE_GUIDE)?;
    let open = |cx: &mut VisualTestAppContext, path: &'static str| -> Result<()> {
        wait(cx, window, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .rows()
                .iter()
                .any(|row| row.path == Path::new(path))
        })?;
        window.update(cx, |window, _, cx| {
            window.project_panel().update(cx, |panel, cx| {
                if let Some(index) = panel
                    .rows()
                    .iter()
                    .position(|row| row.path == Path::new(path))
                {
                    panel.click(index, cx);
                }
            });
        })?;
        wait(cx, window, |window, cx| {
            window.file_pane().is_some_and(|pane| {
                pane.read(cx).active_tab().is_some_and(|tab| {
                    let tab = tab.read(cx);
                    tab.file().path == Path::new(path) && tab.message(cx).is_none()
                })
            })
        })
    };
    language_extension_screens(cx, window, host, server, &root, out, &open)?;
    open(cx, "src/main.rs")?;
    let tab = window
        .read_with(cx, |window, cx| {
            window
                .file_pane()
                .and_then(|pane| pane.read(cx).active_tab().cloned())
        })?
        .ok_or("the file did not open")?;
    wait(cx, window, |_, cx| {
        tab.read(cx).outline_items(cx).len() == 3
    })?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.go_to_row(7, native, cx));
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-pane-code.png"))?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.toggle_outline(native, cx));
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-pane-outline.png"))?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| {
            tab.toggle_outline(native, cx);
            tab.set_query("stream", native, cx);
        });
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-pane-search.png"))?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.dismiss_search(native, cx));
    })?;
    open(cx, "README.md")?;
    save(cx, window, &out.join("file-pane-markdown.png"))?;
    editor_screens(cx, window, &root, out, &open)?;
    split_screens(cx, window, out)
}

/// The manifest of the TOML extension of the screenshots (#225).
const SAMPLE_CARGO: &str = "[package]\nname = \"cortex\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n# The HTTP server and its routes.\n[dependencies]\nhyper = \"1\"\ntokio = { version = \"1\", features = [\"full\"] }\n";

/// A gzipped tar of the fake TOML extension the screenshots serve: a language for `.toml` files.
/// The real extension brings TOML's WebAssembly grammar; the screenshots have no internet, so
/// the fake one parses with the app's own Bash grammar and colors its strings, numbers and
/// comments.
fn toml_extension() -> Result<Vec<u8>> {
    use std::io::Write as _;
    let mut builder = tar::Builder::new(Vec::new());
    let files = [
        (
            "extension.toml",
            "id = \"toml\"\nname = \"TOML\"\nversion = \"1.1.0\"\n",
        ),
        (
            "languages/toml/config.toml",
            "name = \"TOML\"\ngrammar = \"bash\"\npath_suffixes = [\"toml\"]\n",
        ),
        (
            "languages/toml/highlights.scm",
            "(comment) @comment\n[(string) (raw_string)] @string\n(number) @number\n(word) @property\n",
        ),
    ];
    for (name, contents) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, contents.as_bytes())?;
    }
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&builder.into_inner()?)?;
    Ok(gzip.finish()?)
}

/// A language the app does not bring (#225): `Cargo.toml` opens plain with the warning while the
/// extensions API cannot be reached, and colored once the extension downloads.
fn language_extension_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    server: &TestServer,
    root: &Path,
    out: &Path,
    open: &dyn Fn(&mut VisualTestAppContext, &'static str) -> Result<()>,
) -> Result<()> {
    let settings = host.runtime().instance().settings();
    let kept = std::fs::read_to_string(&settings).ok();
    let api = |url: &str| -> Result<()> {
        let mut value: serde_json::Value = kept
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_else(|| serde_json::json!({}));
        value["file_pane"]["language_extensions_url"] = url.into();
        std::fs::write(&settings, value.to_string())?;
        Ok(())
    };
    std::fs::write(root.join("Cargo.toml"), SAMPLE_CARGO)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let closed = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    drop(listener);
    api(&closed)?;
    open(cx, "Cargo.toml")?;
    wait(cx, window, |window, cx| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab())
            .is_some_and(|tab| tab.read(cx).language_install_error().is_some())
    })?;
    save(cx, window, &out.join("file-language-offline.png"))?;

    let mut reply = Reply::text(200, "");
    reply.body = vec![Piece::Bytes(toml_extension()?)];
    server.always("GET", "/extensions/toml/download", reply);
    api(&server.base_url())?;
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| pane.close_all(native, cx));
        }
    })?;
    cx.run_until_parked();
    open(cx, "Cargo.toml")?;
    wait(cx, window, |window, cx| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab())
            .is_some_and(|tab| {
                tab.read(cx).language_name(cx).as_deref() == Some("TOML")
                    && !tab.read(cx).highlighted(cx).is_empty()
            })
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-language-highlighted.png"))?;
    match kept {
        Some(kept) => std::fs::write(&settings, kept)?,
        None => std::fs::remove_file(&settings)?,
    }
    Ok(())
}

/// The file editor (#202): an edit the disk changed under it, with "Restore my edit"; the
/// Markdown rendered around the line being edited; a read-only file; and a deleted file.
/// The guide goes back as it was after.
fn editor_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    root: &Path,
    out: &Path,
    open: &dyn Fn(&mut VisualTestAppContext, &'static str) -> Result<()>,
) -> Result<()> {
    let tab = window
        .read_with(cx, |window, cx| {
            window
                .file_pane()
                .and_then(|pane| pane.read(cx).active_tab().cloned())
        })?
        .ok_or("the guide did not open")?;
    // The agent renames the title while the person types in it.
    std::fs::write(
        root.join("README.md"),
        SAMPLE_GUIDE.replace("# cortex", "# cortex server"),
    )?;
    cx.simulate_input(window.into(), "The ");
    wait(cx, window, |_, cx| tab.read(cx).overlapped(cx))?;
    save(cx, window, &out.join("file-editor-overlap.png"))?;
    window.update(cx, |_, _, cx| {
        tab.update(cx, |tab, cx| tab.dismiss_overlap(cx));
    })?;
    std::fs::write(root.join("README.md"), SAMPLE_GUIDE)?;
    wait(cx, window, |_, cx| {
        tab.read(cx).text(cx).as_deref() == Some(SAMPLE_GUIDE)
    })?;
    // From the first line, whatever line the caret was on, to "- Write a test": the code
    // block drawn in place of its lines takes one row less than they do.
    cx.simulate_keystrokes(window.into(), &["up"; 20].join(" "));
    cx.simulate_keystrokes(window.into(), &["down"; 15].join(" "));
    cx.simulate_keystrokes(window.into(), "tab");
    wait(cx, window, |_, cx| {
        tab.read(cx)
            .text(cx)
            .is_some_and(|text| text.contains("\n  - Write a test"))
    })?;
    save(cx, window, &out.join("file-editor-markdown.png"))?;
    cx.simulate_keystrokes(window.into(), "shift-tab");
    wait(cx, window, |_, cx| {
        tab.read(cx).text(cx).as_deref() == Some(SAMPLE_GUIDE)
    })?;
    let manifest = root.join("Cargo.toml");
    let permissions = std::fs::metadata(&manifest)?.permissions();
    std::fs::set_permissions(
        &manifest,
        std::os::unix::fs::PermissionsExt::from_mode(0o444),
    )?;
    open(cx, "Cargo.toml")?;
    save(cx, window, &out.join("file-editor-read-only.png"))?;
    std::fs::set_permissions(&manifest, permissions)?;
    deleted_editor_screen(cx, window, root, out)?;
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| {
                if let Some(index) = pane.active_index() {
                    pane.close(index, native, cx);
                }
            });
        }
    })?;
    file_vim_screens(cx, window, out, open)
}

/// The Vim mode of the file editor (#204): the search of `/` in the file's search bar, and the
/// command line of `:`. The guide is the active tab again after.
fn file_vim_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
    open: &dyn Fn(&mut VisualTestAppContext, &'static str) -> Result<()>,
) -> Result<()> {
    cx.update(|cx| trama_app::set_vim_mode(true, cx))?;
    open(cx, "src/main.rs")?;
    let tab = window
        .read_with(cx, |window, cx| {
            window
                .file_pane()
                .and_then(|pane| pane.read(cx).active_tab().cloned())
        })?
        .ok_or("the source did not open")?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.go_to_row(0, native, cx));
    })?;
    cx.simulate_keystrokes(window.into(), "/");
    cx.simulate_input(window.into(), "stream");
    wait(cx, window, |_, cx| {
        tab.read(cx)
            .search_matches()
            .is_some_and(|(matches, _)| !matches.is_empty())
    })?;
    save(cx, window, &out.join("file-editor-vim-search.png"))?;
    cx.simulate_keystrokes(window.into(), "enter :");
    cx.simulate_input(window.into(), "wq");
    wait(cx, window, |_, cx| tab.read(cx).vim_command_open())?;
    save(cx, window, &out.join("file-editor-vim-command.png"))?;
    cx.simulate_keystrokes(window.into(), "escape");
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.dismiss_search(native, cx));
    })?;
    cx.update(|cx| trama_app::set_vim_mode(false, cx))?;
    open(cx, "README.md")
}

/// The attribution highlights (#209): the source with the lines the open thread wrote and the
/// line the person wrote in the editor colored apart, then the popover of the thread's line. The
/// line authors are recorded straight in the database, as a turn and a save would. The tab closes
/// after.
fn attribution_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let root = window
        .read_with(cx, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .root()
                .map(Path::to_path_buf)
        })?
        .ok_or("the thread has no checkout")?;
    let path = root.join("src/main.rs").canonicalize()?;
    let text = std::fs::read_to_string(&path)?;
    let by_thread = text.replacen(
        "    for stream in listener.incoming() {\n        handle(stream);\n    }\n",
        "",
        1,
    );
    let by_person = text.replacen("8000", "80", 1);
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let thread = trama_db::LineAuthor::Thread {
        thread: seeded.open,
        turn: None,
    };
    db.record_line_write(&path, Some(&by_thread), &text, thread)?;
    db.record_line_write(&path, Some(&by_person), &text, trama_db::LineAuthor::Person)?;
    drop(db);

    let file = FileRef::local(root, "src/main.rs".into());
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| pane.open(file, None, native, cx));
        }
    })?;
    let opened = |window: &TramaWindow, cx: &gpui::App| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab().cloned())
            .filter(|tab| {
                tab.read(cx).file().path == Path::new("src/main.rs")
                    && tab.read(cx).attribution_available()
            })
    };
    wait(cx, window, |window, cx| opened(window, cx).is_some())?;
    let tab = window
        .read_with(cx, |window, cx| opened(window, cx))?
        .ok_or("the source did not open")?;
    window.update(cx, |_, _, cx| {
        tab.update(
            cx,
            trama_app::file_tab::FileTab::toggle_attribution_highlights,
        );
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-attribution.png"))?;

    // The pointer rests on the first line the thread wrote.
    let editor = window
        .read_with(cx, |_, cx| tab.read(cx).editor().cloned())?
        .ok_or("the source has no editor")?;
    let at = window.update(cx, |_, native, cx| {
        editor.update(cx, |editor, cx| {
            let snapshot = editor.snapshot(native, cx);
            let row = editor::DisplayPoint::new(editor::display_map::DisplayRow(7), 0);
            let line = editor.display_to_pixel_point(row, &snapshot, native, cx);
            let bounds = editor.last_bounds().copied();
            line.zip(bounds).map(|(line, bounds)| {
                gpui::point(bounds.left() + px(120.), bounds.top() + line.y + px(6.))
            })
        })
    })?;
    let at = at.ok_or("the line is not shown")?;
    cx.simulate_mouse_move(window.into(), at, None, gpui::Modifiers::none());
    cx.advance_clock(trama_app::file_tab::ATTRIBUTION_HOVER_DELAY);
    cx.run_until_parked();
    save(cx, window, &out.join("file-attribution-hover.png"))?;

    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| {
                while let Some(index) = pane.active_index() {
                    pane.close(index, native, cx);
                }
            });
        }
    })?;
    cx.simulate_mouse_move(
        window.into(),
        gpui::point(px(0.), px(0.)),
        None,
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    Ok(())
}

/// The revision of a file (#205): after a turn of the open thread, the person changes the source,
/// and the revision menu offers the "Recorded version", which opens read only in a tab of its own
/// with its age and "View Latest". The tabs close after.
fn revision_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.place().is_some()
        })
    })?;
    let root = window
        .read_with(cx, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .root()
                .map(Path::to_path_buf)
        })?
        .ok_or("the Project panel has no checkout")?;
    std::fs::write(root.join("src/main.rs"), SAMPLE_SOURCE)?;
    server.reply(answer("The routes stay as they are."));
    let runtime = host.runtime().clone();
    let sent = tokio.block_on(host.spawn(async move {
        runtime
            .prompt_thread(thread, Prompt::text("Check the routes"))
            .await
    }))??;
    if let trama_runtime::Sent::Started(mut handle) = sent {
        tokio.block_on(async { while handle.next_event().await.is_some() {} });
    }
    let file = FileRef::local(root.clone(), "src/main.rs".into());
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| pane.open(file, None, native, cx));
        }
    })?;
    let latest = |window: &TramaWindow, cx: &gpui::App| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab().cloned())
            .filter(|tab| tab.read(cx).file().path == Path::new("src/main.rs"))
    };
    wait(cx, window, |window, cx| {
        latest(window, cx).is_some_and(|tab| tab.read(cx).recorded().is_some())
    })?;
    let tab = window
        .read_with(cx, |window, cx| latest(window, cx))?
        .ok_or("the source did not open")?;
    let edited = SAMPLE_SOURCE.replacen("fn main", "/// Serves the routes.\nfn main", 1);
    std::fs::write(root.join("src/main.rs"), &edited)?;
    wait(cx, window, |_, cx| {
        tab.read(cx).text(cx).as_deref() == Some(edited.as_str())
    })?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.toggle_revision_menu(native, cx));
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-revision-menu.png"))?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| tab.toggle_revision_menu(native, cx));
        tab.update(cx, |tab, cx| tab.view_recorded(native, cx));
    })?;
    wait(cx, window, |window, cx| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab().cloned())
            .is_some_and(|tab| {
                tab.read(cx).is_recorded()
                    && tab.read(cx).text(cx).as_deref() == Some(SAMPLE_SOURCE)
            })
    })?;
    save(cx, window, &out.join("file-revision-recorded.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| {
                while let Some(index) = pane.active_index() {
                    pane.close(index, native, cx);
                }
            });
        }
    })?;
    std::fs::write(root.join("src/main.rs"), SAMPLE_SOURCE)?;
    changes_screens(cx, window, seeded, out)?;
    attribution_screens(cx, window, host, seeded, out)
}

/// Runs git in the checkout for a scene, with an identity of its own.
fn scene_git(dir: &Path, args: &[&str]) -> Result<()> {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?} failed").into())
    }
}

/// The Changes panel and the review diff (#206): the open thread's checkout against its last
/// commit, with an edited source and a new file, the panel's tree with the counts and the
/// unified diff beside it, then the diff with its first file folded. The checkout goes back after.
/// The seen marks and the Last Turn base of the diff (#207).
fn review_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    tab: &gpui::Entity<trama_app::diff_tab::DiffTab>,
    out: &Path,
) -> Result<()> {
    // The second file marked as seen (#207): its box checked, folded, and "1 of 2 files seen".
    window.update(cx, |_, _, cx| {
        tab.update(cx, |tab, cx| {
            tab.toggle_fold(0, cx);
            tab.toggle_seen(1, cx);
        });
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("diff-seen.png"))?;
    // Since Last Turn: the scene's edits came after the thread's last turn.
    window.update(cx, |_, _, cx| {
        tab.update(cx, |tab, cx| {
            tab.toggle_seen(1, cx);
            tab.set_base(trama_runtime::DiffBase::LastTurn, cx);
        });
    })?;
    wait(cx, window, |_, cx| {
        tab.read(cx)
            .changes()
            .read(cx)
            .diff()
            .is_some_and(|diff| !diff.projects.is_empty())
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("diff-last-turn.png"))?;
    Ok(())
}

/// The comments on the diff and on a file (#208): two lines of the diff with a comment being
/// written under them, then a comment on a file's line with its card in the file and the stack
/// above the composer, the comment button in "Comment Mode On" and its options. The comments go
/// away after, and the diff's first file folds again.
fn file_comment_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    tab: &gpui::Entity<trama_app::diff_tab::DiffTab>,
    root: &Path,
    out: &Path,
) -> Result<()> {
    let view = window
        .read_with(cx, |window, _| window.thread_view().cloned())?
        .ok_or("the thread has no view")?;
    window.update(cx, |_, native, cx| {
        tab.update(cx, |tab, cx| {
            tab.toggle_fold(0, cx);
            let first = tab
                .rows()
                .iter()
                .position(|row| matches!(row, trama_app::diff_tab::DiffRow::Line { file: 0, .. }))
                .unwrap_or_default();
            tab.move_to_row(first + 2, cx);
            tab.select_by(true, cx);
            tab.add_comment(native, cx);
        });
        view.update(cx, |view, cx| {
            view.set_comment_text("Should this doc comment say which routes?", native, cx);
        });
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("diff-comment.png"))?;

    let file = FileRef::local(root.to_path_buf(), "src/main.rs".into());
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| pane.open(file, None, native, cx));
        }
    })?;
    let opened = |window: &TramaWindow, cx: &gpui::App| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).active_tab().cloned())
            .filter(|tab| {
                tab.read(cx).file().path == Path::new("src/main.rs")
                    && tab.read(cx).text(cx).is_some()
            })
    };
    wait(cx, window, |window, cx| opened(window, cx).is_some())?;
    let file_tab = window
        .read_with(cx, |window, cx| opened(window, cx))?
        .ok_or("the source did not open")?;
    window.update(cx, |_, native, cx| {
        file_tab.update(cx, |tab, cx| {
            let text = tab.text(cx).unwrap_or_default();
            let start = text.find("fn main").unwrap_or_default();
            tab.select_text(start..start + "fn main".len(), native, cx);
            tab.add_comment("", native, cx);
        });
        view.update(cx, |view, cx| {
            view.set_comment_text("Can main take the port from the settings?", native, cx);
        });
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-comment.png"))?;
    window.update(cx, |_, native, cx| {
        file_tab.update(cx, trama_app::file_tab::FileTab::toggle_comment_mode);
        let at = gpui::point(px(900.), px(80.));
        file_tab.update(cx, |tab, cx| tab.deploy_comment_options(at, native, cx));
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-comment-options.png"))?;

    window.update(cx, |window, native, cx| {
        file_tab.update(cx, trama_app::file_tab::FileTab::toggle_comment_mode);
        while view.read(cx).composing_comment() {
            view.update(cx, |view, cx| view.cancel_comment(native, cx));
        }
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| {
                if let Some(index) = pane.active_index() {
                    pane.close(index, native, cx);
                }
            });
        }
        tab.update(cx, |tab, cx| tab.toggle_fold(0, cx));
    })?;
    cx.run_until_parked();
    Ok(())
}

fn changes_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.place().is_some()
        })
    })?;
    let root = window
        .read_with(cx, |window, cx| {
            window
                .project_panel()
                .read(cx)
                .root()
                .map(Path::to_path_buf)
        })?
        .ok_or("the thread has no checkout")?;
    // The checkout's files as the last commit, so the diff shows only the scene's edits; the
    // checkout's own commit comes back after.
    let made_repository = !root.join(".git").exists();
    if made_repository {
        scene_git(&root, &["init", "-q", "-b", "main"])?;
    }
    let head = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .current_dir(&root)
        .output()?;
    let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    scene_git(&root, &["add", "-A"])?;
    scene_git(&root, &["commit", "-q", "--allow-empty", "-m", "Scene"])?;
    let source = std::fs::read_to_string(root.join("src/main.rs"))?;
    let edited = source.replacen("fn main", "/// Serves the routes.\nfn main", 1);
    std::fs::write(root.join("src/main.rs"), &edited)?;
    std::fs::write(
        root.join("src/routes.rs"),
        "pub fn routes() -> Vec<&'static str> {\n    vec![\"/\", \"/health\"]\n}\n",
    )?;
    window.update(cx, |window, native, cx| {
        window.toggle_right_panel(trama_app::right_drawer::RightPanel::Changes, native, cx);
    })?;
    let diff = |window: &TramaWindow, cx: &gpui::App| {
        window
            .file_pane()
            .and_then(|pane| pane.read(cx).diff_tab().cloned())
    };
    wait(cx, window, |window, cx| diff(window, cx).is_some())?;
    window.update(cx, |window, _, cx| {
        if let Some(tab) = diff(window, cx) {
            tab.update(cx, |tab, cx| {
                tab.set_base(trama_runtime::DiffBase::LastCommit, cx);
            });
        }
    })?;
    // The thread has the attached project of an earlier scene too, under its own name.
    wait(cx, window, |window, cx| {
        diff(window, cx).is_some_and(|tab| tab.read(cx).files().len() == 2)
            && window
                .changes_panel()
                .read(cx)
                .rows()
                .iter()
                .any(|row| row.label == "routes.rs")
    })?;
    save(cx, window, &out.join("changes-panel.png"))?;
    let tab = window
        .read_with(cx, |window, cx| diff(window, cx))?
        .ok_or("the diff did not open")?;
    window.update(cx, |_, _, cx| {
        tab.update(cx, |tab, cx| tab.toggle_fold(0, cx));
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("diff-folded.png"))?;
    file_comment_screens(cx, window, &tab, &root, out)?;
    review_screens(cx, window, &tab, out)?;
    window.update(cx, |window, native, cx| {
        window.toggle_right_panel(trama_app::right_drawer::RightPanel::Changes, native, cx);
        if let Some(pane) = window.file_pane().cloned() {
            pane.update(cx, |pane, cx| {
                while let Some(index) = pane.active_index() {
                    pane.close(index, native, cx);
                }
            });
        }
    })?;
    std::fs::write(root.join("src/main.rs"), source)?;
    std::fs::remove_file(root.join("src/routes.rs"))?;
    if made_repository {
        std::fs::remove_dir_all(root.join(".git"))?;
    } else if !head.is_empty() {
        scene_git(&root, &["reset", "-q", &head])?;
    }
    Ok(())
}

/// A deleted file that keeps its last contents and shows the refusal of an edit (L160).
fn deleted_editor_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    root: &Path,
    out: &Path,
) -> Result<()> {
    let notes = root.join("NOTES.md");
    std::fs::write(&notes, "# Notes\n\nThe routes stay small.\n")?;
    let pane = window
        .read_with(cx, |window, _| window.file_pane().cloned())?
        .ok_or("the thread has no file pane")?;
    window.update(cx, |_, native, cx| {
        let file = FileRef::local(root.to_path_buf(), "NOTES.md".into());
        pane.update(cx, |pane, cx| pane.open(file, None, native, cx));
    })?;
    wait(cx, window, |_, cx| {
        pane.read(cx).active_tab().is_some_and(|tab| {
            tab.read(cx).file().path == Path::new("NOTES.md") && tab.read(cx).text(cx).is_some()
        })
    })?;
    let tab = window
        .read_with(cx, |_, cx| pane.read(cx).active_tab().cloned())?
        .ok_or("the notes did not open")?;
    std::fs::remove_file(&notes)?;
    wait(cx, window, |_, cx| tab.read(cx).deleted(cx))?;
    cx.simulate_input(window.into(), "x");
    wait(cx, window, |_, cx| tab.read(cx).edit_refused(cx))?;
    save(cx, window, &out.join("file-editor-deleted.png"))?;
    window.update(cx, |_, native, cx| {
        pane.update(cx, |pane, cx| {
            if let Some(index) = pane.active_index() {
                pane.close(index, native, cx);
            }
        });
    })?;
    Ok(())
}

/// The splits and the zoom of the file pane (#201): the guide split to the right and the source
/// split below it, then the pane zoomed over the thread. All the tabs close after.
fn split_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let pane = window
        .read_with(cx, |window, _| window.file_pane().cloned())?
        .ok_or("the thread has no file pane")?;
    window.update(cx, |_, native, cx| {
        pane.update(cx, |pane, cx| {
            pane.split(Direction::Right, native, cx);
            let first = pane.leaves()[0];
            pane.activate_in(first, 0, native, cx);
            pane.split(Direction::Down, native, cx);
        });
    })?;
    wait(cx, window, |_, cx| {
        let pane = pane.read(cx);
        pane.leaves().len() == 3
            && pane.leaves().iter().all(|leaf| {
                pane.leaf_active_tab(*leaf)
                    .is_some_and(|tab| tab.read(cx).message(cx).is_none())
            })
    })?;
    save(cx, window, &out.join("file-pane-split.png"))?;
    window.update(cx, |_, _, cx| {
        pane.update(cx, FilePane::toggle_zoom);
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("file-pane-zoom.png"))?;
    window.update(cx, |_, native, cx| {
        pane.update(cx, |pane, cx| {
            pane.toggle_zoom(cx);
            while !pane.is_empty() {
                pane.close_all(native, cx);
            }
        });
    })?;
    cx.run_until_parked();
    Ok(())
}

/// The screenshots of the Destaques (#149), with the drawer on the Project panel: the
/// transcript's menu over a selection, the note of a new highlight, the Highlights panel with the
/// thread's highlights tinted in the transcript, and a highlight the panel jumped to.
fn highlight_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let select = |cx: &mut VisualTestAppContext, excerpt: &str, menu: bool| {
        window.update(cx, |window, native, cx| {
            if let Some(view) = window.thread_view() {
                view.update(cx, |view, cx| {
                    let Some(start) = view.document().text.find(excerpt) else {
                        return;
                    };
                    view.select_transcript(start..start + excerpt.len(), native, cx);
                    if menu {
                        view.open_thread_menu(start, gpui::point(px(520.), px(260.)), cx);
                    }
                });
            }
        })
    };
    select(cx, HIGHLIGHTED_FIRST, true)?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).thread_menu_highlights())
    })?;
    save(cx, window, &out.join("highlight-menu.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.highlight_selection(native, cx));
        }
    })?;
    // The Highlights panel opens once the thread has a highlight (L152).
    wait(cx, window, |window, cx| {
        window.highlights_panel().read(cx).highlights(cx).len() == 1
    })?;
    window.update(cx, |window, native, cx| {
        window.toggle_right_panel(trama_app::right_drawer::RightPanel::Highlights, native, cx);
    })?;
    select(cx, HIGHLIGHTED_SECOND, true)?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.highlight_selection_with_note(native, cx);
            });
        }
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_highlight_note("Check the open PRs before the phases", native, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).asks_highlight_note())
    })?;
    save(cx, window, &out.join("highlight-note.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.confirm_highlight_note(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window.highlights_panel().read(cx).highlights(cx).len() == 2
    })?;
    save(cx, window, &out.join("highlights-panel.png"))?;
    window.update(cx, |window, native, cx| {
        let last = window
            .highlights_panel()
            .read(cx)
            .highlights(cx)
            .last()
            .map(|highlight| highlight.id);
        if let Some(highlight) = last {
            window
                .highlights_panel()
                .update(cx, |panel, cx| panel.reveal(highlight, native, cx));
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("highlight-reveal.png"))?;
    // The panel's keys (#160): the Highlights button takes the focus, and Home selects the first.
    window.update(cx, |window, native, cx| {
        window.toggle_highlights(native, cx);
        window.toggle_highlights(native, cx);
        native.dispatch_action(Box::new(trama_app::SelectFirstHighlight), cx);
    })?;
    wait(cx, window, |window, cx| {
        let panel = window.highlights_panel().read(cx);
        panel.selected(cx) == panel.highlights(cx).first().map(|highlight| highlight.id)
    })?;
    save(cx, window, &out.join("highlights-keys.png"))?;
    window.update(cx, |window, native, cx| {
        window.toggle_right_drawer(native, cx);
    })?;
    Ok(())
}

/// "Add Project" in the header of Projects (#216), as print 7: the menu with the projects the
/// sidebar knows, taken off it here, "Open Git Project…" and "Clone Git Project…", its search with
/// a query, the modal of the clone, and the modal after a clone that failed, with "Copy Git
/// error".
fn add_project_header_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    use trama_app::thread_list::GroupBy;
    let known = window.update(cx, |window, _, cx| {
        let sidebar = window.sidebar().read(cx);
        ["billing-api", "cortex-docs"]
            .iter()
            .filter_map(|name| {
                sidebar
                    .data()
                    .projects
                    .iter()
                    .find(|project| project.name == *name)
                    .map(|project| project.id)
            })
            .collect::<Vec<_>>()
    })?;
    if known.len() != 2 {
        return Err("the sample instance lacks the projects the menu offers".into());
    }
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(GroupBy::Project, cx);
            for project in &known {
                sidebar.remove_project(*project, cx);
            }
        });
    })?;
    // The menu lists what the sidebar knew when it was last drawn, so it opens after that.
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).rows().iter().all(
            |row| !matches!(row, trama_app::sidebar::Row::Project { id, .. } if known.contains(id)),
        )
    })?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_add_project_menu(native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).add_project_menu_open()
    })?;
    save(cx, window, &out.join("add-project-header-menu.png"))?;
    cx.simulate_input(window.into(), "bill");
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("add-project-header-search.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_add_project_menu(native, cx);
            sidebar.open_clone_modal(native, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).clone_modal_open()
    })?;
    save(cx, window, &out.join("clone-project-modal.png"))?;
    window.update(cx, |window, native, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_clone_address("https://example.invalid/acme/orders-api.git", native, cx);
            sidebar.start_clone(cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).clone_status() == Some(trama_app::sidebar::CLONE_FAILED)
    })?;
    save(cx, window, &out.join("clone-project-failed.png"))?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.cancel_clone(cx);
            sidebar.show_all_projects(cx);
        });
    })?;
    Ok(())
}

/// The screenshots of "Add Project to Thread" (#150): the menu of the bar's folder button, with
/// the other projects and "Open Git Project…", and the bar with the project attached.
fn attached_project_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    dir: &Path,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    let docs = dir.join("Projects/cortex-docs");
    std::fs::create_dir_all(&docs)?;
    let billing = dir.join("Projects/billing-api");
    std::fs::create_dir_all(&billing)?;
    for project in [&billing, &docs] {
        let runtime = host.runtime().clone();
        let project = project.clone();
        tokio.block_on(host.spawn(async move { runtime.open_workspace(project).await }))??;
    }
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread
                && store
                    .place()
                    .is_some_and(|place| place.attachable.len() >= 2)
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_add_project_menu(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).add_project_menu_open())
    })?;
    save(cx, window, &out.join("add-project-menu.png"))?;
    // "Search projects…" with a query (#160).
    cx.simulate_input(window.into(), "bill");
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("add-project-search.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_add_project_menu(native, cx));
        }
    })?;
    let runtime = host.runtime().clone();
    tokio
        .block_on(host.spawn(async move { runtime.attach_project(thread, &docs, None).await }))??;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .store()
                .read(cx)
                .place()
                .is_some_and(|place| place.attached.len() == 1)
        })
    })?;
    save(cx, window, &out.join("attached-project.png"))?;
    add_project_header_screens(cx, window, out)
}

/// The screenshots of the composer bar's controls (#151): the ring's menu, with the bar of the
/// use and its trigger, then with the breakdown of the context by category and by tool (#168),
/// and the model selector with the catalog; the runner selector stays out (L64). The open
/// thread's last request is recorded with a large input, as a long thread's.
fn composer_bar_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let thread = seeded.open;
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let now = SystemClock.now();
    db.record_stamped_requests(
        &[trama_db::RequestUsage {
            thread: Some(thread),
            round: None,
            attempt: 0,
            purpose: trama_core::Purpose::Conversation,
            access_provider: "anthropic".to_owned(),
            metered_api: false,
            model_provider: "anthropic".to_owned(),
            model: "claude-opus-5-5".to_owned(),
            usage: trama_core::TokenUsage {
                input: 12_000,
                cache_read: 398_000,
                output: 2_400,
                ..trama_core::TokenUsage::default()
            },
            pricing_tier: trama_core::PricingTier::Standard,
            requested_ttl: None,
            requested_at: now,
            local_day: "2026-11-27".to_owned(),
        }],
        &trama_db::CacheStamp {
            print: trama_core::CachePrint {
                tools: Vec::new(),
                system: Vec::new(),
                parameters: trama_core::CacheParameters {
                    model: "claude-opus-5-5".to_owned(),
                    effort: None,
                    thinking: String::new(),
                    ttl: None,
                },
                messages: Vec::new(),
                compactions: 0,
                prompt_structure: Some(trama_core::PromptStructure {
                    system_prompt: 73_700,
                    tool_definitions: 40_100,
                }),
            },
            explicit_marker: false,
        },
    )?;
    let view = |window: &TramaWindow| window.thread_view().cloned();
    window.update(cx, |window, native, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.store()
                    .update(cx, trama_app::ThreadStore::load_context);
                view.toggle_context_menu(cx);
                let _ = native;
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .store()
                .read(cx)
                .context_usage()
                .is_some_and(|usage| usage.used.is_some())
        })
    })?;
    save(cx, window, &out.join("context-menu.png"))?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, trama_app::ThreadView::toggle_context_breakdown);
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("context-breakdown.png"))?;
    compaction_modes_screen(cx, window, out)?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_context_menu(cx);
                view.toggle_model_menu(native, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).store().read(cx).catalog().is_some())
    })?;
    save(cx, window, &out.join("model-selector.png"))?;
    // The selector's search with a query (#160).
    cx.simulate_input(window.into(), "opus");
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("model-selector-search.png"))?;
    model_selector_default_screen(cx, window, out)?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| view.toggle_model_menu(native, cx));
        }
    })?;
    footer_menus_screen(cx, window, out)
}

/// The menus of the composer's footer (#183): the thinking effort of the native agent's model, as
/// print 37, and the mode and the options of an external agent, as prints 38 and 39, from the
/// options the Claude Agent announces.
fn footer_menus_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let view = |window: &TramaWindow| window.thread_view().cloned();
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).effort_levels(cx).is_some())
    })?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.choose_effort(Some(trama_core::Effort::High), cx);
                view.toggle_effort_menu(cx);
            });
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("effort-menu.png"))?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_effort_menu(cx);
                view.store().update(cx, |store, cx| {
                    store
                        .choose_model(trama_runtime::ModelSpec::new("claude-agent", "default"), cx);
                    store.preview_agent_options("claude-agent", agent_options(), cx);
                });
                view.toggle_agent_menu(trama_app::thread_view::AgentMenu::Mode, cx);
            });
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("agent-mode-menu.png"))?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_agent_menu(trama_app::thread_view::AgentMenu::Options, cx);
            });
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("agent-options-menu.png"))?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_agent_menu(trama_app::thread_view::AgentMenu::Options, cx);
            });
        }
    })?;
    Ok(())
}

/// The options the Claude Agent announces, as prints 38 and 39.
fn agent_options() -> Vec<trama_core::external::ConfigOption> {
    use trama_core::external::{
        ConfigCategory, ConfigChoice, ConfigChoices, ConfigGroup, ConfigOption, ConfigValue,
    };
    let choice = |value: &str, name: &str, description: &str| ConfigChoice {
        value: value.to_owned(),
        name: name.to_owned(),
        description: Some(description.to_owned()),
    };
    vec![
        ConfigOption {
            config_id: "mode".to_owned(),
            name: "Mode".to_owned(),
            description: None,
            category: Some(ConfigCategory::Mode),
            value: ConfigValue::Select {
                current_value: "auto".to_owned(),
                choices: ConfigChoices::Ungrouped(vec![
                    choice("default", "Manual", "Always ask before making changes"),
                    choice(
                        "acceptEdits",
                        "Accept edits",
                        "Automatically accept all file edits",
                    ),
                    choice("plan", "Plan", "Create a plan before making changes"),
                    choice("auto", "Auto", "Claude handles permission decisions"),
                    choice(
                        "bypassPermissions",
                        "Bypass permissions",
                        "Accepts all permissions",
                    ),
                ]),
            },
        },
        ConfigOption {
            config_id: "ultracode".to_owned(),
            name: "Ultracode".to_owned(),
            description: Some("Dynamic workflows on every task, at any effort level".to_owned()),
            category: None,
            value: ConfigValue::Boolean {
                current_value: false,
            },
        },
        ConfigOption {
            config_id: "agent".to_owned(),
            name: "Main-thread agent persona".to_owned(),
            description: None,
            category: None,
            value: ConfigValue::Select {
                current_value: "default".to_owned(),
                choices: ConfigChoices::Grouped(vec![ConfigGroup {
                    group_id: "agent".to_owned(),
                    name: "Agent".to_owned(),
                    choices: vec![
                        choice("default", "Default", "Standard Claude Code agent"),
                        choice(
                            "brand-voice:content-generation",
                            "brand-voice:content-generation",
                            "Generates brand-aligned sales and marketing content.",
                        ),
                    ],
                }]),
            },
        },
    ]
}

/// The answer the comment screens comment on, as in the print of 28/11 (#177).
const REVIEWED: &str = "**Verdict:** engineering well above average for a twelve-day project. \
The heavy process (grill → spec → ticket → gate) is what keeps the agents' pace sustainable.\n\n\
Methodology note: I ran 3 `jg` searches (persistence, compaction, turn flow — the last one \
partial because of the provider's limit), read the key files directly and the git statistics. \
I did not run the test suite or the gate.";
const COMMENTED_EXCERPT: &str = "Methodology note: I ran 3 `jg` searches (persistence, \
compaction, turn flow — the last one partial because of the provider's limit), read the key \
files directly and the git statistics. I did not run the test suite or the gate.";

/// The comments on the transcript (#177): a comment being written under its excerpt, with its
/// icons, and once sent, the message with "N comments" open on the excerpts and the comments,
/// and the agent's reply in the comment's card. The comments not sent (#196) join the stack
/// above the composer: with one comment, with three and folded; the send keys in the empty
/// composer send them in a turn of comments alone.
fn comment_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    server.reply(answer(REVIEWED));
    let runtime = host.runtime().clone();
    let checkout = seeded.cortex;
    let mut handle = tokio.block_on(host.spawn(async move {
        runtime
            .start_thread(checkout, Prompt::text("Review the project's engineering"))
            .await
    }))??;
    let thread = handle.thread();
    tokio.block_on(async { while handle.next_event().await.is_some() {} });
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.open_when_listed(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.store().read(cx).thread() == thread
                && view.document().text.contains("Methodology note")
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                let Some(start) = view.document().text.find(COMMENTED_EXCERPT) else {
                    return;
                };
                view.select_transcript(start..start + COMMENTED_EXCERPT.len(), native, cx);
                view.add_comment(native, cx);
                view.set_comment_text("Can you answer with the exact points?", native, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .comment_text(cx)
                .is_some_and(|text| !text.is_empty())
        })
    })?;
    save(cx, window, &out.join("comment-writing.png"))?;
    pending_comment_screens(cx, window, out)?;
    // The comments not sent come back when the thread opens again (L87).
    for shown in [seeded.open, thread] {
        show_thread(cx, window, shown)?;
    }
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.pending_comments(cx).len() == 3
                && view
                    .pending_comments(cx)
                    .iter()
                    .any(|(_, _, text)| text == "Can you answer with the exact points?")
        })
    })?;
    save(cx, window, &out.join("comment-draft-restored.png"))?;
    let (reply, release) = held_answer(
        "Sure.\n<comment-reply>\n<quote>Methodology note: I ran 3 `jg` searches[...]or the \
         gate.</quote>\nPersistence: `trama-db`; compaction:",
        " `trama-runtime/src/compaction`; turn flow: `provider_turn`.\n</comment-reply>",
    );
    server.reply(reply);
    // The composer is empty: the send keys send a turn of the comments alone (L133).
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.send(native, cx));
        }
    })?;
    // The agent's reply joins the comment's card as it streams.
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.store().read(cx).is_running()
                && view.comment_threads(cx).iter().any(|thread| {
                    thread
                        .chain()
                        .get(1)
                        .is_some_and(|reply| reply.text.ends_with("compaction:"))
                })
        })
    })?;
    open_comments(cx, window)?;
    save(cx, window, &out.join("comment-reply-streaming.png"))?;
    release.notify_one();
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            !store.is_running() && view.document().text.ends_with("Sure.")
        })
    })?;
    // The turn of comments alone, its message folded under "3 comments ⌄".
    fold_comments(cx, window)?;
    save(cx, window, &out.join("comment-only-turn.png"))?;
    // The recorded turn lays the transcript out again; the comments open as before.
    open_comments(cx, window)?;
    save(cx, window, &out.join("comment-sent.png"))?;
    Ok(())
}

/// The comments not sent (#196): the stack above the composer with the one comment, its item
/// focused by ⌥↩, then with two comments more, on excerpts before the first, and folded.
fn pending_comment_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    // The stack above the composer with the one comment (#196), its item focused by ⌥↩.
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.show_pending_item("pending-0", native, cx);
            });
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("pending-comments-one.png"))?;
    // Two comments more, on excerpts before the first: the stack follows the document.
    for (excerpt, text) in [
        ("The heavy process", "Which steps weigh the most?"),
        ("well above average", "Above which projects?"),
    ] {
        window.update(cx, |window, native, cx| {
            if let Some(view) = window.thread_view() {
                view.update(cx, |view, cx| {
                    let Some(start) = view.document().text.find(excerpt) else {
                        return;
                    };
                    view.focus_composer(native, cx);
                    view.select_transcript(start..start + excerpt.len(), native, cx);
                    view.add_comment(native, cx);
                    view.set_comment_text(text, native, cx);
                });
            }
        })?;
    }
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.pending_comments(cx).len() == 3
                && view
                    .pending_comments(cx)
                    .iter()
                    .all(|(_, _, text)| !text.is_empty())
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.focus_composer(native, cx));
        }
    })?;
    save(cx, window, &out.join("pending-comments-three.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_pending_comments(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).pending_comments_folded())
    })?;
    save(cx, window, &out.join("pending-comments-folded.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_pending_comments(native, cx));
        }
    })?;
    Ok(())
}

/// Folds the comments of the open thread's message, when they are open, and waits for it.
fn fold_comments(cx: &mut VisualTestAppContext, window: WindowHandle<TramaWindow>) -> Result<()> {
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                let key = view
                    .document()
                    .blocks
                    .iter()
                    .find_map(|placed| match &placed.block {
                        trama_app::transcript::Block::Comments {
                            key, open: true, ..
                        } => Some(key.clone()),
                        _ => None,
                    });
                if let Some(key) = key {
                    view.toggle_fold(&key, native, cx);
                }
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx).document().blocks.iter().any(|placed| {
                matches!(
                    placed.block,
                    trama_app::transcript::Block::Comments { open: false, .. }
                )
            })
        })
    })
}

/// Opens the comments of the open thread's message, when they are folded, and waits for them.
fn open_comments(cx: &mut VisualTestAppContext, window: WindowHandle<TramaWindow>) -> Result<()> {
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                let key = view
                    .document()
                    .blocks
                    .iter()
                    .find_map(|placed| match &placed.block {
                        trama_app::transcript::Block::Comments {
                            key, open: false, ..
                        } => Some(key.clone()),
                        _ => None,
                    });
                if let Some(key) = key {
                    view.toggle_fold(&key, native, cx);
                }
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx).document().blocks.iter().any(|placed| {
                matches!(
                    placed.block,
                    trama_app::transcript::Block::Comments { open: true, .. }
                )
            })
        })
    })
}

/// Opens the thread from the sidebar and waits for its transcript.
fn show_thread(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    thread: ThreadId,
) -> Result<()> {
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.loaded()
        })
    })
}

/// The excerpts of the open thread the screenshots highlight.
const HIGHLIGHTED_FIRST: &str = "Only **cortex-api** has local changes.";
const HIGHLIGHTED_SECOND: &str = "Let me also check the phases directory for v1.12.";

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
/// The screenshots of the Merge button (#153): its menu without a land skill in the project, with
/// the built-in skill and "Create Merge Skill", the land thread that ran it, and the thread it came
/// from showing the `<land-result>` in its transcript and its sidebar row.
fn land_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let origin = seeded.open;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(origin, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == origin
                && store.loaded()
                && matches!(
                    store.merge_skills(),
                    trama_app::thread_store::MergeSkills::Found(_)
                )
        })
    })?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft("", window_cx, cx);
                view.toggle_merge_menu(window_cx, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.merge_menu_open()
                && matches!(
                    view.store().read(cx).merge_skills(),
                    trama_app::thread_store::MergeSkills::Found(_)
                )
        })
    })?;
    save(cx, window, &out.join("land-menu.png"))?;
    server.reply(answer(
        "Committed the change, pushed `trama/streaming-parser` and opened the pull request. \
         After CI passed, the pull request was merged into main.\n\n\
         <land-result outcome=\"landed\" target=\"main\" commit=\"4f2a9c1\" \
         ci-status=\"passed\" />",
    ));
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.toggle_merge_menu(window_cx, cx);
                view.run_merge(None, cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() != origin
                && store.loaded()
                && !store.is_running()
                && view.shows_fork_introduction(cx)
                && view.transcript_text(cx).contains("4f2a9c1")
        })
    })?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.read(cx).editor().clone().update(cx, |editor, cx| {
                let mut position = editor.scroll_position(cx);
                let end = f64::from(editor.display_snapshot(cx).max_point().row().0);
                let visible = editor.visible_line_count().unwrap_or(1.);
                position.y = (end + 1. - visible).max(0.);
                editor.set_scroll_position(position, window_cx, cx);
            });
        }
        window_cx.refresh();
    })?;
    cx.run_until_parked();
    save(cx, window, &out.join("land-thread.png"))?;
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(origin, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == origin && !store.land_results().is_empty()
        })
    })?;
    save(cx, window, &out.join("land-result.png"))
}

/// The screenshots of the composer's Vim mode (#154): a draft in normal mode, with the block
/// caret, a word selected in visual mode, and a line opened below with `o`, in insert mode.
fn vim_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    cx.update(|cx| trama_app::set_vim_mode(true, cx))?;
    window.update(cx, |window, window_cx, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.set_draft("", window_cx, cx);
                view.focus_composer(window_cx, cx);
            });
        }
    })?;
    let mode = |cx: &mut VisualTestAppContext| -> Result<Option<String>> {
        Ok(window.update(cx, |window, window_cx, cx| {
            window
                .thread_view()
                .cloned()
                .and_then(|view| view.update(cx, |view, cx| view.vim_mode(window_cx, cx)))
        })?)
    };
    if mode(cx)?.as_deref() != Some("normal") {
        return Err("the composer did not open in Vim's normal mode".into());
    }
    cx.simulate_keystrokes(window.into(), "i");
    cx.simulate_input(
        window.into(),
        "Rename the parser module and update its callers.",
    );
    cx.simulate_keystrokes(window.into(), "escape b b");
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx).draft_text(cx) == "Rename the parser module and update its callers."
        })
    })?;
    save(cx, window, &out.join("composer-vim-normal.png"))?;
    cx.simulate_keystrokes(window.into(), "v e");
    if mode(cx)?.as_deref() != Some("visual") {
        return Err("the composer did not enter Vim's visual mode".into());
    }
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("composer-vim-visual.png"))?;
    cx.simulate_keystrokes(window.into(), "escape o");
    cx.simulate_input(window.into(), "Keep the public API as it is");
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            view.read(cx)
                .draft_text(cx)
                .ends_with("\nKeep the public API as it is")
        })
    })?;
    save(cx, window, &out.join("composer-vim-insert.png"))?;
    // The search of Vim mode with `/` (#160).
    cx.simulate_keystrokes(window.into(), "escape /");
    cx.simulate_input(window.into(), "parser");
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).vim_search_open() == Some(false))
    })?;
    save(cx, window, &out.join("composer-vim-search.png"))?;
    cx.simulate_keystrokes(window.into(), "enter");
    cx.update(|cx| trama_app::set_vim_mode(false, cx))?;
    Ok(())
}

/// The subagents (#169), as prints 21 and 22 of 28/11: the parent unfolded in the sidebar with
/// its subagents, each with the robot, the guide and its status, and their cards in the parent's
/// transcript; a subagent's thread open, with "←" before its title, what the parent sent it at
/// the start and the composer closed; and the bottom bar's "Subagents" list.
fn subagent_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let (mother, consolidate) = seed_subagents(host, seeded)?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.set_group_by(trama_app::thread_list::GroupBy::Project, cx);
            sidebar.reload(cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .listed_thread(consolidate)
            .is_some()
    })?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_children(mother, cx);
            sidebar.select(mother, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == mother && store.loaded() && store.subagents().len() == 5
        })
    })?;
    save(cx, window, &out.join("subagents-sidebar.png"))?;
    let toggle = |window: &TramaWindow, native: &mut gpui::Window, cx: &mut gpui::App| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.toggle_subagents_list(native, cx));
        }
    };
    window.update(cx, |window, native, cx| toggle(window, native, cx))?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).subagents_list_open())
    })?;
    save(cx, window, &out.join("subagents-list.png"))?;
    window.update(cx, |window, native, cx| {
        toggle(window, native, cx);
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(consolidate, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() == consolidate
                && store.subagent_parent().is_some()
                && view.document().text.starts_with(DELEGATED_PROMPT)
        })
    })?;
    save(cx, window, &out.join("subagent-thread.png"))
}

/// How far a sample subagent went.
#[derive(Clone, Copy)]
enum Work {
    Done,
    Running,
    Stopped,
    Queued,
}

/// A parent in cortex whose open turn started five subagents, as print 21, and the one that
/// finished first.
/// The native subagents (#184): the parent unfolded with the child the agent's `spawn_subthread`
/// started and the one that waits for a slot of the limits, "Queued" (#186), their cards after
/// the calls in the transcript and the line of the report the first sent back, and the child's
/// thread, which the person can continue.
fn native_subagent_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let (parent, child, queued) = seed_native_subagent(host, seeded)?;
    let runtime = host.runtime().clone();
    let copy = tokio.block_on(host.spawn(async move { runtime.isolate_thread(child).await }))??;
    if copy.isolation.is_none() {
        return Err(copy.notices.join("\n").into());
    }
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, trama_app::Sidebar::reload);
    })?;
    wait(cx, window, |window, cx| {
        let sidebar = window.sidebar().read(cx);
        sidebar.listed_thread(child).is_some() && sidebar.listed_thread(queued).is_some()
    })?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_children(parent, cx);
            sidebar.select(parent, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() == parent
                && store.subagents().iter().any(|card| {
                    card.title == NATIVE_TITLE
                        && card.state == trama_app::transcript::SubagentState::Done
                })
                && store.subagents().iter().any(|card| {
                    card.title == NATIVE_QUEUED_TITLE
                        && card.state == trama_app::transcript::SubagentState::Queued
                })
                && view.document().text.contains("Received a subthread report")
        })
    })?;
    save(cx, window, &out.join("native-subagent-card.png"))?;
    // A click on the card opens the child in a tab beside its parent (#210, L150).
    window.update(cx, |window, _, cx| {
        if let Some(view) = window.thread_view() {
            let key = trama_app::transcript::SubagentKey::Thread(child);
            view.update(cx, |view, cx| view.open_subagent(key, true, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window.file_pane().is_some_and(|pane| {
            pane.read(cx)
                .active_item()
                .and_then(|item| item.subthread())
                .is_some_and(|tab| {
                    let view = tab.read(cx).view().read(cx);
                    tab.read(cx).thread() == child && view.document().text.contains(NATIVE_ANSWER)
                })
        })
    })?;
    save(cx, window, &out.join("native-subagent-tab.png"))?;
    window.update(cx, |window, native, cx| {
        if let Some(pane) = window.file_pane() {
            pane.update(cx, |pane, cx| pane.close_subthread(child, native, cx));
        }
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(child, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() == child
                && store.subagent_parent().is_none()
                && view.document().text.contains(NATIVE_ANSWER)
        })
    })?;
    save(cx, window, &out.join("native-subagent-thread.png"))
}

/// The Stop of a native subagent and the messages between agents (#187): the card of the child
/// still running, with "Stop Subagent", under the question the child sent its parent with
/// `send_agent_message`; then, stopped from the card, the card says "Stopped", the parent's
/// transcript has the line of the report, and the child's row in the sidebar shows the stop.
fn native_subagent_control_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    // The requests of this screen go aside, off the queue the other screens script: the child's
    // turn streams its first words and waits there until it is stopped.
    server.side(
        control_request,
        working("Reading the changelog against the merged pull requests"),
    );
    let (parent, child) = seed_native_control(host, tokio, seeded)?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, trama_app::Sidebar::reload);
    })?;
    wait(cx, window, |window, cx| {
        window.sidebar().read(cx).listed_thread(parent).is_some()
    })?;
    window.update(cx, |window, _, cx| {
        window.sidebar().update(cx, |sidebar, cx| {
            sidebar.toggle_children(parent, cx);
            sidebar.select(parent, cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        let listed = window.sidebar().read(cx).listed_thread(child).is_some();
        listed
            && window.thread_view().is_some_and(|view| {
                let view = view.read(cx);
                let store = view.store().read(cx);
                store.thread() == parent
                    && store.subagents().iter().any(|card| {
                        card.title == CONTROL_TITLE
                            && card.state == trama_app::transcript::SubagentState::Running
                    })
                    && view.document().text.contains(CONTROL_QUESTION)
            })
    })?;
    save(cx, window, &out.join("native-subagent-running.png"))?;
    // The child's own thread, with "Stop Subagent" in its header (L114).
    select(cx, window, child)?;
    wait(cx, window, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .listed_thread(child)
            .is_some_and(|row| row.status == trama_core::ThreadStatus::Running)
    })?;
    save(cx, window, &out.join("native-subagent-header-stop.png"))?;
    select(cx, window, parent)?;
    // The turn the report of the stopped child opens in the parent.
    server.side(control_request, answer(CONTROL_REPLY));
    window.update(cx, |window, _, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| {
                view.stop_subagent(trama_app::transcript::SubagentKey::Thread(child), cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        let stopped = window
            .sidebar()
            .read(cx)
            .listed_thread(child)
            .is_some_and(|row| row.progress == trama_runtime::Progress::Stopped);
        stopped
            && window.thread_view().is_some_and(|view| {
                let view = view.read(cx);
                let store = view.store().read(cx);
                store.subagents().iter().any(|card| {
                    card.title == CONTROL_TITLE
                        && card.state == trama_app::transcript::SubagentState::Stopped
                }) && view.document().text.contains("Received a subthread report")
            })
    })?;
    save(cx, window, &out.join("native-subagent-stopped.png"))
}

/// Opens the thread in the window and waits until its view loaded it.
fn select(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    thread: ThreadId,
) -> Result<()> {
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.loaded()
        })
    })
}

/// A thread whose agent delegated a changelog check to a native subagent, which this runtime
/// runs, and answered the question the subagent sent it.
fn seed_native_control(
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    seeded: &Seeded,
) -> Result<(ThreadId, ThreadId)> {
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let parent = db
        .create_thread(seeded.cortex, Some("Prepare the 0.9 release"))?
        .id;
    sample_turn(
        &mut db,
        parent,
        "Prepare the 0.9 release.",
        vec![(
            Role::Assistant,
            vec![text("I'll bump the version and the docs here.")],
        )],
        &model,
    )?;
    drop(db);
    let runtime = host.runtime().clone();
    let request = SpawnRequest::new(CONTROL_TASK).with_title(CONTROL_TITLE);
    let child = tokio
        .block_on(host.spawn(async move { runtime.spawn_subagent(parent, request).await }))??
        .thread;
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let result = json!({
        "thread_id": child.to_string(),
        "url": format!("trama://thread/{child}"),
        "status": "started",
    });
    sample_turn(
        &mut db,
        parent,
        "Check the changelog in a subthread meanwhile.",
        vec![
            (
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "toolu_changelog".to_owned(),
                    name: "spawn_subthread".to_owned(),
                    input: json!({ "prompt": CONTROL_TASK, "title": CONTROL_TITLE }),
                }],
            ),
            (
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: "toolu_changelog".to_owned(),
                    content: result.to_string(),
                    is_error: false,
                }],
            ),
            (
                Role::Assistant,
                vec![text(
                    "The check runs in its own copy; I'll keep the docs going.",
                )],
            ),
        ],
        &model,
    )?;
    sample_turn(
        &mut db,
        parent,
        &format!(
            "<agent-message from=\"{CONTROL_TITLE}\" sender_id=\"{child}\">\n{CONTROL_QUESTION}\n\
             </agent-message>"
        ),
        vec![(
            Role::Assistant,
            vec![text(
                "Only the user-facing ones; leave the internal refactors out.",
            )],
        )],
        &model,
    )?;
    drop(db);
    Ok((parent, child))
}

/// Whether the request is of the control screens, by the texts only the parent's and the child's
/// conversations hold: theirs, their titles' and their compactions'.
fn control_request(request: &server::Recorded) -> bool {
    let body = String::from_utf8_lossy(&request.body);
    body.contains("Check the changelog in a subthread meanwhile") || body.contains(CONTROL_TASK)
}

const CONTROL_TITLE: &str = "Check the changelog";
const CONTROL_REPLY: &str =
    "The changelog check stopped before it finished; I'll go through the last PRs myself.";
const CONTROL_TASK: &str = "Check the 0.9 changelog against the pull requests merged since 0.8.";
const CONTROL_QUESTION: &str = "Three merged pull requests are internal refactors with no \
    changelog entry. Should the changelog list them too?";

/// A reply of the agent that streams the text and then waits, with the connection open, until the
/// turn gives it up.
fn working(text: &str) -> Reply {
    let message = json!({
        "id": "msg_3", "type": "message", "role": "assistant", "content": [],
        "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 12, "output_tokens": 1 },
    });
    Reply::sse(
        event(
            "message_start",
            &json!({ "type": "message_start", "message": message }),
        ) + &event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": 0,
                     "content_block": { "type": "text", "text": "" } }),
        ) + &event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": 0,
                     "delta": { "type": "text_delta", "text": text } }),
        ),
    )
    .ending(server::Ending::Hang)
}

const NATIVE_TITLE: &str = "Audit retry handling";
const NATIVE_QUEUED_TITLE: &str = "Profile the upload path";
const NATIVE_ANSWER: &str = "All three retry paths back off exponentially; the upload path \
    retries without a cap, so I added a limit of five attempts on its branch.";

/// A thread whose agent delegated an audit to a native subagent, which finished and reported,
/// and a profile to another, which waits for a slot of the limits.
fn seed_native_subagent(
    host: &Arc<Host>,
    seeded: &Seeded,
) -> Result<(ThreadId, ThreadId, ThreadId)> {
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let parent = db
        .create_thread(seeded.cortex, Some("Harden the API retries"))?
        .id;
    let version = db.thread(parent)?.mutation_version;
    let child = db
        .create_native_child(parent, "worker", false, Some(NATIVE_TITLE), version, None)?
        .id;
    let version = db.thread(parent)?.mutation_version;
    let queued = db
        .create_native_child(
            parent,
            "worker",
            false,
            Some(NATIVE_QUEUED_TITLE),
            version,
            None,
        )?
        .id;
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let [audit_call, audit_result] = native_spawn(
        "toolu_spawn",
        child,
        "Audit the retry handling of the API client.",
        "started",
    );
    let [profile_call, profile_result] = native_spawn(
        "toolu_spawn_2",
        queued,
        "Profile the upload path of the API client.",
        "queued",
    );
    let mut first = vec![text("I'll hand the audit to a subthread.")];
    first.extend(audit_call.1);
    sample_turn(
        &mut db,
        parent,
        "Audit the retry handling of the API in a subthread while I keep the docs going.",
        vec![
            (Role::Assistant, first),
            audit_result,
            profile_call,
            profile_result,
            (
                Role::Assistant,
                vec![text(
                    "The audit runs in its own copy; I'll pick it up when it reports.",
                )],
            ),
        ],
        &model,
    )?;
    sample_turn(
        &mut db,
        child,
        "Audit the retry handling of the API client.",
        vec![(Role::Assistant, vec![text(NATIVE_ANSWER)])],
        &model,
    )?;
    sample_turn(
        &mut db,
        parent,
        &format!(
            "<subagent-completion from=\"{child}\" status=\"completed\">\n{NATIVE_ANSWER}\n\
             </subagent-completion>"
        ),
        vec![(
            Role::Assistant,
            vec![text(
                "The audit is back: I'll merge the cap on the upload path.",
            )],
        )],
        &model,
    )?;
    Ok((parent, child, queued))
}

/// The `spawn_subthread` call of a native subagent with the title the database gave it, and the
/// result with its status: `started`, or `queued` while it waits for a slot (#186).
fn native_spawn(
    id: &str,
    child: ThreadId,
    prompt: &str,
    status: &str,
) -> [(Role, Vec<ContentBlock>); 2] {
    let title = if status == "queued" {
        NATIVE_QUEUED_TITLE
    } else {
        NATIVE_TITLE
    };
    let result = json!({
        "thread_id": child.to_string(),
        "url": format!("trama://thread/{child}"),
        "status": status,
    });
    [
        (
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: id.to_owned(),
                name: "spawn_subthread".to_owned(),
                input: json!({ "prompt": prompt, "title": title }),
            }],
        ),
        (
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: id.to_owned(),
                content: result.to_string(),
                is_error: false,
            }],
        ),
    ]
}

/// A finished turn of the thread: the prompt and then the messages.
fn sample_turn(
    db: &mut Db,
    thread: ThreadId,
    prompt: &str,
    messages: Vec<(Role, Vec<ContentBlock>)>,
    model: &ModelRef,
) -> Result<()> {
    let version = db.thread(thread)?.mutation_version;
    let Some((turn, _)) = db
        .submit_prompt(thread, vec![text(prompt)], model.clone(), version)?
        .turn()
    else {
        return Err("the sample thread had a turn open".into());
    };
    let version = db.thread(thread)?.mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)?;
    for (role, content) in messages {
        let version = db.thread(thread)?.mutation_version;
        db.append_message(turn.id, role, content, version)?;
    }
    let version = db.thread(thread)?.mutation_version;
    db.close_turn(
        turn.id,
        None,
        TurnState::Completed {
            stop: StopReason::EndTurn,
        },
        None,
        version,
    )?;
    Ok(())
}

fn seed_subagents(host: &Arc<Host>, seeded: &Seeded) -> Result<(ThreadId, ThreadId)> {
    use trama_core::external::{ExternalBlock, ExternalMessage, MessageKind, Subagent};
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let mother = db
        .create_thread(seeded.cortex, Some("Rank the tests of PR 160 and PR 167"))?
        .id;
    let model = ModelRef::new("claude-agent", "default");
    let version = db.thread(mother)?.mutation_version;
    let prompt = vec![text(
        "Rank the tests of PR 160 and PR 167, then consolidate.",
    )];
    let Some((turn, _)) = db
        .submit_prompt(mother, prompt, model.clone(), version)?
        .turn()
    else {
        return Err("the sample thread had a turn open".into());
    };
    let version = db.thread(mother)?.mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)?;
    let mut cards = vec![ContentBlock::External(ExternalBlock::Message(
        ExternalMessage {
            kind: MessageKind::Agent,
            message_id: "split".to_owned(),
            content: vec![external_text("I'll split the ranking among subagents.")],
        },
    ))];
    let mut first_done = None;
    for (session, title, work) in [
        (
            "consolidate-160",
            "Consolidate test ranks PR 160",
            Work::Done,
        ),
        (
            "rank-160-b",
            "Rank tests frontend PR 160 ranker B",
            Work::Done,
        ),
        (
            "rank-160-a",
            "Rank tests frontend PR 160 ranker A",
            Work::Running,
        ),
        (
            "rank-167-b",
            "Rank tests frontend PR 167 ranker B",
            Work::Stopped,
        ),
        (
            "review-cortex-1",
            "Review code track cortex PR 1",
            Work::Queued,
        ),
    ] {
        let child = sample_subagent(&mut db, mother, (session, title), work, &model)?;
        if matches!(work, Work::Done) && first_done.is_none() {
            first_done = Some(child);
        }
        cards.push(ContentBlock::External(ExternalBlock::Subagent(Subagent {
            title: Some(title.to_owned()),
            state: match work {
                Work::Running => Some(trama_core::external::SessionState::Running),
                Work::Queued => None,
                Work::Done | Work::Stopped => Some(trama_core::external::SessionState::Idle),
            },
            ..Subagent::new(session)
        })));
    }
    let version = db.thread(mother)?.mutation_version;
    db.append_message(turn.id, Role::Assistant, cards, version)?;
    Ok((mother, first_done.ok_or("no sample subagent finished")?))
}

/// The thread of a sample subagent below the parent, with the turn its work left.
fn sample_subagent(
    db: &mut Db,
    mother: ThreadId,
    (session, title): (&str, &str),
    work: Work,
    model: &ModelRef,
) -> Result<ThreadId> {
    use trama_core::external::{ExternalBlock, ExternalMessage, MessageKind, SessionMessage};
    let version = db.thread(mother)?.mutation_version;
    let child = db
        .child_thread(mother, &SessionId::new(session), version)?
        .id;
    let version = db.thread(child)?.mutation_version;
    db.rename_thread(child, Some(title), version)?;
    if matches!(work, Work::Queued) {
        return Ok(child);
    }
    let version = db.thread(child)?.mutation_version;
    let turn = db.start_child_turn(child, model, version)?;
    let version = db.thread(child)?.mutation_version;
    let sent = ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
        sender_session_id: Some(SessionId::new("sess-1")),
        recipient_session_id: Some(SessionId::new(session)),
        content: vec![external_text(DELEGATED_PROMPT)],
        ..SessionMessage::new(format!("{session}-prompt"))
    }));
    let reply = ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: format!("{session}-reply"),
        content: vec![external_text("Both rankers agree on the removals.")],
    }));
    db.append_message(turn.id, Role::Assistant, vec![sent, reply], version)?;
    let end = match work {
        Work::Running | Work::Queued => return Ok(child),
        Work::Stopped => TurnState::Cancelled,
        Work::Done => TurnState::Completed {
            stop: StopReason::EndTurn,
        },
    };
    let version = db.thread(child)?.mutation_version;
    db.close_turn(turn.id, None, end, None, version)?;
    Ok(child)
}

fn external_text(text: &str) -> trama_core::external::ExternalContent {
    trama_core::external::ExternalContent::Text {
        text: text.to_owned(),
    }
}

/// What the sample parent sent its subagents, as print 22.
const DELEGATED_PROMPT: &str = "You are the test-value consolidator in the pr-autopilot \
    pipeline. You receive only the two ranker outputs, no other review context.\n\nYour task:\n\n\
    1. Read both ranker reports.\n2. Compare their \"candidates for removal\" lists.\n\
    3. Build one consolidated plan.";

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

/// The ring's menu with "Soft Compaction" on in the thread, with its check, and "Automatic
/// Compaction" off (#180).
/// The thread on the default model, with "Default (<model>)" checked atop "Models" (L187).
fn model_selector_default_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let view = |window: &TramaWindow| window.thread_view().cloned();
    window.update(cx, |window, native, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_model_menu(native, cx);
                view.store()
                    .update(cx, trama_app::ThreadStore::choose_default_model);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.uses_default_model() && store.default_model().is_some()
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| view.toggle_model_menu(native, cx));
        }
    })?;
    wait(cx, window, |window, cx| {
        window
            .thread_view()
            .is_some_and(|view| view.read(cx).store().read(cx).catalog().is_some())
    })?;
    save(cx, window, &out.join("model-selector-default.png"))?;
    Ok(())
}

fn compaction_modes_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    out: &Path,
) -> Result<()> {
    let view = |window: &TramaWindow| window.thread_view().cloned();
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, |view, cx| {
                view.toggle_context_breakdown(cx);
                view.toggle_soft_compaction(cx);
            });
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            view.soft_compaction(cx) && !view.store().read(cx).changing_compaction_mode()
        })
    })?;
    window.update(cx, |window, _, cx| {
        if let Some(view) = view(window) {
            view.update(cx, trama_app::ThreadView::toggle_automatic_compaction);
        }
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            !view.automatic_compaction(cx) && !view.store().read(cx).changing_compaction_mode()
        })
    })?;
    save(cx, window, &out.join("context-menu-modes.png"))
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

/// The screenshots of the local Inbox (#152): with the request that still waits, a turn that
/// finished and one that failed and the fork made earlier (L59), all of them and then only the
/// unread ones.
fn inbox_screens(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    tokio: &tokio::runtime::Runtime,
    server: &TestServer,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    use trama_app::inbox::InboxFilter;
    server.reply(answer("The settings load again."));
    server.reply(Reply::json(
        400,
        json!({ "type": "error",
                "error": { "type": "invalid_request_error", "message": "The prompt is too long." } }),
    ));
    for (thread, prompt) in [
        (seeded.without_project, "Check the settings"),
        (seeded.open, "Summarize the diff"),
    ] {
        let runtime = host.runtime().clone();
        let sent = tokio.block_on(host.spawn(async move {
            runtime
                .prompt_thread(
                    thread,
                    Prompt::text(prompt).with_model(trama_runtime::ModelSpec::new(
                        "anthropic",
                        "claude-opus-5-5",
                    )),
                )
                .await
        }))??;
        if let trama_runtime::Sent::Started(mut handle) = sent {
            tokio.block_on(async { while handle.next_event().await.is_some() {} });
        }
    }
    wait(cx, window, |window, cx| {
        window.inbox().read(cx).items().len() >= 3
    })?;
    window.update(cx, |window, window_cx, cx| {
        window.toggle_inbox(window_cx, cx);
    })?;
    wait(cx, window, |window, _| window.inbox_open())?;
    save(cx, window, &out.join("inbox.png"))?;
    // The second notification selected and marked read alone (#160).
    window.update(cx, |window, _, cx| {
        window.inbox().update(cx, |inbox, cx| {
            inbox.select_next(true, cx);
            inbox.mark_selected_read(cx);
        });
    })?;
    wait(cx, window, |window, cx| {
        window
            .inbox()
            .read(cx)
            .selected()
            .is_some_and(trama_app::inbox::InboxItem::read)
    })?;
    save(cx, window, &out.join("inbox-mark-read.png"))?;
    window.update(cx, |window, _, cx| {
        window.inbox().update(cx, |inbox, _| {
            if let Some(id) = inbox.items().last().map(trama_app::inbox::InboxItem::id) {
                inbox.activate(id);
            }
        });
    })?;
    wait(cx, window, |window, _| !window.inbox_open())?;
    window.update(cx, |window, window_cx, cx| {
        window.toggle_inbox(window_cx, cx);
        window
            .inbox()
            .update(cx, |inbox, cx| inbox.set_filter(InboxFilter::Unread, cx));
    })?;
    wait(cx, window, |window, _| window.inbox_open())?;
    save(cx, window, &out.join("inbox-unread.png"))?;
    window.update(cx, |window, window_cx, cx| {
        window.toggle_inbox(window_cx, cx);
    })?;
    Ok(())
}

/// A reply of the agent with the text.
/// A reply of the agent that streams `first`, waits for the screenshot, then ends with `rest`.
fn held_answer(first: &str, rest: &str) -> (Reply, Arc<tokio::sync::Notify>) {
    let release = Arc::new(tokio::sync::Notify::new());
    let message = json!({
        "id": "msg_3", "type": "message", "role": "assistant", "content": [],
        "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 12, "output_tokens": 1 },
    });
    let delta = |text: &str| {
        event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": 0,
                     "delta": { "type": "text_delta", "text": text } }),
        )
    };
    let reply = Reply::sse(
        event(
            "message_start",
            &json!({ "type": "message_start", "message": message }),
        ) + &event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": 0,
                     "content_block": { "type": "text", "text": "" } }),
        ) + &delta(first),
    )
    .then(Piece::Wait(Arc::clone(&release)))
    .then(Piece::Bytes(
        (delta(rest)
            + &event(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": 0 }),
            )
            + &event(
                "message_delta",
                &json!({ "type": "message_delta",
                         "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                         "usage": { "output_tokens": 3 } }),
            )
            + &event("message_stop", &json!({ "type": "message_stop" })))
            .into_bytes(),
    ));
    (reply, release)
}

fn answer(text: &str) -> Reply {
    let message = json!({
        "id": "msg_2", "type": "message", "role": "assistant", "content": [],
        "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 12, "output_tokens": 1 },
    });
    Reply::sse(
        event(
            "message_start",
            &json!({ "type": "message_start", "message": message }),
        ) + &event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": 0,
                     "content_block": { "type": "text", "text": "" } }),
        ) + &event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": 0,
                     "delta": { "type": "text_delta", "text": text } }),
        ) + &event(
            "content_block_stop",
            &json!({ "type": "content_block_stop", "index": 0 }),
        ) + &event(
            "message_delta",
            &json!({ "type": "message_delta",
                     "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                     "usage": { "output_tokens": 3 } }),
        ) + &event("message_stop", &json!({ "type": "message_stop" })),
    )
}

/// The threads of the sample instance the screenshots open, and the folder of the turn that asks.
struct Seeded {
    open: ThreadId,
    without_project: ThreadId,
    waiting: ThreadId,
    request_project: PathBuf,
    cortex: trama_core::CheckoutId,
}

/// The sample instance: two projects as in images 2 and 3, a thread with a child thread, a thread
/// running, one that failed, one waiting for the usage limit, and a thread without a project,
/// idle, under "Threads" as in image 2. They are read, as in the reference's screenshots, so
/// "Unread", turned on in the settings, stays away until the grouping screens. New threads start
/// in an isolated checkout, so the merge tool asks before it runs.
fn seed(dir: &Path, instance: &Instance) -> Result<Seeded> {
    std::fs::create_dir_all(instance.dir())?;
    std::fs::write(
        instance.settings(),
        json!({
            "workspace": { "new_thread_checkout": "isolated" },
            "unread_section": true,
        })
        .to_string(),
    )?;
    let request_project = dir.join("settings-schema");
    std::fs::create_dir_all(&request_project)?;
    let mut db = Db::open(&instance.database(), SystemClock)?;
    let trama = dir.join("trama");
    let cortex = dir.join("cortex");
    std::fs::create_dir_all(&trama)?;
    std::fs::create_dir_all(&cortex)?;
    // A git checkout on `main`, for the bar's "cortex / main", with a first commit for the fork's
    // copy to start from (L43).
    std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(&cortex)
        .status()?;
    std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Sample",
            "-c",
            "user.email=sample@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Start",
        ])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(&cortex)
        .status()?;
    let trama = db.open_workspace(&trama)?.checkout.id;
    let cortex = db.open_workspace(&cortex)?.checkout.id;

    let hooks = db.create_thread_without_project(&instance.threads())?;
    db.rename_thread(
        hooks.id,
        Some("Ask whether delta has hooks"),
        hooks.mutation_version,
    )?;
    turn(&mut db, hooks.id, Ending::Idle)?;
    // Read, so it stays under "Threads" as in image 2, out of "Unread" (#144).
    db.mark_thread_opened(hooks.id)?;
    let failed = db.create_thread(trama, Some("Port the settings schema check"))?;
    turn(&mut db, failed.id, Ending::Failed)?;
    db.mark_thread_opened(failed.id)?;
    let waiting = db.create_thread(trama, Some("Rewrite the release notes"))?;
    turn(&mut db, waiting.id, Ending::Waiting)?;
    let running = db.create_thread(cortex, Some("Review the open PRs of the backend"))?;
    turn(&mut db, running.id, Ending::Running)?;
    let status = db.create_thread(cortex, Some("Ask for current status in cortex"))?;
    status_transcript(&mut db, status.id)?;
    let version = db.thread(status.id)?.mutation_version;
    let child = db.child_thread(status.id, &SessionId::new("sample-subagent"), version)?;
    let version = db.thread(child.id)?.mutation_version;
    db.rename_thread(child.id, Some("List the phases of the plan"), version)?;
    db.mark_thread_opened(status.id)?;
    // The indicator of a merge, until "Clear Merge Indicators" (#143).
    db.set_merge_indicator(failed.id, Some(trama_core::MergeIndicator::Merged))?;
    Ok(Seeded {
        open: status.id,
        without_project: hooks.id,
        waiting: waiting.id,
        request_project,
        cortex,
    })
}

enum Ending {
    Idle,
    Failed,
    Running,
    /// Waits for the usage limit, which resets in two hours.
    Waiting,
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
        Ending::Waiting => {
            let resume_at = Timestamp::from_millis(SystemClock.now().as_millis() + 2 * 3_600_000);
            let version = db.thread(thread)?.mutation_version;
            db.pause_turn(turn.id, None, resume_at, None, version)?;
            return Ok(());
        }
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
    // The "18ms" of image 3's card (#137).
    db.record_tool_duration(turn.id, "t7", 18)?;
    let version = db.thread(thread)?.mutation_version;
    let state = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    db.close_turn(turn.id, None, state, None, version)?;
    Ok(())
}

/// The rail of the person's messages (#137): a thread of three questions, each with a long answer,
/// the first bookmarked, scrolled to the second by a click on its dash, and then the card of the
/// second dash, with the summary of its turn (#171). It comes last: the new thread would change the
/// screens before it.
fn rail_screen(
    cx: &mut VisualTestAppContext,
    window: WindowHandle<TramaWindow>,
    host: &Arc<Host>,
    seeded: &Seeded,
    out: &Path,
) -> Result<()> {
    let mut db = Db::open(&host.runtime().instance().database(), SystemClock)?;
    let thread = db
        .create_thread(seeded.cortex, Some("Release checklist"))?
        .id;
    let answer = (1..=24)
        .map(|step| format!("Step {step}: check the release notes, the tags and the build."))
        .collect::<Vec<_>>()
        .join("\n\n");
    for (index, question) in [
        "What is left before the release?",
        "Which of these can wait?",
        "Write the checklist for tomorrow.",
    ]
    .into_iter()
    .enumerate()
    {
        let version = db.thread(thread)?.mutation_version;
        let model = ModelRef::new("anthropic", "kimi-for-coding");
        let Some((turn, message)) = db
            .submit_prompt(thread, vec![text(question)], model, version)?
            .turn()
        else {
            return Err("the sample thread had a turn open".into());
        };
        let version = db.thread(thread)?.mutation_version;
        db.advance_turn(turn.id, TurnState::Streaming, None, version)?;
        agent(&mut db, thread, turn.id, vec![text(&answer)])?;
        let version = db.thread(thread)?.mutation_version;
        let state = TurnState::Completed {
            stop: StopReason::EndTurn,
        };
        db.close_turn(turn.id, None, state, None, version)?;
        if index == 0 {
            db.toggle_message_bookmark(thread, message.id)?;
        }
        if index == 1 {
            db.save_turn_summary(
                thread,
                turn.id,
                "The user asked which release steps can wait, and the agent listed the tags and \
                 the build notes as the steps that can move to the next day.",
            )?;
        }
    }
    drop(db);
    window.update(cx, |window, _, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.open_when_listed(thread, cx));
    })?;
    wait(cx, window, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let view = view.read(cx);
            let store = view.store().read(cx);
            store.thread() == thread && store.loaded() && view.rail_messages().len() == 3
        })
    })?;
    window.update(cx, |window, native, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.jump_to_message(1, native, cx));
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("transcript-rail.png"))?;
    // The card of the second message, as the mouse on its dash opens it (#171).
    window.update(cx, |window, _, cx| {
        if let Some(view) = window.thread_view() {
            view.update(cx, |view, cx| view.hover_rail_marker(Some(1), cx));
        }
    })?;
    wait(cx, window, |_, _| true)?;
    save(cx, window, &out.join("transcript-rail-card.png"))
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

/// The runtime's options for the sample instance: a temporary home, the key in memory, Anthropic
/// on the local fake server and no reading of the real machine.
fn options(
    dir: &Path,
    server: &TestServer,
    subscriptions: &Subscriptions,
    keys: &keys::MemoryKey,
) -> Options {
    let base_url = server.base_url();
    Options::default()
        .with_home(dir.join("home"))
        .with_system_root(dir.join("system"))
        .with_key_source(keys.clone())
        // The "ChatGPT Subscription" and "Grok" sources of the model selector (#226).
        .with_setting(
            "providers.chatgpt.base_url",
            subscriptions.chatgpt.base_url(),
        )
        .with_setting("providers.grok.base_url", subscriptions.grok.base_url())
        .with_machine_sampler(machine::FakeMachine::default())
        .with_env(move |name| match name {
            "ANTHROPIC_API_KEY" => Some("sample-key".to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            _ => None,
        })
        // The inline terminal's shell, with a plain prompt and nothing of the person's machine.
        .with_env_vars([("PATH", "/usr/bin:/bin"), ("PS1", "$ ")])
        .with_setting("terminal.shell", "/bin/sh")
}

/// The app's host on the instance, with Anthropic on `server` and the two subscriptions signed in
/// on their own fake servers, which live as long as the returned [`Subscriptions`].
fn open_host(
    instance: Instance,
    dir: &Path,
    server: &TestServer,
    tokio: &tokio::runtime::Runtime,
) -> Result<(Arc<Host>, Subscriptions)> {
    let subscriptions = Subscriptions::start(tokio);
    let keys = keys::MemoryKey::empty();
    let host = Arc::new(Host::open(
        instance,
        options(dir, server, &subscriptions, &keys),
    )?);
    Subscriptions::sign_in(host.runtime().instance(), &keys)?;
    Ok((host, subscriptions))
}

/// The fake Codex backend of the `ChatGPT` subscription and the fake Grok proxy, each with the
/// models it lists, for the sources of the model selector (#226).
struct Subscriptions {
    chatgpt: TestServer,
    grok: TestServer,
}

impl Subscriptions {
    fn start(tokio: &tokio::runtime::Runtime) -> Self {
        let chatgpt = tokio.block_on(TestServer::start());
        let grok = tokio.block_on(TestServer::start());
        let listed = |slug: &str, name: &str, priority: i32| {
            json!({
                "slug": slug, "display_name": name, "visibility": "list", "priority": priority,
                "default_reasoning_level": "medium",
                "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "medium" }],
                "context_window": 372_000,
            })
        };
        chatgpt.always(
            "GET",
            "/models",
            Reply::json(
                200,
                json!({ "models": [
                    listed("gpt-5.6-sol", "GPT-5.6 Sol", 1),
                    listed("gpt-5.6-terra", "GPT-5.6 Terra", 2),
                ] }),
            ),
        );
        grok.always(
            "GET",
            "/models",
            Reply::json(
                200,
                json!({ "data": [
                    { "model": "grok-4.7", "name": "Grok 4.7", "apiBackend": "responses",
                      "contextWindow": 512_000 },
                    { "model": "grok-4.6", "name": "Grok 4.6", "apiBackend": "responses",
                      "contextWindow": 256_000 },
                ] }),
            ),
        );
        Self { chatgpt, grok }
    }

    /// Keeps a login of each account in the instance, as `trama auth login` does.
    fn sign_in(instance: &Instance, keys: &keys::MemoryKey) -> Result<()> {
        let credentials = Credentials::new(instance.dir(), keys.clone());
        let expires = Timestamp::from_millis(SystemClock.now().as_millis() + 3_600_000);
        for (provider, access) in [
            (ProviderId::ChatGpt, "sample-chatgpt-access"),
            (ProviderId::Grok, "sample-grok-access"),
        ] {
            let tokens = OAuthTokens::new("sample-refresh").with_access(access, Some(expires));
            credentials
                .set(&provider, Credential::OAuth(tokens))
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

/// The model the fake server lists.
fn model() -> Value {
    json!({
        "type": "model", "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5",
        "created_at": "2026-10-01T00:00:00Z", "max_input_tokens": 1_000_000, "max_tokens": 32_000,
        "capabilities": {
            "thinking": {"supported": true, "types": {
                "enabled": {"supported": false}, "adaptive": {"supported": true},
            }},
            "effort": {
                "supported": true, "low": {"supported": true}, "medium": {"supported": true},
                "high": {"supported": true}, "xhigh": {"supported": true},
                "max": {"supported": true},
            },
        },
    })
}

/// An event of the Messages API stream.
fn event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// The agent's call of the merge tool, which asks the person before it runs.
fn merge_call() -> Reply {
    let message = json!({
        "id": "msg_1", "type": "message", "role": "assistant", "content": [],
        "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
        "usage": { "input_tokens": 12, "output_tokens": 1 },
    });
    let tool =
        json!({ "type": "tool_use", "id": "toolu_1", "name": "merge_checkout", "input": {} });
    Reply::sse(
        event(
            "message_start",
            &json!({ "type": "message_start", "message": message }),
        ) + &event(
            "content_block_start",
            &json!({ "type": "content_block_start", "index": 0, "content_block": tool }),
        ) + &event(
            "content_block_delta",
            &json!({ "type": "content_block_delta", "index": 0,
                     "delta": { "type": "input_json_delta", "partial_json": "{}" } }),
        ) + &event(
            "content_block_stop",
            &json!({ "type": "content_block_stop", "index": 0 }),
        ) + &event(
            "message_delta",
            &json!({ "type": "message_delta",
                     "delta": { "stop_reason": "tool_use", "stop_sequence": null },
                     "usage": { "output_tokens": 3 } }),
        ) + &event("message_stop", &json!({ "type": "message_stop" })),
    )
}
