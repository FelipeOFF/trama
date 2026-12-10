//! The account menu of the sidebar's footer (#167), in the GPUI test context: the avatar and the
//! name open it, as the reference's `user_menu`, and without an account (L14) it has the person of
//! `git config`, the local items and no "Trama Status" or "Sign Out".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use gpui::{Entity, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext};
use trama_app::account::{AccountProvider, LocalAccount};
use trama_app::user_menu::{UserMenuEntry, UserMenuItem, entries};
use trama_app::{TramaWindow, settings_window};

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
fn dismissing_the_menu_before_the_next_frame_keeps_focus(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let previous_focus = cx.update(|win, app| win.focused(app));
    open_menu(&window, cx);

    click(cx, "empty-state-logo");
    until(cx, |cx| !menu_open(&window, cx));
    cx.update(|win, app| {
        win.simulate_next_frame(app);
        win.simulate_next_frame(app);
    });

    assert_eq!(cx.update(|win, app| win.focused(app)), previous_focus);
}

#[gpui::test]
fn the_account_menu_can_be_opened_from_the_keyboard(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let previous_focus = cx.update(|win, app| win.focused(app));

    cx.simulate_keystrokes("tab");
    assert_ne!(cx.update(|win, app| win.focused(app)), previous_focus);
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
    });

    until(cx, |cx| shows(cx, item("settings")));
    assert!(menu_open(&window, cx));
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
fn settings_opens_the_settings_window_and_closes_the_menu(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.settings_file();
    std::fs::write(&settings, "{ \"vim_mode\": false }\n").unwrap();
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    click(cx, &item("settings"));

    until(cx, |cx| !shows(cx, item("settings")));
    assert!(!menu_open(&window, cx));
    until(cx, |cx| {
        cx.update(|_, cx| settings_window::current(cx)).is_some()
    });
    assert_eq!(cx.opened_url(), None);
    // Opening it leaves what the person wrote.
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "{ \"vim_mode\": false }\n"
    );
}

#[gpui::test]
fn open_settings_file_opens_the_instance_settings_file(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.settings_file();
    let (_window, cx) = env.open(cx);

    cx.dispatch_action(trama_app::OpenSettingsFile);

    until(cx, |cx| cx.opened_url().is_some());
    let url = url::Url::from_file_path(&settings).unwrap().to_string();
    assert_eq!(cx.opened_url(), Some(url));
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{}\n");
}

#[gpui::test]
fn keymap_creates_and_opens_its_own_file(cx: &mut TestAppContext) {
    let env = Env::new();
    let settings = env.settings_file();
    let keymap = settings.with_file_name("keymap.json");
    let original_settings = "{ \"vim_mode\": false }\n";
    std::fs::write(&settings, original_settings).unwrap();
    let (window, cx) = env.open(cx);
    open_menu(&window, cx);

    click(cx, &item("keymap"));

    until(cx, |cx| cx.opened_url().is_some());
    let url = url::Url::from_file_path(&keymap).unwrap().to_string();
    assert_eq!(cx.opened_url(), Some(url));
    assert_eq!(std::fs::read_to_string(&keymap).unwrap(), "[]\n");
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        original_settings
    );
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn the_links_open_the_repository_pages(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let pages = [
        (
            "documentation",
            "https://github.com/FelipeOFF/trama#readme".to_owned(),
        ),
        (
            "whats-new",
            // The latest release, not the one this build came from (#180).
            "https://github.com/FelipeOFF/trama/releases/latest".to_owned(),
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

/// Presses the keys with the menu closed and checks that they opened the requested file.
fn shortcut_opens_file(keys: &str, env: &Env, path: &Path, cx: &mut TestAppContext) {
    let url = url::Url::from_file_path(path).unwrap().to_string();
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes(keys);

    until(cx, |cx| cx.opened_url().is_some());
    assert_eq!(cx.opened_url(), Some(url));
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn comma_shortcut_opens_the_settings_window_with_the_menu_closed(cx: &mut TestAppContext) {
    let env = Env::new();
    let keys = if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    };
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes(keys);

    until(cx, |cx| {
        cx.update(|_, cx| settings_window::current(cx)).is_some()
    });
    assert_eq!(cx.opened_url(), None, "the settings file stays closed");
    assert!(!menu_open(&window, cx));
}

#[gpui::test]
fn slash_shortcut_opens_keymap_with_the_menu_closed(cx: &mut TestAppContext) {
    let env = Env::new();
    let keymap = env.settings_file().with_file_name("keymap.json");
    let existing_keymap = "[{\"context\": \"Editor\", \"bindings\": {}}]\n";
    std::fs::write(&keymap, existing_keymap).unwrap();
    let keys = if cfg!(target_os = "macos") {
        "cmd-/"
    } else {
        "ctrl-/"
    };
    shortcut_opens_file(keys, &env, &keymap, cx);
    assert_eq!(std::fs::read_to_string(&keymap).unwrap(), existing_keymap);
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

#[test]
fn concurrent_settings_openers_see_a_complete_file() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("settings.json");
    let start = std::sync::Barrier::new(4);

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                assert!(UserMenuItem::Settings.url(&settings).is_some());
                assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{}\n");
            });
        }
    });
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

#[gpui::test]
fn the_keymap_file_changes_and_adds_shortcuts(cx: &mut TestAppContext) {
    let env = Env::new();
    let keymap = env.settings_file().with_file_name("keymap.json");
    let (settings_keys, sidebar_keys) = if cfg!(target_os = "macos") {
        ("cmd-,", "cmd-alt-b")
    } else {
        ("ctrl-,", "ctrl-alt-b")
    };
    // In the format of Zed's keymap.json: ⌘, opens the keymap in place of the settings, and a
    // new shortcut hides the sidebar.
    std::fs::write(
        &keymap,
        format!(
            r#"// The person's shortcuts.
[{{"context": "TramaWindow", "bindings": {{
    "{settings_keys}": "trama_app::OpenKeymap",
    "{sidebar_keys}": "trama_app::ToggleSidebar"
}}}}]"#
        ),
    )
    .unwrap();
    let (window, cx) = env.open(cx);

    cx.simulate_keystrokes(sidebar_keys);
    until(cx, |cx| {
        !window.read_with(cx, |window, _| window.sidebar_open())
    });

    cx.simulate_keystrokes(settings_keys);
    until(cx, |cx| cx.opened_url().is_some());
    let url = url::Url::from_file_path(&keymap).unwrap().to_string();
    assert_eq!(cx.opened_url(), Some(url));
}

#[gpui::test]
fn a_keymap_file_that_does_not_parse_keeps_the_default_shortcuts(cx: &mut TestAppContext) {
    let env = Env::new();
    let keymap = env.settings_file().with_file_name("keymap.json");
    std::fs::write(&keymap, "[{\"bindings\": ").unwrap();
    let keys = if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    };
    let (_window, cx) = env.open(cx);

    cx.simulate_keystrokes(keys);

    until(cx, |cx| {
        cx.update(|_, cx| settings_window::current(cx)).is_some()
    });
}
