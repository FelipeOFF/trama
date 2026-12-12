//! The account menu of the sidebar's footer (#167), as the reference's `user_menu`.
//!
//! The avatar and the name open it above the footer, as wide as the sidebar. It has the person,
//! then Settings (⌘,), Keymap (⌘/), Documentation, What's New and Send Feedback.
//!
//! Without an account (L14) the person is the one of `git config`, with no `@handle`. Settings
//! opens the Settings window on LLM Providers (#228), and the command palette's "Open Settings
//! File" opens the instance's `settings.json`; Keymap opens
//! the instance's `keymap.json`, which the app reads (L74), and the other items open the
//! repository's pages in the browser. The reference's "Delta Status" and
//! "Sign Out" come with the account and server milestone, and its organization entries with #165.

use std::cell::Cell;
use std::io::{self, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{Action, App, DismissEvent, Entity, Focusable as _, Window};
use ui::{ContextMenu, prelude::*};

use crate::account::AccountProvider;
use crate::host::Host;
use crate::{OpenKeymap, OpenSettings};

/// The repository whose pages the menu opens.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// What the settings file holds when Settings creates it.
const EMPTY_SETTINGS: &str = "{}\n";

/// One line of the menu, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserMenuEntry {
    /// The name of the person, and the `@handle` of the account when there is one.
    Person,
    Separator,
    Item(UserMenuItem),
}

/// An item of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserMenuItem {
    Settings,
    Keymap,
    Documentation,
    WhatsNew,
    SendFeedback,
}

impl UserMenuItem {
    /// The text of the item, as the reference's.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Keymap => "Keymap",
            Self::Documentation => "Documentation",
            Self::WhatsNew => "What's New",
            Self::SendFeedback => "Send Feedback",
        }
    }

    /// The name of the item in its debug selector.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Keymap => "keymap",
            Self::Documentation => "documentation",
            Self::WhatsNew => "whats-new",
            Self::SendFeedback => "send-feedback",
        }
    }

    /// The icon at the start of the item, as in the reference's menu.
    pub const fn icon(self) -> IconName {
        match self {
            Self::Settings => IconName::Settings,
            Self::Keymap => IconName::Keyboard,
            Self::Documentation => IconName::FileTextOutlined,
            Self::WhatsNew => IconName::Book,
            Self::SendFeedback => IconName::CircleHelp,
        }
    }

    /// The action whose shortcut the item shows at its end, when it has one.
    pub fn action(self) -> Option<Box<dyn Action>> {
        match self {
            Self::Settings => Some(Box::new(OpenSettings)),
            Self::Keymap => Some(Box::new(OpenKeymap)),
            Self::Documentation | Self::WhatsNew | Self::SendFeedback => None,
        }
    }

    /// What the item opens, as a URL: a file in the instance or a page of the repository.
    pub fn url(self, settings: &Path) -> Option<String> {
        match self {
            Self::Settings => file_url(settings, EMPTY_SETTINGS),
            Self::Keymap => file_url(&crate::keymap::path(settings), "[]\n"),
            Self::Documentation => Some(format!("{REPOSITORY}#readme")),
            // The latest release, as the reference's "What's New" (#180).
            Self::WhatsNew => Some(format!("{REPOSITORY}/releases/latest")),
            Self::SendFeedback => Some(format!("{REPOSITORY}/issues/new")),
        }
    }
}

/// The lines of the menu for the account. The organization entries (#165), "Delta Status" and
/// "Sign Out" need an account, and the app has none yet (L14).
pub fn entries(_account: &dyn AccountProvider) -> Vec<UserMenuEntry> {
    let items = [
        UserMenuItem::Settings,
        UserMenuItem::Keymap,
        UserMenuItem::Documentation,
        UserMenuItem::WhatsNew,
        UserMenuItem::SendFeedback,
    ];
    [UserMenuEntry::Person, UserMenuEntry::Separator]
        .into_iter()
        .chain(items.map(UserMenuEntry::Item))
        .collect()
}

/// Opens what the item opens: Settings opens the Settings window on LLM Providers (#228), the
/// others open in the system's app for them.
pub fn open(item: UserMenuItem, host: &Arc<Host>, cx: &mut App) {
    if item == UserMenuItem::Settings {
        crate::settings_window::open(host, cx);
        return;
    }
    open_url(item, host, cx);
}

/// Opens the instance's settings file in the system's app for it, which the command palette's
/// "Open Settings File" does now that ⌘, opens the Settings window.
pub fn open_settings_file(host: &Host, cx: &App) {
    open_url(UserMenuItem::Settings, host, cx);
}

fn open_url(item: UserMenuItem, host: &Host, cx: &App) {
    let Some(url) = item.url(&host.runtime().instance().settings()) else {
        tracing::warn!(item = item.label(), "the menu item could not be opened");
        return;
    };
    cx.open_url(&url);
}

fn file_url(path: &Path, initial_contents: &str) -> Option<String> {
    let path = std::path::absolute(path).ok()?;
    if let Err(error) = initialize_file(&path, initial_contents) {
        tracing::warn!(%error, path = %path.display(), "the menu file could not be created");
        return None;
    }
    url::Url::from_file_path(&path).ok().map(String::from)
}

fn initialize_file(path: &Path, contents: &str) -> io::Result<()> {
    if path.is_file() {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "file has no parent directory")
    })?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(contents.as_bytes())?;
    // Publish the complete JSON without replacing a concurrent writer's file.
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists && path.is_file() => {
            Ok(())
        }
        Err(error) => Err(error.error),
    }
}

/// The menu, as wide as `width`.
pub fn build(
    account: &Arc<dyn AccountProvider>,
    host: &Arc<Host>,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let name: SharedString = account.display_name().into();
    let handle = account.handle();
    let entries = entries(account.as_ref());
    let host = Arc::clone(host);
    let menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
        menu = menu
            .fixed_width(width.into())
            .spacing(ui::ListItemSpacing::Sparse);
        for entry in &entries {
            menu = match *entry {
                UserMenuEntry::Person => {
                    let (name, handle) = (name.clone(), handle.clone());
                    menu.custom_row(move |_, _| person(name.clone(), handle.clone()))
                }
                UserMenuEntry::Separator => menu.separator(),
                UserMenuEntry::Item(item) => {
                    let host = Arc::clone(&host);
                    menu.custom_entry(
                        move |_, cx| render_item(item, cx),
                        move |_, cx| open(item, &host, cx),
                    )
                }
            };
        }
        menu
    });
    focus_menu(&menu, window, cx);
    menu
}

fn focus_menu(menu: &Entity<ContextMenu>, window: &mut Window, cx: &mut App) {
    let focus = menu.focus_handle(cx);
    window.focus(&focus, cx);

    let dismissed = Rc::new(Cell::new(false));
    let was_dismissed = Rc::clone(&dismissed);
    window
        .subscribe(menu, cx, move |_, _: &DismissEvent, _, _| {
            dismissed.set(true);
        })
        .detach();

    // PopoverMenu queues focus two frames after the builder runs. Preserve the current focus
    // if that callback targets a menu that has already closed.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, cx| {
            if was_dismissed.get() {
                let previous = window.focused(cx);
                window.defer(cx, move |window, cx| {
                    if focus.is_focused(window) {
                        match previous {
                            Some(previous) => window.focus(&previous, cx),
                            None => window.blur(cx),
                        }
                    }
                });
            }
        });
    });
}

/// The head of the menu: the name in evidence and the `@handle` below it, in gray.
fn person(name: SharedString, handle: Option<String>) -> AnyElement {
    v_flex()
        .py_1()
        .child(
            div()
                .debug_selector({
                    let name = name.clone();
                    move || format!("user-menu-name-{name}")
                })
                .child(Label::new(name)),
        )
        .when_some(handle, |this, handle| {
            this.child(
                div()
                    .debug_selector(|| "user-menu-handle".to_owned())
                    .child(
                        Label::new(format!("@{handle}"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
        })
        .into_any_element()
}

fn render_item(item: UserMenuItem, cx: &App) -> AnyElement {
    h_flex()
        .debug_selector(move || format!("user-menu-item-{}", item.name()))
        .w_full()
        .gap_2()
        .child(
            Icon::new(item.icon())
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(Label::new(item.label()))
        .when_some(item.action(), |this, action| {
            this.child(
                div()
                    .debug_selector(move || format!("user-menu-shortcut-{}", item.name()))
                    .ml_auto()
                    .child(ui::KeyBinding::for_action(action.as_ref(), cx)),
            )
        })
        .into_any_element()
}
