//! The file pane's splits and zoom (#201), in the GPUI test context: the tab menu, the "Split
//! Pane" button and a tab dragged to an edge split the pane; taking the last tab out of a split
//! closes it; ⌘⇧K and ⌘ + arrow move the focus to the neighbor; ⇧Esc and the zoom button hide and
//! show the thread with the splits kept; the handle resizes; and the thread keeps its pane, which
//! comes back when it opens again and after a restart.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};
use trama_app::file_pane::{
    FilePane, LeafId, SPLIT_PANE, ZOOM_IN, ZOOM_OUT, split_pane_menu, tab_context_menu,
};
use trama_app::file_pane_state::{Checkouts, StoredItem, StoredLayout, StoredNode, StoredState};
use trama_app::pane_layout::{Axis, Node};
use trama_app::project_panel::{OpenFile, ProjectPanelEvent};
use trama_app::sidebar::SidebarEvent;
use trama_app::{LocalAccount, SplitPaneDown, SplitPaneLeft, ToggleProjectPanel, TramaWindow};
use trama_core::ThreadId;
use ui::ContextMenu;

use crate::common::{Env, PERSON, answer, bounds, open_thread, open_window, shows, until};
use crate::file_pane::{active_path, click, modifier, open_in_tree, open_tree, pane, write};

/// The entries of the tab menu and of the "Split Pane" menu.
const SPLIT_LEFT: usize = 0;
const SPLIT_RIGHT: usize = 1;
const SPLIT_DOWN: usize = 3;
const CLOSE: usize = 4;

fn the_pane(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<FilePane> {
    pane(window, cx).expect("the thread has a file pane")
}

fn leaves(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<LeafId> {
    the_pane(window, cx).read_with(cx, |pane, _| pane.leaves())
}

fn active_leaf(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> LeafId {
    the_pane(window, cx).read_with(cx, |pane, _| pane.active_leaf())
}

/// The paths of each leaf's tabs, left to right and top to bottom.
fn leaf_paths(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<Vec<String>> {
    the_pane(window, cx).read_with(cx, |pane, cx| {
        pane.leaves()
            .into_iter()
            .map(|leaf| {
                pane.leaf_files(leaf, cx)
                    .into_iter()
                    .map(|file| file.path.display().to_string())
                    .collect()
            })
            .collect()
    })
}

fn root_axis(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<Axis> {
    the_pane(window, cx).read_with(cx, |pane, _| match pane.layout() {
        Node::Split { axis, .. } => Some(*axis),
        Node::Leaf(_) => None,
    })
}

fn root_shares(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<f32> {
    the_pane(window, cx).read_with(cx, |pane, _| match pane.layout() {
        Node::Split { children, .. } => children.iter().map(|(_, share)| *share).collect(),
        Node::Leaf(_) => Vec::new(),
    })
}

/// Chooses the entry of the menu, counted among the enabled ones from the first.
fn choose(menu: &Entity<ContextMenu>, entry: usize, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        menu.update(cx, |menu, cx| {
            menu.select_first(&menu::SelectFirst, window, cx);
            for _ in 0..entry {
                menu.select_next(&menu::SelectNext, window, cx);
            }
            menu.confirm(&menu::Confirm, window, cx);
        });
    });
    cx.run_until_parked();
}

fn tab_menu(
    window: &Entity<TramaWindow>,
    leaf: LeafId,
    index: usize,
    cx: &mut VisualTestContext,
) -> Entity<ContextMenu> {
    let pane = the_pane(window, cx).downgrade();
    cx.update(|window, cx| tab_context_menu(pane, leaf, index, window, cx))
}

fn split_menu(
    window: &Entity<TramaWindow>,
    leaf: LeafId,
    cx: &mut VisualTestContext,
) -> Entity<ContextMenu> {
    let pane = the_pane(window, cx).downgrade();
    cx.update(|window, cx| split_pane_menu(pane, leaf, window, cx))
}

/// Whether the focus is in the leaf's active tab.
fn focused_in(window: &Entity<TramaWindow>, leaf: LeafId, cx: &mut VisualTestContext) -> bool {
    let pane = the_pane(window, cx);
    cx.update(|window, cx| {
        pane.read(cx)
            .leaf_active_tab(leaf)
            .is_some_and(|tab| tab.focus_handle(cx).contains_focused(window, cx))
    })
}

/// The pane the thread kept, as the database holds it.
fn kept(env: &Env, thread: ThreadId) -> Option<StoredLayout> {
    kept_state(env, thread).and_then(|state| state.layout)
}

/// What the thread kept, as the database holds it.
pub fn kept_state(env: &Env, thread: ThreadId) -> Option<StoredState> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.file_pane_state(thread).await }),
        )
        .unwrap()
        .unwrap()
        .as_deref()
        .and_then(StoredState::decode)
}

fn shares_of(layout: &StoredLayout) -> Vec<f32> {
    match &layout.root {
        StoredNode::Split { children, .. } => children.iter().map(|child| child.share).collect(),
        StoredNode::Leaf { .. } => Vec::new(),
    }
}

#[gpui::test]
fn the_tab_menu_and_the_split_button_open_the_tab_in_a_new_split(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    let first = active_leaf(&window, cx);

    // "Split Right" on a.txt: a.txt opens in a new split on the right, which takes the focus.
    let menu = tab_menu(&window, first, 0, cx);
    choose(&menu, SPLIT_RIGHT, cx);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    assert_eq!(
        leaf_paths(&window, cx),
        [vec!["a.txt", "b.txt"], vec!["a.txt"]]
    );
    assert_eq!(root_axis(&window, cx), Some(Axis::Horizontal));
    let right = leaves(&window, cx)[1];
    assert_eq!(active_leaf(&window, cx), right);
    assert!(focused_in(&window, right, cx));
    assert!(shows(cx, format!("file-pane-leaf-{}", right.id())));

    // The "Split Pane" button of the left split: "Split Left" opens its active tab, b.txt.
    assert!(shows(cx, "split-pane-menu-0".to_owned()));
    let menu = split_menu(&window, first, cx);
    choose(&menu, SPLIT_LEFT, cx);
    until(cx, |cx| leaves(&window, cx).len() == 3);
    assert_eq!(
        leaf_paths(&window, cx),
        [vec!["b.txt"], vec!["a.txt", "b.txt"], vec!["a.txt"]]
    );

    // The action splits the active split, down.
    cx.dispatch_action(SplitPaneDown);
    until(cx, |cx| leaves(&window, cx).len() == 4);
    assert_eq!(
        leaf_paths(&window, cx)[1],
        ["b.txt"],
        "under the first split"
    );
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("b.txt")));
}

#[gpui::test]
fn closing_the_last_tab_of_a_split_closes_the_split(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let first = active_leaf(&window, cx);
    let menu = tab_menu(&window, first, 0, cx);
    choose(&menu, SPLIT_DOWN, cx);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    assert_eq!(root_axis(&window, cx), Some(Axis::Vertical));
    let below = active_leaf(&window, cx);

    // ⌘W closes the split's only tab: the split goes, the first one takes the room and the focus.
    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| leaves(&window, cx).len() == 1);
    assert_eq!(leaves(&window, cx), [first]);
    assert_ne!(first, below);
    assert_eq!(leaf_paths(&window, cx), [vec!["a.txt"]]);
    assert!(focused_in(&window, first, cx));

    // The menu's Close on the last tab of the last split hides the pane.
    let menu = tab_menu(&window, first, 0, cx);
    choose(&menu, CLOSE, cx);
    until(cx, |cx| !shows(cx, "file-pane".to_owned()));
}

#[gpui::test]
fn the_remaining_splits_fill_the_available_width(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    for count in 2..=4 {
        cx.dispatch_action(SplitPaneLeft);
        until(cx, |cx| leaves(&window, cx).len() == count);
    }
    for count in [3, 2] {
        cx.simulate_keystrokes(&modifier(&(count + 2).to_string()));
        cx.simulate_keystrokes(&modifier("w"));
        until(cx, |cx| leaves(&window, cx).len() == count);
    }
    let right = leaves(&window, cx)[1];
    let right = bounds(cx, format!("file-pane-leaf-{}", right.id())).right();
    assert_eq!(right, bounds(cx, "file-pane".to_owned()).right());
}

#[gpui::test]
fn the_chord_moves_the_focus_to_the_split_in_the_direction(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let left = active_leaf(&window, cx);
    let menu = tab_menu(&window, left, 0, cx);
    choose(&menu, SPLIT_RIGHT, cx);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    let right = active_leaf(&window, cx);
    let menu = tab_menu(&window, right, 0, cx);
    choose(&menu, SPLIT_DOWN, cx);
    until(cx, |cx| leaves(&window, cx).len() == 3);
    let below = active_leaf(&window, cx);
    // left | right over below.

    cx.simulate_keystrokes(&format!("{} {}", modifier("shift-k"), modifier("up")));
    until(cx, |cx| active_leaf(&window, cx) == right);
    assert!(focused_in(&window, right, cx));
    cx.simulate_keystrokes(&format!("{} {}", modifier("shift-k"), modifier("left")));
    until(cx, |cx| active_leaf(&window, cx) == left);
    assert!(focused_in(&window, left, cx));
    // Nothing on the left of the left split.
    cx.simulate_keystrokes(&format!("{} {}", modifier("shift-k"), modifier("left")));
    cx.run_until_parked();
    assert_eq!(active_leaf(&window, cx), left);
    cx.simulate_keystrokes(&format!("{} {}", modifier("shift-k"), modifier("right")));
    until(cx, |cx| active_leaf(&window, cx) == right);
    cx.simulate_keystrokes(&format!("{} {}", modifier("shift-k"), modifier("down")));
    until(cx, |cx| active_leaf(&window, cx) == below);
    assert!(focused_in(&window, below, cx));
}

#[gpui::test]
fn the_zoom_hides_and_shows_the_thread_and_keeps_the_splits(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let first = active_leaf(&window, cx);
    let menu = tab_menu(&window, first, 0, cx);
    choose(&menu, SPLIT_RIGHT, cx);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    assert!(shows(cx, "thread-column".to_owned()));

    cx.simulate_keystrokes("shift-escape");
    until(cx, |cx| !shows(cx, "thread-column".to_owned()));
    assert!(the_pane(&window, cx).read_with(cx, |pane, _| pane.is_zoomed()));
    assert_eq!(leaves(&window, cx).len(), 2, "the splits stay");
    // The zoom shows once, at the top right: in the right split.
    let zoom = bounds(cx, "file-zoom".to_owned()).center();
    assert!(bounds(cx, "file-pane-leaf-1".to_owned()).contains(&zoom));
    assert!(!bounds(cx, "file-pane-leaf-0".to_owned()).contains(&zoom));

    cx.simulate_keystrokes("shift-escape");
    until(cx, |cx| shows(cx, "thread-column".to_owned()));
    assert_eq!(leaves(&window, cx).len(), 2);

    // The button zooms too; each split has its "Split Pane" button.
    click(cx, "file-zoom");
    until(cx, |cx| !shows(cx, "thread-column".to_owned()));
    click(cx, "file-zoom");
    until(cx, |cx| shows(cx, "thread-column".to_owned()));
    assert!(shows(cx, "split-pane-menu-0".to_owned()));
    assert!(shows(cx, "split-pane-menu-1".to_owned()));
    assert_ne!(ZOOM_IN, ZOOM_OUT);
    assert_eq!(SPLIT_PANE, "Split Pane");
}

#[gpui::test]
fn a_tab_dragged_to_an_edge_splits_the_pane(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");

    let tab = bounds(cx, "file-tab-a.txt".to_owned()).center();
    let leaf = bounds(cx, "file-pane-leaf-0".to_owned());
    let edge = point(leaf.right() - px(4.), leaf.center().y);
    cx.simulate_mouse_down(tab, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(tab.x + px(20.), tab.y + px(40.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(edge, MouseButton::Left, Modifiers::none());
    assert!(
        shows(cx, "file-pane-drop-0".to_owned()),
        "the half it would take"
    );
    cx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::none());
    until(cx, |cx| leaves(&window, cx).len() == 2);

    // The tab moved to the new split on the right.
    assert_eq!(leaf_paths(&window, cx), [vec!["b.txt"], vec!["a.txt"]]);
    assert_eq!(root_axis(&window, cx), Some(Axis::Horizontal));
    assert!(!shows(cx, "file-pane-drop-0".to_owned()));
}

#[gpui::test]
fn the_folded_file_column_reopens_with_its_splits(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    cx.dispatch_action(SplitPaneLeft);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    let width = bounds(cx, "file-pane".to_owned()).size.width;
    for reopen_with_key in [false, true] {
        drag_horizontally(cx, "file-column-resize-handle", f32::from(width) - 24.);
        until(cx, |cx| shows(cx, "folded-file-pane-rail".to_owned()));
        assert!(!shows(cx, "file-pane".to_owned()));
        if reopen_with_key {
            cx.simulate_keystrokes(&modifier("3"));
        } else {
            click(cx, "folded-file-pane-rail");
        }
        until(cx, |cx| shows(cx, "file-pane".to_owned()));
        assert_eq!(leaf_paths(&window, cx), [vec!["a.txt"], vec!["a.txt"]]);
    }
    let right = leaves(&window, cx)[1];
    assert!(focused_in(&window, right, cx));
}

/// Drags the first handle of the root split by the offset.
fn drag_handle(cx: &mut VisualTestContext, offset: f32) {
    drag_horizontally(cx, "file-pane-split-handle-0", offset);
}

fn drag_horizontally(cx: &mut VisualTestContext, selector: &str, offset: f32) {
    let handle = bounds(cx, selector.to_owned()).center();
    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(handle.x + px(offset / 2.), handle.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    let to = point(handle.x + px(offset), handle.y);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_pane_comes_back_when_the_thread_opens_again_and_after_a_restart(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    write(&env.project(), "gone.txt", "soon gone\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    env.server.reply(answer("Other."));
    let other = env.answered("Another thread");
    let (window, vcx) = env.open(cx);
    open_thread(&window, thread, vcx);
    vcx.dispatch_action(ToggleProjectPanel);
    until(vcx, |cx| {
        window.read_with(cx, |window, cx| {
            window.project_panel().read(cx).rows().len() > 1
        })
    });
    open_in_tree(&window, vcx, "a.txt");
    open_in_tree(&window, vcx, "b.txt");
    open_in_tree(&window, vcx, "gone.txt");
    let first = active_leaf(&window, vcx);
    let menu = tab_menu(&window, first, 0, vcx);
    choose(&menu, SPLIT_RIGHT, vcx);
    until(vcx, |cx| leaves(&window, cx).len() == 2);
    // b.txt active on the left, a.txt on the right; the handle moved left.
    the_pane(&window, vcx).update_in(vcx, |pane, window, cx| {
        pane.activate_in(first, 1, window, cx);
    });
    let split = bounds(vcx, "file-pane-split-handle-0".to_owned()).center();
    let pane_left = bounds(vcx, "file-pane".to_owned()).left();
    drag_handle(vcx, f32::from(pane_left - split.x) - 20.);
    let shares = root_shares(&window, vcx);
    assert!(shares[0] < shares[1], "the left split shrank: {shares:?}");
    until(vcx, |_| {
        kept(&env, thread).is_some_and(|kept| kept.active == 0 && shares_of(&kept) == shares)
    });

    // Another thread has its own pane; back on the first, the splits are still there.
    open_thread(&window, other, vcx);
    until(vcx, |cx| !shows(cx, "file-pane".to_owned()));
    open_thread(&window, thread, vcx);
    until(vcx, |cx| shows(cx, "file-pane".to_owned()));
    assert_eq!(leaves(&window, vcx).len(), 2);

    // After a restart, the splits, their sizes, the tabs and the active ones come back; the tab
    // of the file gone since closes without a message, as the reference's.
    // The zoom is not kept, as the reference's.
    click(vcx, "file-zoom");
    until(vcx, |cx| !shows(cx, "thread-column".to_owned()));
    // The click went to the right split; a click on b.txt makes the left one active again.
    click(vcx, "file-tab-b.txt");
    until(vcx, |_| {
        kept(&env, thread).is_some_and(|kept| kept.active == 0)
    });
    fs::remove_file(env.project().join("gone.txt")).unwrap();
    let account = Arc::new(LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    open_thread(&window, thread, cx);
    until(cx, |cx| {
        pane(&window, cx).is_some_and(|pane| pane.read_with(cx, |pane, _| pane.leaves().len() == 2))
    });
    until(cx, |cx| {
        leaf_paths(&window, cx) == [vec!["a.txt", "b.txt"], vec!["a.txt"]]
    });
    assert!(!the_pane(&window, cx).read_with(cx, |pane, _| pane.is_zoomed()));
    assert!(shows(cx, "thread-column".to_owned()));
    let restored = root_shares(&window, cx);
    let ratio = |shares: &[f32]| shares[0] / (shares[0] + shares[1]);
    assert!(
        (ratio(&restored) - ratio(&shares)).abs() < 1e-4,
        "{restored:?} {shares:?}"
    );
    let pane = the_pane(&window, cx);
    let left = pane.read_with(cx, |pane, _| pane.leaves()[0]);
    assert_eq!(pane.read_with(cx, |pane, _| pane.active_leaf()), left);
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("b.txt")));
    assert_eq!(leaves(&window, cx).len(), 2);
    // Kept again without the gone file, each tab by its checkout's id.
    until(cx, |_| {
        kept(&env, thread).is_some_and(|kept| match kept.root {
            StoredNode::Split { children, .. } => matches!(
                &children[0].node,
                StoredNode::Leaf { items, .. }
                    if items.len() == 2
                        && items.iter().all(|item| item.checkout_id.is_some() && item.root.is_none())
            ),
            StoredNode::Leaf { .. } => false,
        })
    });
}

#[test]
fn the_last_pane_change_is_kept_even_if_the_window_stops_waiting_for_it() {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let runtime = env.runtime();
    let first = runtime.set_file_pane_state(thread, Some("first".to_owned()));
    let last = runtime.set_file_pane_state(thread, Some("last".to_owned()));
    env.tokio.block_on(async {
        last.await.unwrap();
        first.await.unwrap();
        assert_eq!(
            runtime.file_pane_state(thread).await.unwrap().as_deref(),
            Some("last")
        );
    });
    drop(runtime.set_file_pane_state(thread, None));
    env.host.close();
    let restarted = env.restarted_host();
    let state = env
        .tokio
        .block_on(restarted.runtime().file_pane_state(thread));
    assert_eq!(state.unwrap(), None);
}

#[gpui::test]
fn opening_a_file_while_the_pane_loads_preserves_its_existing_tabs(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let layout = StoredLayout {
        root: StoredNode::Leaf {
            items: vec![StoredItem::new(
                &trama_app::file_tab::FileRef::local(env.project(), "a.txt".into()),
                &Checkouts::default(),
            )],
            active: 0,
        },
        active: 0,
    };
    keep(
        &env,
        thread,
        &StoredState {
            layout: Some(layout),
            thread_width: None,
        },
    );

    let (window, cx) = env.open(cx);
    cx.simulate_resize(size(px(850.), px(700.)));
    cx.update(|_, cx| {
        let sidebar = window.read(cx).sidebar().clone();
        let project = window.read(cx).project_panel().clone();
        sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::Selected(thread)));
        project.update(cx, |_, cx| {
            cx.emit(ProjectPanelEvent::Open(OpenFile {
                root: env.project(),
                path: "b.txt".into(),
            }));
        });
    });
    until(cx, |cx| active_path(&window, cx) == Some("b.txt".into()));
    // The test platform updates bounds on resize without delivering a viewport event.
    let grown = cx.update(|window, _| window.bounds().size);
    assert!(grown.width > px(850.), "opening the file grows the window");
    cx.simulate_resize(grown);
    until(cx, |cx| shows(cx, "file-pane".to_owned()));
    assert_eq!(leaf_paths(&window, cx), [vec!["a.txt", "b.txt"]]);
    until(cx, |_| {
        matches!(kept(&env, thread), Some(StoredLayout {
            root: StoredNode::Leaf { items, active: 1 }, ..
        }) if items.len() == 2)
    });
}

#[gpui::test]
fn a_project_attached_after_the_pane_opens_is_kept_by_checkout_id(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let store = window.read_with(cx, |window, cx| {
        window.thread_view().unwrap().read(cx).store().clone()
    });
    let thread = store.read_with(cx, |store, _| store.thread());
    let attached = env.dir.path().canonicalize().unwrap().join("attached");
    fs::create_dir(&attached).unwrap();
    write(&attached, "b.txt", "b\n");
    let projects = env
        .tokio
        .block_on(env.runtime().attach_project(thread, &attached, None))
        .unwrap();
    let checkout = projects[0].checkout;
    until(cx, |cx| {
        store.read_with(cx, |store, _| {
            store.place().is_some_and(|place| {
                place
                    .attached
                    .iter()
                    .any(|project| project.root == attached)
            })
        })
    });

    cx.update(|_, cx| {
        let project = window.read(cx).project_panel().clone();
        project.update(cx, |_, cx| {
            cx.emit(ProjectPanelEvent::Open(OpenFile {
                root: attached.clone(),
                path: "b.txt".into(),
            }));
        });
    });
    until(cx, |_| {
        matches!(kept(&env, thread), Some(StoredLayout {
            root: StoredNode::Leaf { items, .. }, ..
        }) if items.iter().any(|item| item.path == std::path::Path::new("b.txt")
            && item.checkout_id == Some(checkout) && item.root.is_none()))
    });
}

#[gpui::test]
fn the_number_keys_focus_a_split_and_a_dragged_tab_moves_in_its_split(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    open_in_tree(&window, cx, "b.txt");
    let first = active_leaf(&window, cx);

    // A tab dropped on another of its split takes its place; the active one stays active.
    let from = bounds(cx, "file-tab-b.txt".to_owned()).center();
    let to = bounds(cx, "file-tab-a.txt".to_owned()).center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x - px(10.), from.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    until(cx, |cx| leaf_paths(&window, cx) == [vec!["b.txt", "a.txt"]]);
    assert_eq!(active_path(&window, cx), Some(PathBuf::from("b.txt")));
    assert_eq!(
        leaves(&window, cx).len(),
        1,
        "a drop on a tab does not split"
    );

    // ⌘3 has no second split: the active tab splits to the right, which takes the focus.
    cx.simulate_keystrokes(&modifier("3"));
    until(cx, |cx| leaves(&window, cx).len() == 2);
    let second = active_leaf(&window, cx);
    assert_eq!(leaf_paths(&window, cx)[1], ["b.txt"]);
    // ⌘2 focuses the first split, from the thread's editor too.
    cx.simulate_keystrokes(&modifier("2"));
    until(cx, |cx| active_leaf(&window, cx) == first);
    let view = window
        .read_with(cx, |window, _| window.thread_view().cloned())
        .unwrap();
    cx.update(|window, cx| {
        let editor = view.read(cx).editor().focus_handle(cx);
        window.focus(&editor, cx);
    });
    cx.simulate_keystrokes(&modifier("3"));
    until(cx, |cx| active_leaf(&window, cx) == second);
    assert!(focused_in(&window, second, cx));

    // Closing the active split's last tab gives the focus to the split that was next to it.
    let menu = tab_menu(&window, second, 0, cx);
    choose(&menu, SPLIT_DOWN, cx);
    until(cx, |cx| leaves(&window, cx).len() == 3);
    cx.simulate_keystrokes(&modifier("3"));
    until(cx, |cx| active_leaf(&window, cx) == second);
    let below = leaves(&window, cx)[2];
    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| leaves(&window, cx).len() == 2);
    assert_eq!(active_leaf(&window, cx), below);
    assert!(focused_in(&window, below, cx));
}

#[gpui::test]
fn a_markdown_tab_split_in_its_preview_opens_in_its_preview(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "notes.md", "# Notes\n\nSome text.\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "notes.md");
    let first = active_leaf(&window, cx);
    let menu = tab_menu(&window, first, 0, cx);
    choose(&menu, SPLIT_RIGHT, cx);
    until(cx, |cx| leaves(&window, cx).len() == 2);
    let second = active_leaf(&window, cx);
    let pane = the_pane(&window, cx);
    until(cx, |cx| {
        pane.read_with(cx, |pane, cx| {
            pane.leaf_active_tab(second)
                .is_some_and(|tab| tab.read(cx).shows_preview())
        })
    });
}

/// Keeps the state for the thread, as an earlier session of the app did.
fn keep(env: &Env, thread: ThreadId, state: &StoredState) {
    env.tokio
        .block_on(
            env.runtime()
                .set_file_pane_state(thread, Some(state.encode().unwrap())),
        )
        .unwrap();
}
