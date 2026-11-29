//! The introduction of a fork above the composer (L43, #142), and whether the person dismissed it.

use gpui::Global;
use ui::prelude::*;

use super::ThreadView;
use crate::composer_settings;
use crate::style::{self, color};

/// The reference's introduction of a fork (L43): the fork works in its own copy of the checkout.
pub const FORK_INTRODUCTION_TITLE: &str = "This fork is isolated from its parent thread";
pub const FORK_INTRODUCTION: &str = "It starts with an isolated copy of the parent thread";

/// Whether the person dismissed the introduction of a fork. It comes from the setting
/// `thread_layout.fork_introduction_acknowledged` when the first thread opens, and "Dismiss" and
/// "Reset Fork Introduction" keep it there (#142).
#[derive(Default)]
struct ForkIntroductionDismissed(bool);

impl Global for ForkIntroductionDismissed {}

/// Takes whether the introduction of a fork was dismissed from the settings, when the first thread
/// opens; after that, "Dismiss" and "Reset Fork Introduction" change it.
pub(super) fn remember_fork_introduction(acknowledged: bool, cx: &mut App) {
    if !cx.has_global::<ForkIntroductionDismissed>() {
        cx.set_global(ForkIntroductionDismissed(acknowledged));
    }
}

/// Shows or hides the introduction of a fork in every view, and keeps it in the settings file.
pub fn set_fork_introduction(settings_file: &std::path::Path, dismissed: bool, cx: &mut App) {
    cx.set_global(ForkIntroductionDismissed(dismissed));
    composer_settings::set_fork_introduction_acknowledged(settings_file, dismissed);
    cx.refresh_windows();
}

impl ThreadView {
    /// Whether the view shows the introduction of a fork: the thread is a fork, and the person
    /// has not dismissed it.
    pub fn shows_fork_introduction(&self, cx: &App) -> bool {
        self.store.read(cx).fork_parent().is_some()
            && !cx
                .try_global::<ForkIntroductionDismissed>()
                .is_some_and(|dismissed| dismissed.0)
    }

    /// Hides the introduction of a fork in every fork, for good, as "Dismiss" (#142).
    pub fn dismiss_fork_introduction(&mut self, cx: &mut Context<Self>) {
        set_fork_introduction(&self.settings_file, true, cx);
        cx.notify();
    }

    pub(super) fn render_fork_introduction(cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .debug_selector(|| "fork-introduction".to_owned())
            .mx_3()
            .mb_1()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_start()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .bg(color(style::ELEMENT_BACKGROUND))
            .child(
                div().pt_0p5().child(
                    Icon::new(IconName::GitBranch)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(Label::new(FORK_INTRODUCTION_TITLE).size(LabelSize::Small))
                    .child(
                        Label::new(FORK_INTRODUCTION)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "dismiss-subthread-introduction".to_owned())
                    .child(
                        Button::new("dismiss-subthread-introduction", "Dismiss")
                            .size(ButtonSize::Compact)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.dismiss_fork_introduction(cx)),
                            ),
                    ),
            )
    }
}
