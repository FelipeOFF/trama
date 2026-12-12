//! The main window as the binary opens it.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::TestAppContext;
use theme::ActiveTheme as _;
use trama_app::LocalAccount;

use crate::common::{Env, PERSON};

#[gpui::test]
fn the_app_opens_its_main_window_on_the_instance(cx: &TestAppContext) {
    let env = Env::new();
    cx.executor().allow_parking();
    cx.update(|cx| {
        trama_app::init(cx).unwrap_or_else(|error| panic!("the app sets up: {error}"));
    });

    let window = cx
        .update(|cx| {
            trama_app::open_window(
                Arc::clone(&env.host),
                Arc::new(LocalAccount::named(PERSON)),
                cx,
            )
        })
        .unwrap_or_else(|error| panic!("the window opens: {error}"));
    cx.run_until_parked();

    let open = window
        .read_with(cx, |window, _| window.sidebar_open())
        .unwrap_or_else(|error| panic!("the window is open: {error}"));
    assert!(open);
    let theme = cx.update(|cx| cx.theme().name.clone());
    assert_eq!(theme.as_ref(), trama_app::style::THEME_NAME);
}

#[gpui::test]
fn without_a_project_the_empty_center_offers_open_git_project(cx: &mut TestAppContext) {
    let env = crate::common::Env::new();
    let (window, cx) = env.open(cx);

    crate::common::until(cx, |cx| {
        crate::common::shows(cx, "empty-state-open-git-project".to_owned())
    });
    let at = crate::common::bounds(cx, "empty-state-open-git-project".to_owned()).center();
    cx.simulate_click(at, gpui::Modifiers::none());
    crate::common::until(cx, |cx| cx.did_prompt_for_paths());
    let project = env.project();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![project])
    });

    crate::common::until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            !window.sidebar().read(cx).data().projects.is_empty()
        })
    });
    crate::common::until(cx, |cx| {
        !crate::common::shows(cx, "empty-state-open-git-project".to_owned())
    });
    assert!(crate::common::shows(cx, "empty-state-logo".to_owned()));
}
