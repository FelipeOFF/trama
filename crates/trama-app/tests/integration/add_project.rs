//! "Add Project" in the header of Projects (#216): the folder with `+` sits beside "New Thread"
//! and opens a menu with "Search projects…", the projects the sidebar
//! knows but does not list, "Open Git Project…" and "Clone Git Project…". The chevron sits beside
//! the label. A known project comes back to the sidebar with a new thread, "Open Git Project…"
//! adds the folder the system picks, and "Clone Git Project…" clones a repository into the managed
//! folder, or fetches the clone it already has, and adds it; a clone that fails says so and offers
//! "Copy Git error".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use tokio::io::AsyncReadExt as _;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use trama_app::TramaWindow;
use trama_app::sidebar::{
    ADD_PROJECT, CLONE_FAILED, CLONE_GIT_PROJECT, CLONING_PROJECT, COPY_GIT_ERROR,
    FETCHING_PROJECT, FINDING_PROJECTS, NO_PROJECTS_FOUND, OPEN_GIT_PROJECT, SEARCH_PROJECTS,
};
use trama_core::{ThreadId, WorkspaceId};

use crate::common::{Env, bounds, shows, until};

fn add_project(env: &Env, dir: PathBuf) -> WorkspaceId {
    fs::create_dir_all(&dir).unwrap();
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.open_workspace(dir).await.unwrap() }),
        )
        .unwrap()
        .opened
        .workspace
        .id
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// Moves the mouse over the header of Projects, which shows its buttons, and opens the menu.
fn open_menu(cx: &mut VisualTestContext) {
    until(cx, |cx| shows(cx, "section-projects".to_owned()));
    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "sidebar-add-project");
    until(cx, |cx| shows(cx, "header-open-git-project".to_owned()));
}

fn open_thread(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

/// The workspace of the open thread.
fn open_project(
    env: &Env,
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Option<WorkspaceId> {
    let thread = open_thread(window, cx)?;
    Some(env.summary(thread).thread.workspace_id)
}

fn hidden(window: &Entity<TramaWindow>, cx: &VisualTestContext, project: WorkspaceId) -> bool {
    window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).rows().iter().all(
            |row| !matches!(row, trama_app::sidebar::Row::Project { id, .. } if *id == project),
        )
    })
}

fn remove(window: &Entity<TramaWindow>, cx: &mut VisualTestContext, project: WorkspaceId) {
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .clone()
            .update(cx, |sidebar, cx| sidebar.remove_project(project, cx));
    });
    until(cx, |cx| hidden(window, cx, project));
}

/// Runs git in the repository, with an identity and no config of the machine.
fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A repository with a commit, as the remote of a clone, and its address.
fn remote(env: &Env, name: &str) -> (PathBuf, String) {
    let dir = fs::canonicalize(env.dir.path())
        .unwrap()
        .join("remotes")
        .join(name);
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("a.txt"), "one\n").unwrap();
    git(&dir, &["add", "a.txt"]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    let url = format!("file://{}", dir.display());
    (dir, url)
}

fn project_named(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
    name: &str,
) -> Option<WorkspaceId> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .projects
            .iter()
            .find(|project| project.name == name)
            .map(|project| project.id)
    })
}

#[gpui::test]
fn the_header_of_projects_adds_projects_and_has_a_chevron(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());

    assert!(shows(cx, "sidebar-add-project".to_owned()));
    assert!(shows(cx, "section-projects-chevron".to_owned()));
    assert!(shows(cx, "sidebar-new-thread-projects".to_owned()));
    assert_eq!(ADD_PROJECT, "Add Project");
    let chevron = bounds(cx, "section-projects-chevron".to_owned());
    let button = bounds(cx, "sidebar-add-project".to_owned());
    let filter = bounds(cx, "thread-list-filter".to_owned());
    assert!(
        chevron.right() < filter.origin.x && filter.right() <= button.origin.x,
        "the chevron beside the label, then the filter, then the folder with +"
    );

    // The button opens its menu and does not fold the section; the header still does.
    click(cx, "sidebar-add-project");
    until(cx, |cx| shows(cx, "header-open-git-project".to_owned()));
    assert!(shows(cx, format!("project-{project}")));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, "header-open-git-project".to_owned()));
    let label = bounds(cx, "section-projects".to_owned());
    cx.simulate_click(
        gpui::point(label.origin.x + gpui::px(20.), label.center().y),
        Modifiers::none(),
    );
    until(cx, |cx| !shows(cx, format!("project-{project}")));
    drop(window);
}

#[gpui::test]
fn the_filter_is_usable_while_add_project_is_open(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    open_menu(cx);
    cx.simulate_mouse_move(
        gpui::point(gpui::px(500.), gpui::px(300.)),
        None,
        Modifiers::none(),
    );
    click(cx, "thread-list-filter");

    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.sidebar().read(cx).filter_menu_open()
        })
    });
}

#[gpui::test]
fn the_menu_lists_the_removed_projects_then_open_and_clone(cx: &mut TestAppContext) {
    let env = Env::new();
    let visible = add_project(&env, env.project());
    let api = add_project(&env, env.dir.path().join("cortex-api"));
    let web = add_project(&env, env.dir.path().join("cortex-web"));
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{web}")));
    remove(&window, cx, api);
    remove(&window, cx, web);

    open_menu(cx);

    assert!(shows(cx, format!("header-add-project-{api}")));
    assert!(shows(cx, format!("header-add-project-{web}")));
    assert!(
        !shows(cx, format!("header-add-project-{visible}")),
        "the projects the sidebar lists are not offered"
    );
    let first = bounds(cx, format!("header-add-project-{api}"));
    let second = bounds(cx, format!("header-add-project-{web}"));
    let open = bounds(cx, "header-open-git-project".to_owned());
    let clone = bounds(cx, "header-clone-git-project".to_owned());
    assert!(
        first.origin.y.max(second.origin.y) < open.origin.y && open.origin.y < clone.origin.y,
        "the projects, then Open Git Project…, then Clone Git Project…"
    );
    assert_eq!(SEARCH_PROJECTS, "Search projects…");
    assert_eq!(OPEN_GIT_PROJECT, "Open Git Project…");
    assert_eq!(CLONE_GIT_PROJECT, "Clone Git Project…");

    // The search filters the projects and keeps the two entries.
    cx.simulate_input("web");
    until(cx, |cx| !shows(cx, format!("header-add-project-{api}")));
    assert!(shows(cx, format!("header-add-project-{web}")));
    assert!(shows(cx, "header-clone-git-project".to_owned()));
    cx.simulate_input("zzz");
    until(cx, |cx| shows(cx, "header-add-project-none".to_owned()));
    assert_eq!(NO_PROJECTS_FOUND, "No projects found");
    assert!(shows(cx, "header-open-git-project".to_owned()));
}

#[gpui::test]
fn without_removed_projects_the_menu_says_no_projects_found(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (_window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));

    open_menu(cx);

    assert!(shows(cx, "header-add-project-none".to_owned()));
    assert!(shows(cx, "header-clone-git-project".to_owned()));
}

#[gpui::test]
fn choosing_a_removed_project_brings_it_back_with_a_new_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let _visible = add_project(&env, env.project());
    let api = add_project(&env, env.dir.path().join("cortex-api"));
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{api}")));
    remove(&window, cx, api);
    // Folded too: the project opens when it comes back.
    open_menu(cx);

    click(cx, &format!("header-add-project-{api}"));

    until(cx, |cx| open_thread(&window, cx).is_some());
    assert_eq!(open_project(&env, &window, cx), Some(api));
    until(cx, |cx| !hidden(&window, cx, api));
    assert!(shows(cx, format!("project-{api}")));
    assert!(!shows(cx, "header-open-git-project".to_owned()));
}

#[gpui::test]
fn enter_chooses_the_first_project_that_matches(cx: &mut TestAppContext) {
    let env = Env::new();
    let _visible = add_project(&env, env.project());
    let api = add_project(&env, env.dir.path().join("cortex-api"));
    let web = add_project(&env, env.dir.path().join("cortex-web"));
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{web}")));
    remove(&window, cx, api);
    remove(&window, cx, web);
    open_menu(cx);

    cx.simulate_input("cortex-web");
    until(cx, |cx| !shows(cx, format!("header-add-project-{api}")));
    cx.simulate_keystrokes("enter");

    until(cx, |cx| open_thread(&window, cx).is_some());
    assert_eq!(open_project(&env, &window, cx), Some(web));
    assert!(hidden(&window, cx, api), "only the chosen one came back");
}

#[gpui::test]
fn restoring_a_project_reuses_its_empty_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let _visible = add_project(&env, env.project());
    let api = add_project(&env, env.dir.path().join("cortex-api"));
    let runtime = env.runtime().clone();
    let empty = env
        .tokio
        .block_on(async move { runtime.create_thread(api).await.unwrap().id });
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{api}")));
    remove(&window, cx, api);
    open_menu(cx);

    click(cx, &format!("header-add-project-{api}"));

    until(cx, |cx| !shows(cx, "header-open-git-project".to_owned()));
    until(cx, |cx| {
        !hidden(&window, cx, api) && open_thread(&window, cx) == Some(empty)
    });
}

#[gpui::test]
fn restoring_a_project_does_not_reuse_a_thread_with_a_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    let _visible = add_project(&env, env.project());
    let api = add_project(&env, env.dir.path().join("cortex-api"));
    let runtime = env.runtime().clone();
    let drafting = env
        .tokio
        .block_on(async move { runtime.create_thread(api).await.unwrap().id });
    let (window, cx) = env.open(cx);
    crate::common::open_thread(&window, drafting, cx);
    cx.simulate_input("Work in progress");
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).draft_text(cx) == "Work in progress")
        })
    });
    remove(&window, cx, api);
    open_menu(cx);

    click(cx, &format!("header-add-project-{api}"));

    until(cx, |cx| {
        open_thread(&window, cx).is_some_and(|thread| thread != drafting)
    });
    assert_eq!(open_project(&env, &window, cx), Some(api));
}

#[gpui::test]
fn open_git_project_adds_the_folder_the_system_picks(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    let folder = fs::canonicalize(env.dir.path()).unwrap().join("notes");
    fs::create_dir_all(&folder).unwrap();
    open_menu(cx);

    click(cx, "header-open-git-project");
    until(cx, |cx| cx.did_prompt_for_paths());
    let picked = folder;
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![picked])
    });

    until(cx, |cx| open_thread(&window, cx).is_some());
    let added = open_project(&env, &window, cx).unwrap();
    assert_ne!(added, project);
    until(cx, |cx| project_named(&window, cx, "notes") == Some(added));
    assert!(shows(cx, format!("project-{added}")));
}

#[gpui::test]
fn open_project_shortcut_selects_a_thread_in_the_picked_project(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(crate::common::answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{thread}")));

    cx.simulate_keystrokes("cmd-o");
    until(cx, |cx| cx.did_prompt_for_paths());
    let folder = env.project();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![folder])
    });

    until(cx, |cx| open_thread(&window, cx) == Some(thread));
}

#[gpui::test]
fn open_project_shortcut_creates_a_thread_for_a_new_folder(cx: &mut TestAppContext) {
    let env = Env::new();
    let folder = env.project();
    let (window, cx) = env.open(cx);
    until(cx, |cx| {
        shows(cx, "empty-state-open-git-project".to_owned())
    });

    cx.simulate_keystrokes("cmd-o");
    until(cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![folder]));

    until(cx, |cx| open_thread(&window, cx).is_some());
}

#[gpui::test]
fn a_folder_that_cannot_be_added_says_why(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (_window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    let file = fs::canonicalize(env.dir.path()).unwrap().join("a-file");
    fs::write(&file, "not a folder").unwrap();
    open_menu(cx);

    click(cx, "header-open-git-project");
    until(cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![file]));

    until(cx, |cx| shows(cx, "thread-notice".to_owned()));
    click(cx, "dialog-cancel");
    until(cx, |cx| !shows(cx, "thread-notice".to_owned()));
}

#[gpui::test]
fn clone_git_project_clones_the_repository_and_adds_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (_, url) = remote(&env, "cortex-infra.git");
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    open_menu(cx);

    click(cx, "header-clone-git-project");
    until(cx, |cx| shows(cx, "clone-project-modal".to_owned()));
    assert!(!shows(cx, "header-open-git-project".to_owned()));
    assert!(window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).clone_modal_open()
    }));
    // Nothing to clone: ↩ does nothing.
    cx.simulate_keystrokes("enter");
    assert!(!shows(cx, "clone-project-status".to_owned()));

    cx.simulate_input(&url);
    cx.simulate_keystrokes("enter");

    until(cx, |cx| open_thread(&window, cx).is_some());
    let added = open_project(&env, &window, cx).unwrap();
    assert_ne!(added, project);
    assert!(!shows(cx, "clone-project-modal".to_owned()));
    let cloned = env
        .runtime()
        .instance()
        .dir()
        .join("projects")
        .join("cortex-infra");
    assert_eq!(fs::read_to_string(cloned.join("a.txt")).unwrap(), "one\n");
    until(cx, |cx| {
        project_named(&window, cx, "cortex-infra") == Some(added)
    });
}

#[gpui::test]
fn cloning_again_fetches_the_clone_the_managed_folder_has(cx: &mut TestAppContext) {
    let env = Env::new();
    let other_thread = env.without_project();
    let project = add_project(&env, env.project());
    let (remote_dir, url) = remote(&env, "cortex-infra");
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    let clone = |cx: &mut VisualTestContext| {
        open_menu(cx);
        click(cx, "header-clone-git-project");
        until(cx, |cx| shows(cx, "clone-project-modal".to_owned()));
        cx.simulate_input(&url);
        cx.simulate_keystrokes("enter");
        until(cx, |cx| !shows(cx, "clone-project-modal".to_owned()));
    };
    clone(cx);
    until(cx, |cx| open_thread(&window, cx).is_some());
    let first = open_thread(&window, cx).unwrap();
    let added = open_project(&env, &window, cx).unwrap();
    click(cx, &format!("thread-{other_thread}"));
    until(cx, |cx| open_thread(&window, cx) == Some(other_thread));

    fs::write(remote_dir.join("b.txt"), "two\n").unwrap();
    git(&remote_dir, &["add", "b.txt"]);
    git(&remote_dir, &["commit", "-q", "-m", "second"]);
    clone(cx);

    let managed = env.runtime().instance().dir().join("projects");
    assert!(managed.join("cortex-infra").is_dir());
    assert!(
        !managed.join("cortex-infra-2").exists(),
        "the same remote is fetched, not cloned again"
    );
    let log = Command::new("git")
        .args(["log", "--all", "--format=%s"])
        .current_dir(managed.join("cortex-infra"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&log.stdout).contains("second"));
    until(cx, |cx| {
        open_thread(&window, cx) == Some(first)
            && project_named(&window, cx, "cortex-infra") == Some(added)
    });
}

#[gpui::test]
fn the_modal_says_what_it_is_doing_and_a_failed_clone_offers_the_git_error(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    open_menu(cx);
    click(cx, "header-clone-git-project");
    until(cx, |cx| shows(cx, "clone-project-modal".to_owned()));
    let missing = fs::canonicalize(env.dir.path()).unwrap().join("nothing");
    let sidebar = window.read_with(cx, |window, _| window.sidebar().clone());
    let address = format!("file://{}", missing.display());
    cx.update(|window, cx| {
        sidebar.update(cx, |sidebar, cx| {
            sidebar.set_clone_address(&address, window, cx);
        });
    });

    sidebar.update(cx, |sidebar, cx| {
        sidebar.start_clone(cx);
        assert_eq!(sidebar.clone_status(), Some(FINDING_PROJECTS));
    });
    until(cx, |cx| shows(cx, "copy-git-error".to_owned()));

    assert_eq!(
        sidebar.read_with(cx, |sidebar, _| sidebar.clone_status().map(str::to_owned)),
        Some(CLONE_FAILED.to_owned())
    );
    assert!(shows(cx, "clone-project-error".to_owned()));
    assert_eq!(COPY_GIT_ERROR, "Copy Git error");
    click(cx, "copy-git-error");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert!(
        copied.is_some_and(|text| !text.is_empty() && text != CLONE_FAILED),
        "the clipboard has what git said"
    );
    assert!(open_thread(&window, cx).is_none(), "nothing was added");

    // Cancel closes the modal; ⎋ does too.
    click(cx, "clone-project-cancel");
    until(cx, |cx| !shows(cx, "clone-project-modal".to_owned()));
    open_menu(cx);
    click(cx, "header-clone-git-project");
    until(cx, |cx| shows(cx, "clone-project-modal".to_owned()));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, "clone-project-modal".to_owned()));
}

/// Accepts Git's request but never sends a response. EOF proves the Git transport stopped.
fn waiting_remote(env: &Env) -> (String, oneshot::Receiver<()>, JoinHandle<()>) {
    let listener = env
        .tokio
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let url = format!("http://{}/cortex-infra.git", listener.local_addr().unwrap());
    let (connected, ready) = oneshot::channel();
    let waiting = env.tokio.spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut chunk = [0; 1024];
        assert_ne!(stream.read(&mut chunk).await.unwrap(), 0);
        connected.send(()).unwrap();
        while stream.read(&mut chunk).await.unwrap() != 0 {}
    });
    (url, ready, waiting)
}

fn start_waiting_git(
    window: &Entity<TramaWindow>,
    cx: &mut VisualTestContext,
    url: &str,
    status: &str,
    mut connected: oneshot::Receiver<()>,
) {
    open_menu(cx);
    click(cx, "header-clone-git-project");
    until(cx, |cx| shows(cx, "clone-project-modal".to_owned()));
    cx.simulate_input(url);
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        shows(cx, "clone-project-status".to_owned())
            && window.read_with(cx, |window, cx| {
                window.sidebar().read(cx).clone_status() == Some(status)
            })
    });
    until(cx, |_| connected.try_recv().is_ok());
}

#[gpui::test]
fn cancelling_while_cloning_stops_git_and_removes_the_partial_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (url, connected, transport) = waiting_remote(&env);
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    start_waiting_git(&window, cx, &url, CLONING_PROJECT, connected);

    click(cx, "clone-project-cancel");

    until(cx, |cx| !shows(cx, "clone-project-modal".to_owned()));
    until(cx, |_| transport.is_finished());
    env.tokio.block_on(transport).unwrap();
    let destination = env.runtime().clone_dir().unwrap().join("cortex-infra");
    until(cx, |_| !destination.exists());
    assert!(open_thread(&window, cx).is_none());
}

#[gpui::test]
fn closing_the_window_while_fetching_stops_git_and_keeps_the_project(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (_, source) = remote(&env, "cortex-infra");
    let clone = env.runtime().clone_dir().unwrap().join("cortex-infra");
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(clone.parent().unwrap(), &["clone", &source, "cortex-infra"]);
    let (url, connected, transport) = waiting_remote(&env);
    git(&clone, &["remote", "set-url", "origin", &url]);
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{project}")));
    start_waiting_git(&window, cx, &url, FETCHING_PROJECT, connected);

    cx.update(|window, _| window.remove_window());

    until(cx, |_| transport.is_finished());
    env.tokio.block_on(transport).unwrap();
    drop(window);
    assert!(clone.join("a.txt").is_file());
}
