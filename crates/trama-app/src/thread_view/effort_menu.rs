//! The thinking effort selector of the composer's footer (#183, B14 of #164), as the reference's
//! `ThinkingSelector`: the chip with the lamp and the level of the next turn, and the menu
//! "Thinking Effort" with "Default" and the levels the model takes, the check on the current one.
//! A model without levels hides the chip.
//!
//! ⌘⌥' opens the menu and ⌃' cycles the levels, as the reference's `CycleThinkingEffort`. The
//! choice holds for the next turn, as the model's does.

use gpui::{AnyElement, Stateful, anchored, deferred};
use trama_core::Effort;
use ui::prelude::*;

use super::ThreadView;
use super::agent_menus::{chip, flat_choices, selected_label};
use crate::style::{self, color};
use crate::{CycleThinkingEffort, ToggleThinkingSelector};
use trama_core::external::{ConfigCategory, ConfigValue};
use trama_runtime::AgentOptionValue;

/// The reference's texts of the menu.
pub const THINKING_EFFORT: &str = "Thinking Effort";
pub const DEFAULT_EFFORT: &str = "Default";

/// The level as the reference names it: only the first letter in upper case, as "Xhigh".
pub fn effort_label(effort: Effort) -> String {
    let name = effort.as_str();
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The choices of the menu, in order: "Default" (`None`) and the model's levels.
fn choices(levels: &[Effort]) -> impl Iterator<Item = Option<Effort>> + '_ {
    std::iter::once(None).chain(levels.iter().copied().map(Some))
}

impl ThreadView {
    pub(super) fn with_effort_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &ToggleThinkingSelector, _, cx| {
                this.toggle_effort_menu(cx);
            }))
            .on_action(cx.listener(|this, _: &CycleThinkingEffort, _, cx| {
                this.cycle_effort(cx);
            }))
    }

    /// The levels of the model of the next turn, if it has any.
    pub fn effort_levels(&self, cx: &App) -> Option<Vec<Effort>> {
        self.store
            .read(cx)
            .model_efforts()
            .map(|efforts| efforts.levels.clone())
            .filter(|levels| !levels.is_empty())
    }

    /// Whether the menu of the thinking effort is open.
    pub const fn effort_menu_open(&self) -> bool {
        self.bar.effort
    }

    /// Opens or closes the menu ("/set-thinking-level" and ⌘⌥' in the reference); a model without
    /// levels has no menu.
    pub fn toggle_effort_menu(&mut self, cx: &mut Context<Self>) {
        self.bar.effort = !self.bar.effort
            && (self.effort_levels(cx).is_some()
                || self
                    .agent_option(ConfigCategory::ThoughtLevel, cx)
                    .is_some());
        cx.notify();
    }

    /// Chooses the effort of the next turn; `None` is the model's default.
    pub fn choose_effort(&mut self, effort: Option<Effort>, cx: &mut Context<Self>) {
        self.bar.effort = false;
        self.store
            .update(cx, |store, cx| store.choose_effort(effort, cx));
        cx.notify();
    }

    /// ⌃': the next choice of the menu, back to "Default" after the last level.
    pub fn cycle_effort(&mut self, cx: &mut Context<Self>) {
        let Some(levels) = self.effort_levels(cx) else {
            self.cycle_agent_effort(cx);
            return;
        };
        let current = self
            .store
            .read(cx)
            .next_model()
            .and_then(|spec| spec.effort);
        let all: Vec<_> = choices(&levels).collect();
        let at = all
            .iter()
            .position(|choice| *choice == current)
            .unwrap_or(0);
        let next = all[(at + 1) % all.len()];
        self.store
            .update(cx, |store, cx| store.choose_effort(next, cx));
    }

    fn cycle_agent_effort(&mut self, cx: &mut Context<Self>) {
        let Some(option) = self.agent_option(ConfigCategory::ThoughtLevel, cx) else {
            return;
        };
        let ConfigValue::Select {
            current_value,
            choices,
        } = &option.value
        else {
            return;
        };
        let levels = flat_choices(choices);
        let next = levels
            .iter()
            .position(|choice| choice.value == *current_value)
            .and_then(|at| levels.get(at + 1))
            .or_else(|| levels.first());
        if let Some(choice) = next {
            self.choose_agent_option(
                option.config_id,
                AgentOptionValue::Select(choice.value.clone()),
                cx,
            );
        }
    }

    /// The chip: the lamp and the level of the next turn, or the model's default level.
    pub(super) fn render_effort_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.effort_levels(cx).is_none() {
            return self.render_agent_effort(cx);
        }
        let store = self.store.read(cx);
        let effort = store
            .next_model()
            .and_then(|spec| spec.effort)
            .or_else(|| store.model_efforts().and_then(|efforts| efforts.default));
        let label = effort.map_or_else(|| DEFAULT_EFFORT.to_owned(), effort_label);
        let selector = format!("effort-selector-{label}");
        Some(
            div()
                .id("thinking-effort-trigger")
                .debug_selector(|| "effort-selector".to_owned())
                .relative()
                .child(
                    h_flex()
                        .id("thinking-effort-chip")
                        .debug_selector(move || selector)
                        .gap_1()
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(self.bar.effort, |this| this.bg(color(style::ROW_SELECTED)))
                        .hover(|this| this.bg(color(style::ROW_HOVER)))
                        .tooltip(ui::Tooltip::text(THINKING_EFFORT))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_effort_menu(cx)))
                        .child(
                            Icon::new(IconName::ThinkingMode)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(Label::new(label).size(LabelSize::Small)),
                )
                .when(self.bar.effort, |this| {
                    this.child(deferred(
                        anchored()
                            .anchor(gpui::Anchor::BottomRight)
                            .child(self.render_effort_menu(cx)),
                    ))
                })
                .into_any_element(),
        )
    }

    /// The chip of an external agent's thinking level, its `thought_level` option, if it has one.
    fn render_agent_effort(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let option = self.agent_option(ConfigCategory::ThoughtLevel, cx)?;
        let label = selected_label(&option).unwrap_or_else(|| DEFAULT_EFFORT.to_owned());
        let selector = format!("effort-selector-{label}");
        Some(
            div()
                .debug_selector(|| "effort-selector".to_owned())
                .relative()
                .child(
                    chip("thinking-effort-chip", selector, self.bar.effort)
                        .tooltip(ui::Tooltip::text(THINKING_EFFORT))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bar.effort = !this.bar.effort;
                            cx.notify();
                        }))
                        .child(
                            Icon::new(IconName::ThinkingMode)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(Label::new(label).size(LabelSize::Small)),
                )
                .when(self.bar.effort, |this| {
                    this.child(deferred(
                        anchored().anchor(gpui::Anchor::BottomRight).child(
                            Self::render_select_menu(
                                "thinking-effort-menu",
                                THINKING_EFFORT,
                                &option,
                                cx,
                            ),
                        ),
                    ))
                })
                .into_any_element(),
        )
    }

    fn render_effort_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let levels = self.effort_levels(cx).unwrap_or_default();
        let current = self
            .store
            .read(cx)
            .next_model()
            .and_then(|spec| spec.effort);
        footer_menu("thinking-effort-menu", THINKING_EFFORT)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bar.effort = false;
                cx.notify();
            }))
            .children(choices(&levels).map(|choice| {
                let label = choice.map_or_else(|| DEFAULT_EFFORT.to_owned(), effort_label);
                footer_item(
                    format!("effort-{}", choice.map_or("default", Effort::as_str)),
                    label,
                    None,
                    choice == current,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.choose_effort(choice, cx)))
            }))
    }
}

/// A menu of the footer above its chip, with its title, as print 37.
pub(super) fn footer_menu(id: &'static str, title: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .mb_1()
        .p_1()
        .min_w(px(192.))
        .max_w(px(420.))
        .max_h(px(480.))
        .overflow_y_scroll()
        .occlude()
        .rounded_md()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER_VARIANT))
        .child(
            div()
                .px_2()
                .pt_0p5()
                .pb_1()
                .child(Label::new(title).size(LabelSize::Small).color(Color::Muted)),
        )
}

/// An item of a footer menu: its name, its description under it, if any, and the check when it
/// is the current one.
pub(super) fn footer_item(
    selector: String,
    name: String,
    description: Option<String>,
    current: bool,
) -> Stateful<Div> {
    let check = format!("{selector}-check");
    h_flex()
        .id(gpui::ElementId::Name(selector.clone().into()))
        .debug_selector(move || selector)
        .w_full()
        .px_2()
        .py_0p5()
        .gap_2()
        .rounded_sm()
        .cursor_pointer()
        .hover(|this| this.bg(color(style::ROW_HOVER)))
        .child(v_flex().flex_1().child(Label::new(name)).when_some(
            description,
            |this, description| {
                this.child(
                    Label::new(description)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
            },
        ))
        .when(current, |this| {
            this.child(
                div().debug_selector(move || check).child(
                    Icon::new(IconName::Check)
                        .size(IconSize::Small)
                        .color(Color::Accent),
                ),
            )
        })
}
