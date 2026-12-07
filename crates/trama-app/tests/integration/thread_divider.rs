//! The thread, the file pane and the right-side drawer side by side (#201), as the reference's
//! `RightSideLayout`, in the GPUI test context: the divider sets the thread's width, which the
//! thread keeps; a pane dragged too narrow folds into the rail without keeping anything; a double
//! click gives the thread its automatic width; the rail shows the pane again; a kept tab whose
//! file is gone closes with its split; and a narrow window hides the drawer first and the pane
//! next.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{
    Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
    size,
};
use trama_app::file_pane_state::{
    Checkouts, StoredAxis, StoredItem, StoredLayout, StoredNode, StoredState,
};
use trama_app::file_tab::FileRef;
use trama_app::right_side_layout::{MIN_THREAD_WIDTH, RAIL_WIDTH};
use trama_app::{LocalAccount, ToggleProjectPanel, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, PERSON, answer, bounds, open_thread, open_window, shows, until};
use crate::file_pane::{click, open_in_tree, open_tree, pane, tabs, write};
use crate::file_splits::kept_state as kept;

fn thread_of(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> ThreadId {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .store()
            .read(cx)
            .thread()
    })
}

fn keep(env: &Env, thread: ThreadId, json: &str) {
    env.tokio
        .block_on(
            env.runtime()
                .set_file_pane_state(thread, Some(json.to_owned())),
        )
        .unwrap();
}

fn thread_width(cx: &mut VisualTestContext) -> f32 {
    f32::from(bounds(cx, "thread-column".to_owned()).size.width)
}

/// Drags the divider between the thread and the pane by the offset, and releases it.
fn drag_divider(cx: &mut VisualTestContext, offset: f32) {
    let handle = bounds(cx, "file-column-resize-handle".to_owned()).center();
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
fn the_divider_sets_the_threads_width_which_the_thread_keeps(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, vcx) = open_tree(&env, cx);
    let thread = thread_of(&window, vcx);
    open_in_tree(&window, vcx, "a.txt");
    vcx.simulate_resize(size(px(1600.), px(900.)));
    vcx.run_until_parked();
    let automatic = thread_width(vcx);

    drag_divider(vcx, 80.);
    let wider = thread_width(vcx);
    assert!(
        (wider - automatic - 80.).abs() < 2.,
        "{automatic} → {wider}"
    );
    until(vcx, |_| {
        kept(&env, thread)
            .and_then(|kept| kept.thread_width)
            .is_some_and(|width| (width - wider).abs() < 1.)
    });

    // Dragged far left, the thread keeps its minimum.
    drag_divider(vcx, -2000.);
    assert!((thread_width(vcx) - MIN_THREAD_WIDTH).abs() < 1.);

    // After a restart, the thread has the width it kept.
    drag_divider(vcx, wider - MIN_THREAD_WIDTH);
    let kept_width = thread_width(vcx);
    until(vcx, |_| {
        kept(&env, thread)
            .and_then(|kept| kept.thread_width)
            .is_some_and(|width| (width - kept_width).abs() < 1.)
    });
    let account = Arc::new(LocalAccount::named(PERSON));
    let (window, cx) = open_window(&mut vcx.cx, env.restarted_host(), account);
    cx.simulate_resize(size(px(1600.), px(900.)));
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "file-pane".to_owned()));
    assert!((thread_width(cx) - kept_width).abs() < 2.);

    // A double click gives the thread back its automatic width, and the thread keeps none.
    let handle = bounds(cx, "file-column-resize-handle".to_owned()).center();
    cx.simulate_event(gpui::MouseDownEvent {
        button: MouseButton::Left,
        position: handle,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: MouseButton::Left,
        position: handle,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    until(cx, |cx| (thread_width(cx) - automatic).abs() < 2.);
    until(cx, |_| {
        kept(&env, thread).is_some_and(|kept| kept.thread_width.is_none())
    });
}

#[gpui::test]
fn a_pane_dragged_too_narrow_folds_into_the_rail_without_keeping_it(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    let thread = thread_of(&window, cx);
    open_in_tree(&window, cx, "a.txt");
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.run_until_parked();
    let before = thread_width(cx);
    let pane_width = f32::from(bounds(cx, "file-pane".to_owned()).size.width);
    cx.simulate_keystrokes("cmd-f");
    until(cx, |cx| shows(cx, "file-search-bar".to_owned()));

    // A pane left 200 px wide folds: the rail shows, the thread takes the room.
    drag_divider(cx, pane_width - 200.);
    until(cx, |cx| shows(cx, "folded-file-pane-rail".to_owned()));
    assert!(!shows(cx, "file-pane".to_owned()));
    let rail = bounds(cx, "folded-file-pane-rail".to_owned());
    assert!((f32::from(rail.size.width) - RAIL_WIDTH).abs() < 0.5);
    assert_eq!(tabs(&window, cx).len(), 1, "the tabs stay");
    assert!(cx.update(|gpui_window, cx| {
        let view = window.read(cx).thread_view().unwrap().read(cx);
        view.editor()
            .focus_handle(cx)
            .contains_focused(gpui_window, cx)
    }));
    assert_eq!(
        kept(&env, thread).and_then(|kept| kept.thread_width),
        None,
        "the fold keeps nothing"
    );

    // The rail shows the pane again, with the thread as wide as before the drag.
    click(cx, "folded-file-pane-rail");
    until(cx, |cx| shows(cx, "file-pane".to_owned()));
    assert!((thread_width(cx) - before).abs() < 2.);
    assert!(pane(&window, cx).is_some());
}

#[gpui::test]
fn a_narrow_window_hides_the_drawer_first_and_the_pane_next(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let sidebar = window.read_with(cx, |window, cx| window.sidebar().read(cx).width());
    // The drawer counts with its minimum width, as the reference's.
    let drawer = trama_app::right_drawer::MIN_WIDTH;
    let both = sidebar + 720. + drawer;
    let handle = bounds(cx, "project-panel-resize-handle".to_owned()).center();
    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    for offset in [40., 400.] {
        cx.simulate_mouse_move(
            point(handle.x - px(offset), handle.y),
            MouseButton::Left,
            Modifiers::none(),
        );
    }
    cx.simulate_mouse_up(
        point(handle.x - px(400.), handle.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    until(cx, |cx| {
        window.read_with(cx, |window, _| {
            (window.right_drawer_width() - 600.).abs() < 1.
        })
    });
    cx.simulate_resize(size(px(both + 20.), px(900.)));
    until(cx, |cx| {
        shows(cx, "file-pane".to_owned()) && shows(cx, "project-panel".to_owned())
    });
    assert!((thread_width(cx) - 360.).abs() < 1.);
    let file_width = f32::from(bounds(cx, "file-pane".to_owned()).size.width);
    assert!((file_width - 360.).abs() < 1.);
    let drawer_width = f32::from(bounds(cx, "right-drawer".to_owned()).size.width);
    assert!((drawer_width - 200.).abs() < 1.);

    cx.simulate_resize(size(px(both - 20.), px(900.)));
    until(cx, |cx| !shows(cx, "project-panel".to_owned()));
    assert!(shows(cx, "file-pane".to_owned()), "the drawer hides first");

    cx.simulate_resize(size(px(sidebar + 700.), px(900.)));
    until(cx, |cx| !shows(cx, "file-pane".to_owned()));
    assert!(!shows(cx, "project-panel".to_owned()));
    assert!(!shows(cx, "folded-file-pane-rail".to_owned()));
    assert!(
        window.read_with(cx, |window, _| window.right_drawer_open()),
        "hidden to fit, not closed"
    );

    cx.simulate_resize(size(px(both + 20.), px(900.)));
    until(cx, |cx| {
        shows(cx, "file-pane".to_owned()) && shows(cx, "project-panel".to_owned())
    });
}

#[gpui::test]
fn a_missing_checkout_before_the_active_tab_preserves_the_selection(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let items = vec![
        StoredItem {
            checkout_id: Some(trama_core::CheckoutId::new()),
            root: None,
            link_checkout: None,
            path: "gone.txt".into(),
        },
        StoredItem::new(
            &FileRef::local(env.project(), "a.txt".into()),
            &Checkouts::default(),
        ),
        StoredItem::new(
            &FileRef::local(env.project(), "b.txt".into()),
            &Checkouts::default(),
        ),
    ];
    let state = StoredState {
        layout: Some(StoredLayout {
            root: StoredNode::Leaf { items, active: 1 },
            active: 0,
        }),
        thread_width: None,
    };
    keep(&env, thread, &state.encode().unwrap());

    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| tabs(&window, cx).len() == 2);
    assert_eq!(
        crate::file_pane::active_path(&window, cx),
        Some("a.txt".into())
    );
}

#[gpui::test]
fn a_kept_tab_whose_file_is_gone_closes_with_its_split(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    write(&env.project(), "b.txt", "b\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let item = |path: &str| {
        StoredItem::new(
            &FileRef::local(env.project(), path.into()),
            &Checkouts::default(),
        )
    };
    let leaf = |paths: &[&str]| StoredNode::Leaf {
        items: paths.iter().map(|path| item(path)).collect(),
        active: 0,
    };
    // a and b side by side, with a sliver for a, above the gone file.
    let state = StoredState {
        layout: Some(StoredLayout {
            root: StoredNode::Split {
                axis: StoredAxis::Vertical,
                children: vec![
                    (
                        StoredNode::Split {
                            axis: StoredAxis::Horizontal,
                            children: vec![
                                (leaf(&["a.txt"]), 0.01).into(),
                                (leaf(&["b.txt"]), 0.99).into(),
                            ],
                        },
                        1.,
                    )
                        .into(),
                    (leaf(&["gone.txt"]), 1.).into(),
                ],
            },
            active: 2,
        }),
        thread_width: None,
    };
    keep(&env, thread, &state.encode().unwrap());

    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| {
        pane(&window, cx).is_some_and(|pane| pane.read_with(cx, |pane, _| pane.leaves().len() == 2))
    });
    let pane = pane(&window, cx).unwrap();
    let ratio = pane.read_with(cx, |pane, _| match pane.layout() {
        trama_app::pane_layout::Node::Split { children, .. } => {
            children[0].1 / (children[0].1 + children[1].1)
        }
        trama_app::pane_layout::Node::Leaf(_) => 1.,
    });
    assert!(
        (ratio - 0.1).abs() < 1e-4,
        "kept between a tenth and nine: {ratio}"
    );
    until(cx, |_| {
        kept(&env, thread).is_some_and(|kept| {
            matches!(
                kept.layout,
                Some(StoredLayout {
                    root: StoredNode::Split {
                        axis: StoredAxis::Horizontal,
                        ..
                    },
                    ..
                })
            )
        })
    });
}

#[gpui::test]
fn a_kept_state_of_the_first_version_opens_and_is_kept_by_checkout_id(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let json = serde_json::json!({
        "version": 1,
        "layout": {
            "root": { "kind": "leaf", "active": 0, "items": [
                // The checkout's folder, as the Project panel names it.
                { "root": env.project().canonicalize().unwrap(), "path": "a.txt" },
            ] },
            "active": 0,
        },
    });
    keep(&env, thread, &json.to_string());

    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    cx.dispatch_action(ToggleProjectPanel);
    until(cx, |cx| {
        tabs(&window, cx) == [std::path::PathBuf::from("a.txt")]
    });
    until(cx, |_| {
        kept(&env, thread).is_some_and(|kept| {
            matches!(kept.layout, Some(StoredLayout {
                root: StoredNode::Leaf { items, .. }, ..
            }) if items[0].checkout_id.is_some() && items[0].root.is_none())
        })
    });
}

#[gpui::test]
fn the_drawer_dragged_below_108_pixels_closes(cx: &mut TestAppContext) {
    let env = Env::new();
    write(&env.project(), "a.txt", "a\n");
    let (window, cx) = open_tree(&env, cx);
    open_in_tree(&window, cx, "a.txt");
    let width = window.read_with(cx, |window, _| window.right_drawer_width());
    let handle = bounds(cx, "project-panel-resize-handle".to_owned()).center();
    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(handle.x + px(width / 2.), handle.y),
        MouseButton::Left,
        Modifiers::none(),
    );
    assert!(shows(cx, "project-panel".to_owned()), "still 130 px wide");
    let to = point(handle.x + px(width - 100.), handle.y);
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    assert!(
        !shows(cx, "project-panel".to_owned()),
        "below 108 px it hides"
    );
    cx.simulate_mouse_up(point(to.x, px(-20.)), MouseButton::Left, Modifiers::none());
    until(cx, |cx| {
        !window.read_with(cx, |window, _| window.right_drawer_open())
    });
    let settings: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(env.runtime().instance().settings()).unwrap(),
    )
    .unwrap();
    assert_eq!(settings["right_drawer"]["open"], serde_json::json!(false));
}
