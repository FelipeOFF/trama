//! The account menu of the sidebar's footer (#167), as the reference's `user_menu`.
//!
//! The avatar and the name open it above the footer, as wide as the sidebar. It has the person,
//! then Settings (⌘,), Keymap (⌘/), Documentation, What's New and Send Feedback.
//!
//! Without an account (L14) the person is the one of `git config`, with no `@handle`. Settings and
//! Keymap open the instance's `settings.json` until the Settings window of the M6c exists, and
//! the other items open the repository's pages in the browser. The reference's "Delta Status" and
//! "Sign Out" come with the account and server milestone, and its organization entries with #165.

use std::path::Path;
use std::sync::Arc;

use gpui::{Action, App, Entity, Focusable as _, Window};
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

    /// What the item opens, as a URL: the instance's settings file, or a page of the repository.
    pub fn url(self, settings: &Path) -> Option<String> {
        match self {
            Self::Settings | Self::Keymap => settings_url(settings),
            Self::Documentation => Some(format!("{REPOSITORY}#readme")),
            Self::WhatsNew => Some(format!(
                "{REPOSITORY}/releases/tag/v{}",
                env!("CARGO_PKG_VERSION")
            )),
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

/// Opens what the item opens, in the system's app for it.
pub fn open(item: UserMenuItem, host: &Host, cx: &App) {
    let Some(url) = item.url(&host.runtime().instance().settings()) else {
        tracing::warn!(item = item.label(), "the menu item could not be opened");
        return;
    };
    cx.open_url(&url);
}

/// The settings file as a `file://` URL, created empty first when it is missing, so the editor
/// opens it.
fn settings_url(path: &Path) -> Option<String> {
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, EMPTY_SETTINGS.as_bytes()));
    if let Err(error) = created
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        tracing::warn!(%error, path = %path.display(), "the settings file could not be created");
        return None;
    }
    url::Url::from_file_path(path).ok().map(String::from)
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
    // The keyboard goes to the menu as it opens, so ⎋ closes it from the first frame; the
    // popover alone hands it over two frames later.
    let focus = menu.focus_handle(cx);
    window.focus(&focus, cx);
    menu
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
