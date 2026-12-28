//! Dragging the projects of the sidebar to order them (B8 of #164, `m6-reference-shell.md` §5.3
//! and §5.7), as the reference's `DraggedProject` and `move_project`: the order is kept in
//! `thread_list.project_order`.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use trama_app::TramaWindow;
use trama_app::sidebar::{REREAD_INTERVAL, Row};
use trama_app::sidebar_data::{Project, SidebarData};
use trama_app::sidebar_settings::SidebarSettings;
use trama_app::thread_list::{self, ThreadListSettings};
use trama_core::{FixedClock, Timestamp, WorkspaceId};

use crate::common::{Env, bounds, shows, until};

fn project(id: WorkspaceId) -> Project {
    Project {
        id,
        name: "project".to_owned(),
        threads: Vec::new(),
    }
}

/// The projects of the "Projects" section, in order.
fn arranged(data: &SidebarData, order: Vec<WorkspaceId>) -> Vec<WorkspaceId> {
    let settings = ThreadListSettings {
        project_order: order,
        ..ThreadListSettings::default()
    };
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();
    thread_list::sections(data, &settings, None, None, &now)
        .into_iter()
        .flat_map(|section| section.blocks)
        .filter_map(|block| block.project.map(|(id, _)| id))
        .collect()
}

#[test]
fn a_project_outside_the_dragged_order_comes_first_in_its_own_order() {
    let [newest, newer, first, second] = [(); 4].map(|()| WorkspaceId::new());
    let data = SidebarData {
        projects: [newest, second, newer, first].map(project).into(),
        ..SidebarData::default()
    };

    assert_eq!(arranged(&data, Vec::new()), [newest, second, newer, first]);
    let gone = WorkspaceId::new();
    assert_eq!(
        arranged(&data, vec![first, gone, second]),
        [newest, newer, first, second]
    );
}

#[test]
fn the_project_order_is_kept_in_the_settings_file_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("instance").join("settings.json");
    let mut settings = SidebarSettings::load(file.clone());
    let order = [WorkspaceId::new(), WorkspaceId::new()];
    assert!(settings.list.project_order.is_empty());

    let shown = [order[1], order[0]];
    settings.move_project(&shown, &shown, order[0], 0);

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        saved["thread_list"]["project_order"],
        serde_json::json!([order[0].to_string(), order[1].to_string()])
    );
    assert_eq!(
        SidebarSettings::load(file.clone()).list.project_order,
        order
    );

    fs::write(
        &file,
        format!(
            r#"{{"thread_list":{{"project_order":["junk","{0}","{0}"]}}}}"#,
            order[1]
        ),
    )
    .unwrap();
    assert_eq!(SidebarSettings::load(file).list.project_order, [order[1]]);
}

/// An instance with a fixed clock, so the projects opened later are the newer ones.
struct Projects {
    env: Env,
    clock: Arc<FixedClock>,
}

impl Projects {
    fn new() -> Self {
        let clock = Arc::new(FixedClock::at(Timestamp::from_millis(1_800_000_000_000)));
        let env = Env::with(|options| options.with_clock(Arc::clone(&clock)));
        Self { env, clock }
    }

    /// Opens the directory `name` as a workspace.
    fn open(&self, name: &str) -> WorkspaceId {
        self.clock.advance(1_000);
        let dir = self.env.dir.path().join(name);
        fs::create_dir_all(&dir).unwrap();
        let runtime = self.env.runtime().clone();
        self.env
            .tokio
            .block_on(
                self.env
                    .host
                    .spawn(async move { runtime.open_workspace(dir).await.unwrap() }),
            )
            .unwrap()
            .opened
            .workspace
            .id
    }
}

fn shown(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<WorkspaceId> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .iter()
            .filter_map(|row| match row {
                Row::Project { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    })
}

/// A point of the project's row, above or below its middle.
fn half(cx: &mut VisualTestContext, project: WorkspaceId, lower: bool) -> Point<Pixels> {
    let row = bounds(cx, format!("project-{project}"));
    let quarter = row.size.height / 4.;
    let y = if lower { quarter } else { -quarter };
    point(row.center().x, row.center().y + y)
}

/// Drags the project's row over `target`, holding the button.
fn drag(cx: &mut VisualTestContext, project: WorkspaceId, target: Point<Pixels>) {
    let from = bounds(cx, format!("project-{project}")).center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x + gpui::px(8.), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn drop_at(cx: &mut VisualTestContext, target: Point<Pixels>) {
    cx.simulate_mouse_up(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn saved(env: &Env) -> SidebarSettings {
    SidebarSettings::load(env.settings_file())
}

#[gpui::test]
fn dragging_a_project_orders_the_projects_and_keeps_the_order(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta, gamma] = ["alpha", "beta", "gamma"].map(|name| projects.open(name));
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{alpha}")));
    assert_eq!(shown(&window, cx), [gamma, beta, alpha]);

    let below_alpha = half(cx, alpha, true);
    drag(cx, gamma, below_alpha);
    let line = bounds(cx, "project-drop-line".to_owned());
    let alpha_row = bounds(cx, format!("project-{alpha}"));
    assert!((line.center().y - alpha_row.bottom()).abs() < gpui::px(3.));
    drop_at(cx, below_alpha);

    assert_eq!(shown(&window, cx), [beta, alpha, gamma]);
    assert!(!shows(cx, "project-drop-line".to_owned()));
    assert_eq!(
        saved(&projects.env).list.project_order,
        [beta, alpha, gamma]
    );
    assert_eq!(
        saved(&projects.env).list.sort_by,
        ThreadListSettings::default().sort_by,
        "the order of the threads is left as it was"
    );
    assert!(
        !saved(&projects.env).is_collapsed(&gamma.to_string()),
        "a drag is not a click"
    );

    let above_beta = half(cx, beta, false);
    drag(cx, gamma, above_beta);
    drop_at(cx, above_beta);
    assert_eq!(shown(&window, cx), [gamma, beta, alpha]);

    let delta = projects.open("delta");
    projects.open("alpha");
    until(cx, |cx| {
        cx.executor().advance_clock(REREAD_INTERVAL);
        shows(cx, format!("project-{delta}"))
    });
    assert_eq!(shown(&window, cx), [delta, gamma, beta, alpha]);
}

#[gpui::test]
fn a_project_removed_from_the_sidebar_keeps_its_place_in_the_order(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta, gamma] = ["alpha", "beta", "gamma"].map(|name| projects.open(name));
    fs::write(
        projects.env.settings_file(),
        format!(r#"{{"thread_list":{{"hidden_projects":["{beta}"]}}}}"#),
    )
    .unwrap();
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{alpha}")));
    assert_eq!(shown(&window, cx), [gamma, alpha]);

    let above_gamma = half(cx, gamma, false);
    drag(cx, alpha, above_gamma);
    drop_at(cx, above_gamma);

    assert_eq!(shown(&window, cx), [alpha, gamma]);
    assert_eq!(
        saved(&projects.env).list.project_order,
        [alpha, gamma, beta]
    );
}

#[gpui::test]
fn a_project_dropped_away_from_the_projects_stays_where_it_was(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta] = ["alpha", "beta"].map(|name| projects.open(name));
    let thread = projects.env.without_project();
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{thread}")));

    let loose = bounds(cx, format!("thread-{thread}")).center();
    drag(cx, beta, loose);
    assert!(!shows(cx, "project-drop-line".to_owned()));
    let valid = half(cx, alpha, true);
    cx.simulate_mouse_move(valid, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(shows(cx, "project-drop-line".to_owned()));
    drop_at(cx, loose);

    assert_eq!(shown(&window, cx), [beta, alpha]);
    assert!(saved(&projects.env).list.project_order.is_empty());
}

fn scroll_project_to(cx: &mut VisualTestContext, project: WorkspaceId, top: Pixels) {
    let row = bounds(cx, format!("project-{project}"));
    let list = bounds(cx, "sidebar-list".to_owned());
    cx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.), top - row.top())),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(
        bounds(cx, format!("project-{project}")).top(),
        top,
        "row {row:?} before scrolling in {list:?}"
    );
}

fn open_scrollable_projects<'a>(
    projects: &Projects,
    cx: &'a mut TestAppContext,
) -> (
    Vec<WorkspaceId>,
    Entity<TramaWindow>,
    &'a mut VisualTestContext,
) {
    let mut ids: Vec<_> = (0..16)
        .map(|index| projects.open(&format!("project-{index}")))
        .collect();
    ids.reverse();
    let (window, cx) = projects.env.open(cx);
    cx.simulate_resize(size(px(1000.), px(360.)));
    until(cx, |cx| shows(cx, format!("project-{}", ids[0])));
    assert_eq!(shown(&window, cx), ids);
    (ids, window, cx)
}

#[gpui::test]
fn sidebar_project_drop_uses_the_slot_after_scrolling_without_a_mouse_move(
    cx: &mut TestAppContext,
) {
    let projects = Projects::new();
    let (mut ids, window, cx) = open_scrollable_projects(&projects, cx);
    let source = ids[0];
    let old = bounds(cx, format!("project-{}", ids[2]));
    let target = half(cx, ids[2], false);
    drag(cx, source, target);
    assert!(shows(cx, "project-drop-line".to_owned()));

    scroll_project_to(cx, ids[5], old.top());
    assert_eq!(target, half(cx, ids[5], false));
    drop_at(cx, target);

    ids.remove(0);
    ids.insert(4, source);
    assert_eq!(shown(&window, cx), ids);
    assert_eq!(saved(&projects.env).list.project_order, ids);
}

#[gpui::test]
fn sidebar_project_drop_accepts_the_row_below_a_pushed_header(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let (mut ids, window, cx) = open_scrollable_projects(&projects, cx);
    let source = ids[0];
    let destination = ids[3];
    let list = bounds(cx, "sidebar-list".to_owned());
    let initial = half(cx, ids[2], false);
    drag(cx, source, initial);
    scroll_project_to(cx, destination, list.top() + px(9.));
    let pinned = bounds(cx, "sticky-section-header".to_owned());
    let target = half(cx, destination, false);
    assert!(pinned.top() < list.top());
    assert!(pinned.bottom() < target.y && target.y < list.top() + px(27.));

    cx.simulate_mouse_move(target, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let line = bounds(cx, "project-drop-line".to_owned());
    assert!((line.center().y - (list.top() + px(9.))).abs() < px(1.));
    drop_at(cx, target);

    ids.remove(0);
    ids.insert(2, source);
    assert_eq!(shown(&window, cx), ids);
}

#[gpui::test]
fn sidebar_project_drop_applies_to_the_order_edited_during_the_drag(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta, gamma] = ["alpha", "beta", "gamma"].map(|name| projects.open(name));
    let absent = WorkspaceId::new();
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{alpha}")));
    let target = half(cx, alpha, true);
    drag(cx, gamma, target);
    fs::write(
        projects.env.settings_file(),
        format!(
            r#"{{"thread_list":{{"project_order":["{gamma}","{alpha}","{absent}","{beta}"]}}}}"#
        ),
    )
    .unwrap();
    assert_eq!(shown(&window, cx), [gamma, beta, alpha]);

    drop_at(cx, target);

    assert_eq!(
        saved(&projects.env).list.project_order,
        [alpha, gamma, absent, beta]
    );
    assert_eq!(shown(&window, cx), [alpha, gamma, beta]);
}

#[gpui::test]
fn sidebar_project_drop_keeps_the_current_order_when_saving_fails(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta] = ["alpha", "beta"].map(|name| projects.open(name));
    let file = projects.env.settings_file();
    fs::write(
        &file,
        format!(r#"{{"thread_list":{{"project_order":["{beta}","{alpha}"]}}}}"#),
    )
    .unwrap();
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{alpha}")));
    let target = half(cx, alpha, true);
    drag(cx, beta, target);
    fs::rename(&file, file.with_extension("bak")).unwrap();
    fs::create_dir(&file).unwrap();

    drop_at(cx, target);

    assert_eq!(shown(&window, cx), [beta, alpha]);
    assert!(!shows(cx, "project-drop-line".to_owned()));
    assert!(file.is_dir());
}

#[gpui::test]
fn sidebar_project_drop_in_place_leaves_the_settings_file_untouched(cx: &mut TestAppContext) {
    let projects = Projects::new();
    let [alpha, beta, gamma] = ["alpha", "beta", "gamma"].map(|name| projects.open(name));
    let file = projects.env.settings_file();
    let before = format!(
        r#"{{"thread_list":{{"hidden_projects":["{beta}"],"project_order":["{gamma}","{beta}","{alpha}"]}}}}"#
    );
    fs::write(&file, &before).unwrap();
    let (window, cx) = projects.env.open(cx);
    until(cx, |cx| shows(cx, format!("project-{alpha}")));
    let target = half(cx, alpha, false);
    drag(cx, gamma, target);
    assert!(shows(cx, "project-drop-line".to_owned()));

    drop_at(cx, target);

    assert_eq!(shown(&window, cx), [gamma, alpha]);
    assert_eq!(fs::read_to_string(file).unwrap(), before);
}
