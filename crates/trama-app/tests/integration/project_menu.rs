//! The project row of the sidebar and the actions of a whole list (#160), as the reference's
//! print 8 of 28/11 and `m6-reference-shell.md` §5.3 and §5.8: on hover the row shows "…" and +;
//! the "…" menu has "Mark All as Unread", "Archive All", "Rename in Sidebar" and "Remove from
//! Sidebar"; a removed project comes back from "All Projects" in the Projects submenu of the filter menu, and with every
//! project removed the list says "All projects removed". Pinned has "Unpin All", and Archive
//! "Unarchive All".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::Row;
use trama_core::{TagColor, ThreadId, WorkspaceId};

use crate::common::{Env, answer, bounds, shows, until};

fn add_project(env: &Env, dir: PathBuf) -> WorkspaceId {
    std::fs::create_dir_all(&dir).unwrap();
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

/// Moves the mouse over the row, which shows its buttons, and clicks the button.
fn click_on_hover(cx: &mut VisualTestContext, row: &str, button: &str) {
    until(cx, |cx| shows(cx, row.to_owned()));
    let over = bounds(cx, row.to_owned()).center();
    cx.simulate_mouse_move(over, None, Modifiers::none());
    click(cx, button);
}

fn settings(env: &Env) -> serde_json::Value {
    let text = std::fs::read_to_string(env.settings_file()).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
}

fn project_rows(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Vec<(WorkspaceId, String)> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Project { id, name } => Some((id, name)),
                _ => None,
            })
            .collect()
    })
}

fn archived(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .data()
            .archived
            .iter()
            .map(|row| row.id)
            .collect()
    })
}

/// The names of the workspaces as the runtime keeps them.
fn workspace_names(env: &Env) -> Vec<String> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.instance_threads().await.unwrap() }),
        )
        .unwrap()
        .projects
        .into_iter()
        .map(|project| project.workspace.name)
        .collect()
}

fn pinned(env: &Env, thread: ThreadId) -> bool {
    env.summary_anywhere(thread).pinned
}

#[gpui::test]
fn the_project_menu_marks_the_threads_unread_renames_and_archives_them(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.server.reply(answer("Done."));
    let first = env.answered("Fix the parser");
    let second = env.answered("Fix the lexer");
    env.seen(first);
    env.seen(second);
    let project = env.summary(first).thread.workspace_id;
    let original_name = workspace_names(&env).remove(0);
    let alias = project.to_string().to_ascii_uppercase();
    std::fs::write(
        env.settings_file(),
        serde_json::json!({ "sidebar": { "project_names": { (alias): "Old name" } } }).to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    let row = format!("project-{project}");
    until(cx, |cx| {
        project_rows(&window, cx) == [(project, "Old name".to_owned())]
    });

    click_on_hover(cx, &row, &format!("project-actions-{project}"));
    until(cx, |cx| shows(cx, "sidebar-project-menu".to_owned()));
    for item in [
        "project-menu-mark-all-unread",
        "project-menu-archive-all",
        "project-menu-rename",
        "project-menu-remove",
    ] {
        assert!(shows(cx, item.to_owned()), "{item}");
    }
    // "New Thread in…" is the right click's; the "…" menu is the print's.
    assert!(!shows(cx, "project-menu-new-thread".to_owned()));

    click(cx, "project-menu-mark-all-unread");
    until(cx, |_| env.is_unread(first) && env.is_unread(second));
    until(cx, |cx| !shows(cx, "sidebar-project-menu".to_owned()));

    // "Rename in Sidebar" changes only the name shown, kept in the settings.
    click_on_hover(cx, &row, &format!("project-actions-{project}"));
    click(cx, "project-menu-rename");
    until(cx, |cx| shows(cx, format!("project-rename-{project}")));
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Cortex");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        project_rows(&window, cx) == [(project, "Cortex".to_owned())]
    });
    assert_eq!(
        settings(&env).pointer(&format!("/sidebar/project_names/{project}")),
        Some(&serde_json::json!("Cortex"))
    );
    assert!(workspace_names(&env).iter().all(|name| name != "Cortex"));

    // A blank name gives the project its own name back.
    click_on_hover(cx, &row, &format!("project-actions-{project}"));
    click(cx, "project-menu-rename");
    until(cx, |cx| shows(cx, format!("project-rename-{project}")));
    cx.simulate_keystrokes("cmd-a backspace enter");
    until(cx, |cx| {
        project_rows(&window, cx) == [(project, original_name.clone())]
    });
    assert_eq!(
        settings(&env).pointer("/sidebar/project_names"),
        Some(&serde_json::json!({}))
    );

    click_on_hover(cx, &row, &format!("project-actions-{project}"));
    click(cx, "project-menu-archive-all");
    until(cx, |cx| {
        let gone = archived(&window, cx);
        gone.contains(&first) && gone.contains(&second)
    });
}

#[gpui::test]
fn the_plus_of_the_project_row_starts_a_thread_in_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let (window, cx) = env.open(cx);

    click_on_hover(
        cx,
        &format!("project-{project}"),
        &format!("project-new-thread-{project}"),
    );
    until(cx, |cx| {
        window.read_with(cx, |window, _| window.thread_view().is_some())
    });
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .sidebar()
                .read(cx)
                .data()
                .projects
                .iter()
                .any(|listed| listed.id == project && listed.threads.len() == 1)
        })
    });
}

#[gpui::test]
fn a_removed_project_hides_and_comes_back_from_all_projects(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = add_project(&env, env.project());
    let other = add_project(&env, env.dir.path().join("other"));
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{other}")));

    click_on_hover(
        cx,
        &format!("project-{project}"),
        &format!("project-actions-{project}"),
    );
    click(cx, "project-menu-remove");
    until(cx, |cx| !shows(cx, format!("project-{project}")));
    assert_eq!(
        project_rows(&window, cx)
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [other]
    );
    assert_eq!(
        settings(&env).pointer("/thread_list/hidden_projects"),
        Some(&serde_json::json!([project.to_string()]))
    );

    // The right click opens the same menu, with "New Thread in…" too.
    let at = bounds(cx, format!("project-{other}")).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "project-menu-new-thread".to_owned()));
    click(cx, "project-menu-remove");
    until(cx, |cx| shows(cx, "projects-removed".to_owned()));
    assert!(project_rows(&window, cx).is_empty());

    // The filter menu lists the projects under "All Projects".
    click_on_hover(cx, "section-projects", "thread-list-filter");
    click(cx, "filter-projects");
    until(cx, |cx| shows(cx, "filter-all-projects".to_owned()));
    assert!(shows(cx, format!("filter-project-{project}")));
    click(cx, &format!("filter-project-{other}"));
    until(cx, |cx| {
        shows(cx, format!("filter-project-{other}-checked"))
    });
    until(cx, |cx| shows(cx, format!("project-{other}")));
    assert!(!shows(cx, "projects-removed".to_owned()));
    click(cx, &format!("filter-project-{other}-checked"));
    until(cx, |cx| shows(cx, "projects-removed".to_owned()));
    assert_eq!(
        settings(&env).pointer("/thread_list/hidden_projects"),
        Some(&serde_json::json!([project.to_string(), other.to_string()]))
    );
    click(cx, "filter-all-projects");
    until(cx, |cx| shows(cx, "filter-all-projects-checked".to_owned()));
    until(cx, |cx| shows(cx, format!("project-{project}")));
    assert_eq!(
        settings(&env).pointer("/thread_list/hidden_projects"),
        Some(&serde_json::json!([]))
    );
}

#[gpui::test]
fn pinned_unpins_all_and_archive_unarchives_all(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.server.reply(answer("Done."));
    let first = env.answered("Fix the parser");
    let second = env.answered("Fix the lexer");
    for thread in [first, second] {
        env.seen(thread);
        let runtime = env.runtime().clone();
        env.tokio
            .block_on(env.host.spawn(async move {
                runtime.set_thread_pinned(thread, true).await.unwrap();
            }))
            .unwrap();
    }
    std::fs::write(
        env.settings_file(),
        r#"{ "thread_list": { "group_by": "state" } }"#,
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    click_on_hover(cx, "section-pinned", "section-actions-pinned");
    click(cx, "section-menu-unpin-all");
    until(cx, |_| !pinned(&env, first) && !pinned(&env, second));
    until(cx, |cx| !shows(cx, "section-pinned".to_owned()));

    for thread in [first, second] {
        let runtime = env.runtime().clone();
        env.tokio
            .block_on(env.host.spawn(async move {
                runtime.archive_thread(thread).await.unwrap();
            }))
            .unwrap();
    }
    until(cx, |cx| archived(&window, cx).len() == 2);
    click_on_hover(cx, "section-archive", "section-actions-archive");
    click(cx, "section-menu-unarchive-all");
    until(cx, |cx| archived(&window, cx).is_empty());
    assert!(!shows(cx, "section-archive".to_owned()));
}

#[gpui::test]
fn unarchive_all_restores_only_the_threads_in_the_filtered_archive(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    env.server.reply(answer("Done."));
    let tagged = env.answered("Fix the parser");
    let untagged = env.answered("Fix the lexer");
    let runtime = env.runtime().clone();
    let tag = env.tokio.block_on(async {
        let tag = runtime
            .create_tag("Parser", TagColor::Orange)
            .await
            .unwrap();
        runtime.set_thread_tag(tagged, tag.id, true).await.unwrap();
        runtime.archive_thread(tagged).await.unwrap();
        runtime.archive_thread(untagged).await.unwrap();
        tag.id
    });
    std::fs::write(
        env.settings_file(),
        serde_json::json!({"thread_list": {"group_by": "state", "tags": [tag.to_string()]}})
            .to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    click_on_hover(cx, "section-archive", "section-actions-archive");
    click(cx, "section-menu-unarchive-all");
    until(cx, |cx| !shows(cx, "section-archive".to_owned()));
    assert_eq!(archived(&window, cx), [untagged]);
}
