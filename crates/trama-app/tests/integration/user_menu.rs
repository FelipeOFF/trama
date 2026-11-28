//! The account menu of the sidebar's footer (#167), in the GPUI test context: the avatar and the
//! name open it, as the reference's `user_menu`, and without an account (L14) it has the person of
//! `git config`, the local items and no "Trama Status" or "Sign Out".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::account::{AccountProvider, LocalAccount};
use trama_app::user_menu::{UserMenuEntry, UserMenuItem, entries};

use crate::common::{Env, PERSON, bounds, shows, until};

const ITEMS: [&str; 5] = [
    "settings",
    "keymap",
    "documentation",
    "whats-new",
    "send-feedback",
];

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn item(name: &str) -> String {
    format!("user-menu-item-{name}")
}

fn menu_open(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, cx| window.sidebar().read(cx).user_menu_open())
}

/// Opens the menu from the name of the footer and waits for its items.
fn open_menu(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) {
    click(cx, &format!("footer-name-{PERSON}"));
    until(cx, |cx| shows(cx, item("settings")));
    assert!(menu_open(window, cx));
}

#[gpui::test]
fn the_name_opens_the_menu_with_the_person_and_the_local_items_in_order(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    assert!(!shows(cx, item("settings")));

    open_menu(&window, cx);

    assert!(shows(cx, format!("user-menu-name-{PERSON}")));
    // Without an account there is no `@handle`, "Trama Status" or "Sign Out".
    assert!(!shows(cx, "user-menu-handle".to_owned()));
    assert!(!shows(cx, item("status")));
    assert!(!shows(cx, item("sign-out")));
    let name = bounds(cx, format!("user-menu-name-{PERSON}"));
    let tops: Vec<_> = ITEMS
        .iter()
        .map(|name| bounds(cx, item(name)).origin.y)
        .collect();
    assert!(name.origin.y < tops[0]);
    assert!(tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");
    // The menu opens above the footer, as wide as the sidebar allows.
    let footer = bounds(cx, format!("footer-name-{PERSON}"));
    assert!(bounds(cx, item("send-feedback")).origin.y < footer.origin.y);
}

#[gpui::test]
fn the_avatar_opens_the_menu_and_escape_closes_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);

    click(cx, "footer-initials-FO");
    until(cx, |cx| shows(cx, item("settings")));
    assert!(menu_open(&window, cx));
    // The menu takes the keyboard once it is drawn, as the reference's.
    until(cx, |cx| {
        cx.update(|win, cx| {
            window
                .read(cx)
                .sidebar()
                .read(cx)
                .user_menu_focused(win, cx)
        })
    });

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, item("settings")));
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn a_click_outside_closes_the_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    click(cx, "empty-state-logo");

    until(cx, |cx| !shows(cx, item("settings")));
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn settings_and_keymap_show_their_shortcuts_and_the_links_none(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    for name in ["settings", "keymap"] {
        let shortcut = bounds(cx, format!("user-menu-shortcut-{name}"));
        assert!(shortcut.size.width > gpui::px(0.), "{name} shows its keys");
    }
    for name in ["documentation", "whats-new", "send-feedback"] {
        assert!(!shows(cx, format!("user-menu-shortcut-{name}")));
    }
}

#[gpui::test]
fn settings_opens_the_instance_settings_file_and_closes_the_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.settings_file();
    std::fs::write(&settings, "{ \"vim_mode\": false }\n").unwrap();
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    click(cx, &item("settings"));

    until(cx, |cx| !shows(cx, item("settings")));
    assert!(!menu_open(&window, cx));
    let url = url::Url::from_file_path(&settings).unwrap().to_string();
    assert_eq!(cx.opened_url(), Some(url));
    // Opening it leaves what the person wrote.
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "{ \"vim_mode\": false }\n"
    );
}

#[gpui::test]
fn keymap_creates_the_missing_settings_file_and_opens_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.settings_file();
    let _ = std::fs::remove_file(&settings);
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    click(cx, &item("keymap"));

    until(cx, |cx| cx.opened_url().is_some());
    let url = url::Url::from_file_path(&settings).unwrap().to_string();
    assert_eq!(cx.opened_url(), Some(url));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{}\n");
}

#[gpui::test]
fn the_links_open_the_repository_pages(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let version = env!("CARGO_PKG_VERSION");
    let pages = [
        (
            "documentation",
            "https://github.com/FelipeOFF/trama#readme".to_owned(),
        ),
        (
            "whats-new",
            format!("https://github.com/FelipeOFF/trama/releases/tag/v{version}"),
        ),
        (
            "send-feedback",
            "https://github.com/FelipeOFF/trama/issues/new".to_owned(),
        ),
    ];
    for (name, page) in pages {
        open_menu(&window, cx);
        click(cx, &item(name));
        until(cx, |cx| !menu_open(&window, cx));
        assert_eq!(cx.opened_url(), Some(page), "{name}");
    }
}

/// Presses the keys with the menu closed and checks that they opened the settings file.
fn shortcut_opens_the_settings(keys: &str, cx: &mut TestAppContext) {
    let env = Env::new();
    let url = url::Url::from_file_path(env.settings_file())
        .unwrap()
        .to_string();
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes(keys);

    until(cx, |cx| cx.opened_url().is_some());
    assert_eq!(cx.opened_url(), Some(url));
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn command_comma_opens_settings_with_the_menu_closed(cx: &mut TestAppContext) {
    shortcut_opens_the_settings("cmd-,", cx);
}

#[gpui::test]
fn command_slash_opens_keymap_with_the_menu_closed(cx: &mut TestAppContext) {
    shortcut_opens_the_settings("cmd-/", cx);
}

#[test]
fn without_an_account_the_menu_has_the_person_a_divider_and_the_local_items() {
    let account = LocalAccount::named(PERSON);

    assert_eq!(
        entries(&account),
        [
            UserMenuEntry::Person,
            UserMenuEntry::Separator,
            UserMenuEntry::Item(UserMenuItem::Settings),
            UserMenuEntry::Item(UserMenuItem::Keymap),
            UserMenuEntry::Item(UserMenuItem::Documentation),
            UserMenuEntry::Item(UserMenuItem::WhatsNew),
            UserMenuEntry::Item(UserMenuItem::SendFeedback),
        ]
    );
    let labels: Vec<_> = [
        UserMenuItem::Settings,
        UserMenuItem::Keymap,
        UserMenuItem::Documentation,
        UserMenuItem::WhatsNew,
        UserMenuItem::SendFeedback,
    ]
    .map(UserMenuItem::label)
    .into();
    assert_eq!(
        labels,
        [
            "Settings",
            "Keymap",
            "Documentation",
            "What's New",
            "Send Feedback"
        ]
    );
}

#[test]
fn a_settings_file_that_cannot_be_created_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing").join("settings.json");

    assert_eq!(UserMenuItem::Settings.url(&missing), None);
    assert!(!missing.exists());
}

/// An account with a handle, as the one of the account milestone will be.
#[derive(Debug)]
struct Handled;

impl AccountProvider for Handled {
    fn display_name(&self) -> String {
        PERSON.to_owned()
    }

    fn handle(&self) -> Option<String> {
        Some("FelipeOFF".to_owned())
    }

    fn can_sign_in(&self) -> bool {
        false
    }

    fn sign_in_note(&self) -> Option<String> {
        None
    }

    fn organization(&self) -> Option<String> {
        None
    }
}

#[gpui::test]
fn an_account_with_a_handle_shows_it_below_the_name(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open_as(cx, Arc::new(Handled));

    open_menu(&window, cx);

    let name = bounds(cx, format!("user-menu-name-{PERSON}"));
    let handle = bounds(cx, "user-menu-handle".to_owned());
    assert!(name.origin.y < handle.origin.y);
    assert!(handle.origin.y < bounds(cx, item("settings")).origin.y);
}

#[gpui::test]
fn the_sidebar_opens_and_closes_the_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let toggle = |cx: &mut VisualTestContext| {
        window.update_in(cx, |window, win, cx| {
            window
                .sidebar()
                .update(cx, |sidebar, cx| sidebar.toggle_user_menu(win, cx));
        });
    };

    toggle(cx);
    until(cx, |cx| shows(cx, item("settings")));
    assert!(menu_open(&window, cx));
    toggle(cx);
    until(cx, |cx| !shows(cx, item("settings")));
    assert!(!menu_open(&window, cx));
}
