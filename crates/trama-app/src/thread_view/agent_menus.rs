//! The selectors of an external agent in the composer's footer (#183), as the reference's
//! `render_agent_mode_selector` and `render_agent_options_menu`: they list the config options the
//! agent announces (G10), so the native agent has neither.
//!
//! - "Mode": the agent's mode option (category `mode`), each choice with its name and
//!   description, as print 38.
//! - The sliders: the other options, as print 39, a boolean one ("Ultracode") with its
//!   description and a list one ("Main-thread agent persona") with its choices; the list scrolls
//!   and has a maximum height. Without any, the chip hides.
//! - The thinking effort of the agent is its `thought_level` option, in the effort menu.
//!
//! The choice is kept for the thread and goes to the agent before its next prompt.

use gpui::{AnyElement, Stateful, anchored, deferred};
use trama_core::external::{
    ConfigCategory, ConfigChoice, ConfigChoices, ConfigOption, ConfigValue,
};
use trama_runtime::AgentOptionValue;
use ui::prelude::*;

use super::ThreadView;
use super::effort_menu::{footer_item, footer_menu};
use crate::assets::SLIDERS_ICON;
use crate::style::{self, color};

/// The reference's texts.
pub const MODE: &str = "Mode";
pub const AGENT_OPTIONS: &str = "Agent Options";

/// The menus of the agent's chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMenu {
    Mode,
    Options,
}

/// The choices of a list option, without their groups.
pub fn flat_choices(choices: &ConfigChoices) -> Vec<&ConfigChoice> {
    match choices {
        ConfigChoices::Ungrouped(choices) => choices.iter().collect(),
        ConfigChoices::Grouped(groups) => groups.iter().flat_map(|group| &group.choices).collect(),
    }
}

/// The name of the current choice of a list option.
pub fn selected_label(option: &ConfigOption) -> Option<String> {
    let ConfigValue::Select {
        current_value,
        choices,
    } = &option.value
    else {
        return None;
    };
    flat_choices(choices)
        .into_iter()
        .find(|choice| &choice.value == current_value)
        .map(|choice| choice.name.clone())
}

impl ThreadView {
    /// The agent's option of the category, if it announces one.
    pub fn agent_option(&self, category: ConfigCategory, cx: &App) -> Option<ConfigOption> {
        self.store
            .read(cx)
            .agent_options()?
            .iter()
            .find(|option| option.category == Some(category))
            .cloned()
    }

    /// The agent's options of the sliders: all but its mode and its thinking level.
    pub fn agent_menu_options(&self, cx: &App) -> Vec<ConfigOption> {
        self.store
            .read(cx)
            .agent_options()
            .unwrap_or_default()
            .iter()
            .filter(|option| {
                !matches!(
                    option.category,
                    Some(ConfigCategory::Mode | ConfigCategory::ThoughtLevel)
                )
            })
            .cloned()
            .collect()
    }

    /// The agent's menu that is open.
    pub const fn agent_menu(&self) -> Option<AgentMenu> {
        self.bar.agent
    }

    /// Opens or closes one of the agent's menus.
    pub fn toggle_agent_menu(&mut self, menu: AgentMenu, cx: &mut Context<Self>) {
        self.bar.agent = (self.bar.agent != Some(menu)).then_some(menu);
        cx.notify();
    }

    /// Chooses a value of one of the agent's options, for the thread's next prompt on it.
    pub fn choose_agent_option(
        &mut self,
        config_id: String,
        value: AgentOptionValue,
        cx: &mut Context<Self>,
    ) {
        self.bar.agent = None;
        self.bar.effort = false;
        self.store.update(cx, |store, cx| {
            store.choose_agent_option(config_id, value, cx);
        });
        cx.notify();
    }

    /// The chip of the agent's mode, with its menu, when the agent announces modes.
    pub(super) fn render_mode_selector(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let option = self.agent_option(ConfigCategory::Mode, cx)?;
        let label = selected_label(&option).unwrap_or_else(|| MODE.to_owned());
        let open = self.bar.agent == Some(AgentMenu::Mode);
        let selector = format!("agent-mode-trigger-{label}");
        Some(
            div()
                .debug_selector(|| "agent-mode-trigger".to_owned())
                .relative()
                .child(
                    chip("agent-mode-chip", selector, open)
                        .tooltip(ui::Tooltip::text(MODE))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_agent_menu(AgentMenu::Mode, cx);
                        }))
                        .child(Label::new(label).size(LabelSize::Small)),
                )
                .when(open, |this| {
                    this.child(deferred(
                        anchored().anchor(gpui::Anchor::BottomRight).child(
                            Self::render_select_menu("agent-mode-selector", MODE, &option, cx),
                        ),
                    ))
                })
                .into_any_element(),
        )
    }

    /// The sliders of the agent's other options, with their menu, when there are any.
    pub(super) fn render_options_menu(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let options = self.agent_menu_options(cx);
        if options.is_empty() {
            return None;
        }
        let open = self.bar.agent == Some(AgentMenu::Options);
        Some(
            div()
                .debug_selector(|| "agent-options-trigger".to_owned())
                .relative()
                .child(
                    chip("agent-options-chip", "agent-options-chip".to_owned(), open)
                        .tooltip(ui::Tooltip::text(AGENT_OPTIONS))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_agent_menu(AgentMenu::Options, cx);
                        }))
                        .child(
                            Icon::from_path(SLIDERS_ICON)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .when(open, |this| {
                    this.child(deferred(
                        anchored()
                            .anchor(gpui::Anchor::BottomRight)
                            .child(Self::render_options(&options, cx)),
                    ))
                })
                .into_any_element(),
        )
    }

    /// The menu of a list option: its title and its choices, each with its description and the
    /// check on the current one.
    pub(super) fn render_select_menu(
        id: &'static str,
        title: &'static str,
        option: &ConfigOption,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        footer_menu(id, title)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bar.agent = None;
                this.bar.effort = false;
                cx.notify();
            }))
            .children(Self::choice_items(id, option, cx))
    }

    fn choice_items(prefix: &str, option: &ConfigOption, cx: &Context<Self>) -> Vec<AnyElement> {
        let ConfigValue::Select {
            current_value,
            choices,
        } = &option.value
        else {
            return Vec::new();
        };
        let item = |choice: &ConfigChoice| {
            let config_id = option.config_id.clone();
            let value = choice.value.clone();
            footer_item(
                format!("{prefix}-{}", choice.value),
                choice.name.clone(),
                choice.description.clone(),
                &choice.value == current_value,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.choose_agent_option(
                    config_id.clone(),
                    AgentOptionValue::Select(value.clone()),
                    cx,
                );
            }))
            .into_any_element()
        };
        match choices {
            ConfigChoices::Ungrouped(choices) => choices.iter().map(item).collect(),
            ConfigChoices::Grouped(groups) => groups
                .iter()
                .flat_map(|group| {
                    std::iter::once(section(
                        format!("{prefix}-group-{}", group.group_id),
                        group.name.clone(),
                    ))
                    .chain(group.choices.iter().map(item))
                })
                .collect(),
        }
    }

    fn render_options(options: &[ConfigOption], cx: &Context<Self>) -> impl IntoElement {
        footer_menu("agent-options-menu", AGENT_OPTIONS)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bar.agent = None;
                cx.notify();
            }))
            .children(options.iter().flat_map(|option| match &option.value {
                ConfigValue::Boolean { current_value } => {
                    let config_id = option.config_id.clone();
                    let on = *current_value;
                    vec![
                        footer_item(
                            format!("agent-option-{}", option.config_id),
                            option.name.clone(),
                            option.description.clone(),
                            on,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose_agent_option(
                                config_id.clone(),
                                AgentOptionValue::Boolean(!on),
                                cx,
                            );
                        }))
                        .into_any_element(),
                    ]
                }
                ConfigValue::Select { .. } => {
                    let prefix = format!("agent-option-{}", option.config_id);
                    std::iter::once(section(prefix.clone(), option.name.clone()))
                        .chain(option.description.clone().map(|description| {
                            div()
                                .px_2()
                                .child(Label::new(description).color(Color::Muted))
                                .into_any_element()
                        }))
                        .chain(Self::choice_items(&prefix, option, cx))
                        .collect()
                }
            }))
    }
}

/// A chip of the footer: a button that shows it is open.
pub(super) fn chip(id: &'static str, selector: String, open: bool) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || selector)
        .gap_1()
        .px_1()
        .rounded_sm()
        .cursor_pointer()
        .when(open, |this| this.bg(color(style::ROW_SELECTED)))
        .hover(|this| this.bg(color(style::ROW_HOVER)))
}

/// The title of a section of a footer menu, as "Agent" in print 39.
fn section(selector: String, title: String) -> AnyElement {
    div()
        .debug_selector(move || selector)
        .px_2()
        .pt_1p5()
        .pb_0p5()
        .border_t_1()
        .border_color(color(style::BORDER_VARIANT))
        .child(Label::new(title).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}
