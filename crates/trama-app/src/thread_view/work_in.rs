//! The "Work In" menu of the checkout chip in the composer bar (#160), as the reference's: an
//! empty thread of a project chooses whether its first turn works in an isolated checkout or in
//! the local checkout. Once the agent used the project, the menu shows where the thread works and
//! why it cannot change. The reference's third choice, "Existing Git Worktree", has no Trama
//! counterpart.

use gpui::{AnyElement, Entity, WeakEntity};
use trama_runtime::CheckoutMode;
use ui::prelude::*;
use ui::{ButtonLike, ContextMenu, PopoverMenu};

use super::ThreadView;
use crate::thread_store::ThreadStore;

/// The menu's header, as the reference's.
pub const WORK_IN: &str = "Work In";
/// The choices, as the reference's "Isolated Delta Worktree" and "Existing Local Checkout".
pub const ISOLATED_CHECKOUT: &str = "Isolated Checkout";
pub const ISOLATED_CHECKOUT_DESCRIPTION: &str = "Trama creates and manages a separate checkout for \
     this thread, keeping its files isolated from your local checkout and other threads.";
pub const LOCAL_CHECKOUT: &str = "Local Checkout";
pub const LOCAL_CHECKOUT_DESCRIPTION: &str =
    "Work directly in your local checkout instead of a checkout managed by Trama.";
/// The reference's note once the agent used the project.
pub const WORK_IN_LOCKED: &str =
    "The workspace cannot be changed after the agent has used this project.";

const CHOICES: [(CheckoutMode, &str, &str, &str); 2] = [
    (
        CheckoutMode::Isolated,
        "isolated",
        ISOLATED_CHECKOUT,
        ISOLATED_CHECKOUT_DESCRIPTION,
    ),
    (
        CheckoutMode::Local,
        "local",
        LOCAL_CHECKOUT,
        LOCAL_CHECKOUT_DESCRIPTION,
    ),
];

impl ThreadView {
    /// Whether the "Work In" menu is open.
    pub fn work_in_menu_open(&self) -> bool {
        self.work_in_menu.is_deployed()
    }

    /// Opens or closes the "Work In" menu, as a click on the checkout chip does.
    pub fn toggle_work_in_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.work_in_menu.toggle(window, cx);
    }

    /// The checkout chip, which opens the "Work In" menu.
    pub(super) fn render_checkout_chip(
        &self,
        chip: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mode = self.store.read(cx).work_in();
        let trigger = ButtonLike::new("bar-checkout-button").child(
            h_flex().gap_1().child(chip).when_some(mode, |this, mode| {
                let selector = format!("bar-work-in-{}", slug(mode));
                this.child(
                    div().debug_selector(move || selector).child(
                        Icon::new(IconName::ChevronDown)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    ),
                )
            }),
        );
        let store = self.store.downgrade();
        PopoverMenu::new("work-in-popover")
            .anchor(gpui::Anchor::BottomLeft)
            .attach(gpui::Anchor::TopLeft)
            .with_handle(self.work_in_menu.clone())
            .menu(move |window, cx| Some(build_work_in_menu(&store, window, cx)))
            .trigger(trigger)
            .into_any_element()
    }
}

const fn slug(mode: CheckoutMode) -> &'static str {
    match mode {
        CheckoutMode::Isolated => "isolated",
        CheckoutMode::Local => "local",
    }
}

fn build_work_in_menu(
    store: &WeakEntity<ThreadStore>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let store = store.clone();
    ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
        let Some(read) = store.upgrade().map(|store| store.read(cx)) else {
            return menu;
        };
        let current = read.work_in();
        let locked = read.work_in_locked();
        let mut menu = menu.keep_open_on_confirm(false).custom_row(|_, _| {
            div()
                .debug_selector(|| "work-in-menu".to_owned())
                .child(
                    Label::new(WORK_IN)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element()
        });
        for (mode, slug, label, description) in CHOICES {
            let checked = current == Some(mode);
            let selector = if checked {
                format!("work-in-{slug}-checked")
            } else {
                format!("work-in-{slug}")
            };
            let row = move |_: &mut Window, _: &mut App| {
                choice_row(selector.clone(), label, description, checked, locked)
            };
            menu = if locked {
                menu.custom_row(row)
            } else {
                let store = store.clone();
                menu.custom_entry(row, move |_, cx| {
                    store
                        .update(cx, |store, cx| store.choose_work_in(mode, cx))
                        .ok();
                })
            };
        }
        if locked {
            menu = menu.separator().custom_row(|_, _| {
                div()
                    .debug_selector(|| "work-in-locked".to_owned())
                    .max_w(px(320.))
                    .child(
                        Label::new(WORK_IN_LOCKED)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .into_any_element()
            });
        }
        menu
    })
}

fn choice_row(
    selector: String,
    label: &'static str,
    description: &'static str,
    checked: bool,
    locked: bool,
) -> AnyElement {
    h_flex()
        .debug_selector(move || selector)
        .items_start()
        .gap_1p5()
        .max_w(px(320.))
        .when(locked && !checked, |this| this.opacity(0.5))
        .child(div().pt_0p5().w(px(14.)).when(checked, |this| {
            this.child(Icon::new(IconName::Check).size(IconSize::XSmall))
        }))
        .child(
            v_flex()
                .min_w_0()
                .child(Label::new(label).size(LabelSize::Small))
                .child(
                    Label::new(description)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                ),
        )
        .into_any_element()
}
