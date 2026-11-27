//! The model, context and runner controls of the composer bar (#151, L05, L15), as the
//! reference's `render_bottom_bar_context_window`, `ModelSelector` and `RunnerSelector`.
//!
//! - The ring is the use of the model's context window, from the usage of the thread's last
//!   request; its menu has "Compact Now" and "View Context Breakdown".
//! - The model selector lists the models of the providers and of the external agents in one
//!   menu; the one chosen runs the next turn.
//! - The runner selector has "Current Machine" on; the Cloud Runners stay disabled until the
//!   server exists.

use gpui::{AnyElement, Entity, PathBuilder, WeakEntity, anchored, canvas, deferred, point};
use trama_runtime::{CLAUDE_AGENT, ContextUsage};
use ui::prelude::*;
use ui::{ButtonLike, ContextMenu, PopoverMenu, PopoverMenuHandle, Tooltip};

use super::ThreadView;
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::{ToggleModelSelector, ToggleRunnerSelector};

/// The reference's texts of the ring's menu.
pub const CONTEXT_WINDOW: &str = "Context Window";
pub const CONTEXT_UNAVAILABLE: &str = "Context usage unavailable";
pub const COMPACT_NOW: &str = "Compact Now";
pub const COMPACTING: &str = "Compacting";
pub const VIEW_CONTEXT_BREAKDOWN: &str = "View Context Breakdown";
pub const HIDE_CONTEXT_BREAKDOWN: &str = "Hide Context Breakdown";

/// The reference's texts of the model selector.
pub const SELECT_MODEL: &str = "Select Model";
pub const NO_MODELS: &str = "No models available.";
pub const MODELS_LOADING: &str = "Models are still loading. Try again in a moment.";

/// The reference's texts of the runner selector: the machine the turns run on, and the Cloud
/// Runners, which come with the server (L15).
pub const CHANGE_WHERE_TURNS_RUN: &str = "Change Where Turns Run";
pub const CURRENT_MACHINE: &str = "Current Machine";
pub const CLOUD_RUNNERS: [&str; 3] = [
    "Small 2 CPU / 4GB RAM",
    "Medium 4 CPU / 8GB RAM",
    "Large 8 CPU / 16GB RAM",
];
pub const RUNNER_WHILE_RUNNING: &str = "Can't change while a turn is running";
/// Why the Cloud Runners are disabled, as the other places of the account (L14).
pub const CLOUD_RUNNERS_LATER: &str = "Available with Trama VIP";

/// The size of the ring, in pixels, as the bar's icons.
const RING: f32 = 14.;
const RING_STROKE: f32 = 1.75;

/// A count of tokens, short: `950`, `12.3k`, `1M`.
pub fn tokens(count: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let value = count as f64;
    if count >= 1_000_000 {
        trimmed(value / 1_000_000., "M")
    } else if count >= 1_000 {
        trimmed(value / 1_000., "k")
    } else {
        count.to_string()
    }
}

fn trimmed(value: f64, unit: &str) -> String {
    let text = format!("{value:.1}");
    format!("{}{unit}", text.strip_suffix(".0").unwrap_or(&text))
}

/// The share of the window the thread uses, from 0 to 1, when both are known.
pub fn used_share(usage: &ContextUsage) -> Option<f32> {
    let (used, window) = (usage.used?, usage.window?);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    (window > 0).then(|| (used as f64 / window as f64).clamp(0., 1.) as f32)
}

/// What the ring's menu says of the use: `32k of 1M tokens (3%)`, or that it is unavailable.
pub fn usage_description(usage: Option<&ContextUsage>) -> String {
    let Some(used) = usage.and_then(|usage| usage.used) else {
        return CONTEXT_UNAVAILABLE.to_owned();
    };
    match usage.and_then(|usage| usage.window) {
        Some(window) => {
            let share = usage.and_then(used_share).unwrap_or_default() * 100.;
            format!(
                "{} of {} tokens ({share:.0}%)",
                tokens(used),
                tokens(window)
            )
        }
        None => format!("{} tokens", tokens(used)),
    }
}

/// The rows of the breakdown, with the reference's names: the system prompt and the tool
/// definitions are one row, since the usage does not split them.
pub const fn breakdown_rows(usage: &ContextUsage) -> [(&'static str, u64); 7] {
    let parts = &usage.breakdown;
    [
        ("System Prompt and Tool Definitions", parts.system_and_tools),
        ("User Messages", parts.user_messages),
        ("Assistant Prose", parts.assistant_prose),
        ("Tool Inputs", parts.tool_inputs),
        ("Tool Outputs", parts.tool_outputs),
        ("Thinking Blocks", parts.thinking),
        ("Compaction", parts.compaction),
    ]
}

/// The ring: a faint circle, with the used share drawn over it from the top, clockwise.
fn ring(share: Option<f32>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let radius = px(RING / 2. - RING_STROKE);
            let center = bounds.center();
            let at = |turn: f32| {
                let angle = turn.mul_add(std::f32::consts::TAU, -std::f32::consts::FRAC_PI_2);
                point(
                    center.x + radius * angle.cos(),
                    center.y + radius * angle.sin(),
                )
            };
            let arc = |from: f32, to: f32| {
                let mut path = PathBuilder::stroke(px(RING_STROKE));
                path.move_to(at(from));
                // An arc of a whole turn is two halves: a single one would close on itself.
                let middle = f32::midpoint(from, to);
                for end in [middle, to] {
                    path.arc_to(point(radius, radius), px(0.), false, true, at(end));
                }
                path.build().ok()
            };
            if let Some(track) = arc(0., 0.999) {
                window.paint_path(track, color(style::BORDER_VARIANT));
            }
            if let Some(used) = share
                .filter(|share| *share > 0.)
                .and_then(|share| arc(0., share))
            {
                window.paint_path(used, color(style::TEXT_MUTED));
            }
        },
    )
    .size(px(RING))
}

/// The menus of the composer bar: the ring's, open with or without the breakdown, and the
/// model and runner selectors, with the catalog reads the model selector has shown.
#[derive(Default)]
pub struct BarMenus {
    /// `Some` while the ring's menu is open, with whether it shows the breakdown.
    context: Option<bool>,
    model: PopoverMenuHandle<ContextMenu>,
    model_loads: u64,
    runner: PopoverMenuHandle<ContextMenu>,
}

impl ThreadView {
    pub(super) fn with_selector_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &ToggleModelSelector, window, cx| {
                this.toggle_model_menu(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleRunnerSelector, window, cx| {
                this.toggle_runner_menu(window, cx);
            }))
    }

    /// Whether the ring's menu is open.
    pub const fn context_menu_open(&self) -> bool {
        self.bar.context.is_some()
    }

    /// Opens or closes the ring's menu, reading the use again.
    pub fn toggle_context_menu(&mut self, cx: &mut Context<Self>) {
        self.bar.context = match self.bar.context {
            Some(_) => None,
            None => Some(false),
        };
        if self.bar.context.is_some() {
            self.store.update(cx, ThreadStore::load_context);
        }
        cx.notify();
    }

    /// Whether the ring's menu shows the breakdown.
    pub const fn shows_context_breakdown(&self) -> bool {
        matches!(self.bar.context, Some(true))
    }

    /// "View Context Breakdown" and "Hide Context Breakdown".
    pub fn toggle_context_breakdown(&mut self, cx: &mut Context<Self>) {
        if let Some(breakdown) = &mut self.bar.context {
            *breakdown = !*breakdown;
        }
        cx.notify();
    }

    /// "Compact Now": compacts the thread, and the ring falls when it is done.
    pub fn compact_now(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, ThreadStore::compact_now);
    }

    /// Whether the model selector is open.
    pub fn model_menu_open(&self) -> bool {
        self.bar.model.is_deployed()
    }

    /// Opens or closes the model selector (⌘⌥/ in the reference).
    pub fn toggle_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.model.toggle(window, cx);
    }

    /// Whether the runner selector is open.
    pub fn runner_menu_open(&self) -> bool {
        self.bar.runner.is_deployed()
    }

    /// Opens or closes the runner selector (⌘⌥. in the reference).
    pub fn toggle_runner_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.runner.toggle(window, cx);
    }

    /// The ring, with its menu over the bar while it is open.
    pub(super) fn render_context_ring(&self, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let share = store.context_usage().and_then(used_share);
        div()
            .id("context-usage-trigger")
            .debug_selector(|| "context-usage-trigger".to_owned())
            .relative()
            .flex()
            .items_center()
            .cursor_pointer()
            .tooltip(Tooltip::text(CONTEXT_WINDOW))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_context_menu(cx)))
            .child(ring(share))
            .when(self.context_menu_open(), |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::BottomRight)
                        .child(self.render_context_menu(cx)),
                ))
            })
            .into_any_element()
    }

    fn render_context_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let usage = store.context_usage().cloned();
        let compacting = store.compacting();
        let can_compact =
            !compacting && !store.is_running() && self.editing.is_none() && usage.is_some();
        let item = |id: &'static str, label: &'static str| {
            h_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .py_0p5()
                .rounded_sm()
                .child(Label::new(label).size(LabelSize::Small))
        };
        let breakdown = self.shows_context_breakdown();
        let breakdown_label = if breakdown {
            HIDE_CONTEXT_BREAKDOWN
        } else {
            VIEW_CONTEXT_BREAKDOWN
        };
        v_flex()
            .id("context-usage-menu")
            .debug_selector(|| "context-usage-menu".to_owned())
            .mb_1()
            .p_1()
            .min_w(px(240.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bar.context = None;
                cx.notify();
            }))
            .child(
                v_flex()
                    .px_2()
                    .py_0p5()
                    .child(
                        Label::new(CONTEXT_WINDOW)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        div()
                            .debug_selector(|| "context-usage-description".to_owned())
                            .child(
                                Label::new(usage_description(usage.as_ref()))
                                    .size(LabelSize::Small),
                            ),
                    ),
            )
            .when_some(usage.filter(|_| breakdown), |this, usage| {
                this.child(
                    v_flex()
                        .debug_selector(|| "context-breakdown".to_owned())
                        .px_2()
                        .py_0p5()
                        .children(breakdown_rows(&usage).into_iter().map(|(name, count)| {
                            h_flex()
                                .debug_selector(move || format!("context-breakdown-{name}"))
                                .justify_between()
                                .gap_4()
                                .child(Label::new(name).size(LabelSize::Small).color(Color::Muted))
                                .child(Label::new(tokens(count)).size(LabelSize::Small))
                        })),
                )
            })
            .child(div().my_0p5().h_px().bg(color(style::BORDER_VARIANT)))
            .child(
                item("context-breakdown-toggle", breakdown_label)
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_context_breakdown(cx))),
            )
            .child(if compacting {
                item("bottom-bar-compacting", COMPACTING).opacity(0.6)
            } else if can_compact {
                item("bottom-bar-compact-now", COMPACT_NOW)
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .on_click(cx.listener(|this, _, _, cx| this.compact_now(cx)))
            } else {
                item("bottom-bar-compact-now-disabled", COMPACT_NOW).opacity(0.5)
            })
    }

    /// The runner selector: the monitor icon, with "Current Machine" on.
    pub(super) fn render_runner_selector(&self, cx: &Context<Self>) -> AnyElement {
        let running = self.store.read(cx).is_running();
        let button = IconButton::new("thread-runner-selector-button", IconName::Screen)
            .icon_size(IconSize::Small)
            .icon_color(Color::Muted);
        div()
            .debug_selector(|| "thread-runner-selector".to_owned())
            .child(
                PopoverMenu::new("thread-runner-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.bar.runner.clone())
                    .menu(move |window, cx| Some(Self::build_runner_menu(running, window, cx)))
                    .trigger_with_tooltip(button, Tooltip::text(CURRENT_MACHINE)),
            )
            .into_any_element()
    }

    fn build_runner_menu(running: bool, window: &mut Window, cx: &mut App) -> Entity<ContextMenu> {
        ContextMenu::build(window, cx, move |mut menu, _, _| {
            menu = menu.header(CHANGE_WHERE_TURNS_RUN).custom_entry(
                |_, _| {
                    h_flex()
                        .debug_selector(|| "runner-current-machine".to_owned())
                        .gap_1p5()
                        .child(Icon::new(IconName::Check).size(IconSize::XSmall))
                        .child(Label::new(CURRENT_MACHINE).size(LabelSize::Small))
                        .into_any_element()
                },
                |_, _| {},
            );
            for (index, runner) in CLOUD_RUNNERS.into_iter().enumerate() {
                menu = menu.custom_row(move |_, _| {
                    h_flex()
                        .debug_selector(move || format!("runner-cloud-{index}-disabled"))
                        .pl(px(18.))
                        .child(
                            Label::new(runner)
                                .size(LabelSize::Small)
                                .color(Color::Disabled),
                        )
                        .into_any_element()
                });
            }
            let note = if running {
                RUNNER_WHILE_RUNNING
            } else {
                CLOUD_RUNNERS_LATER
            };
            menu.separator().custom_row(move |_, _| {
                div()
                    .debug_selector(|| "runner-note".to_owned())
                    .child(Label::new(note).size(LabelSize::XSmall).color(Color::Muted))
                    .into_any_element()
            })
        })
    }

    /// The model selector: the icon of the provider or agent and the model's name, with the
    /// catalog of the providers and agents in its menu.
    pub(super) fn render_model_selector(&self, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let label = store.model_label();
        let icon = match store.next_model().map(|spec| spec.provider.as_str()) {
            Some(CLAUDE_AGENT) => IconName::AiClaude,
            Some("anthropic") => IconName::AiAnthropic,
            Some("openai") => IconName::AiOpenAi,
            Some("chatgpt") => IconName::AiOpenAiGptSub,
            Some("google") => IconName::AiGemini,
            Some("grok") => IconName::AiXAi,
            Some("opencode" | "opencode-go") => IconName::AiOpenCode,
            Some("openrouter") => IconName::AiOpenRouter,
            _ => IconName::AcpRegistry,
        };
        let selector = label.clone();
        let trigger = ButtonLike::new("model-selector-button").child(
            h_flex()
                .debug_selector(move || format!("model-selector-{selector}"))
                .gap_1()
                .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                .child(Label::new(label).size(LabelSize::Small)),
        );
        let store = self.store.downgrade();
        div()
            .debug_selector(|| "model-selector".to_owned())
            .child(
                PopoverMenu::new("model-selector-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.bar.model.clone())
                    .menu(move |window, cx| Some(Self::build_model_menu(&store, window, cx)))
                    .trigger_with_tooltip(trigger, Tooltip::text(SELECT_MODEL)),
            )
            .into_any_element()
    }

    fn build_model_menu(
        store: &WeakEntity<ThreadStore>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ContextMenu> {
        store.update(cx, ThreadStore::open_catalog).ok();
        let store = store.clone();
        ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
            let Some(store_entity) = store.upgrade() else {
                return menu;
            };
            let read = store_entity.read(cx);
            let current = read.next_model().cloned();
            let Some(catalog) = read.catalog().cloned() else {
                return menu
                    .header(SELECT_MODEL)
                    .custom_row(|_, _| menu_note("model-catalog-loading", MODELS_LOADING));
            };
            let mut menu = menu.keep_open_on_confirm(false);
            if catalog
                .sources
                .iter()
                .all(|source| source.models.is_empty())
            {
                menu = menu.custom_row(|_, _| menu_note("model-catalog-empty", NO_MODELS));
            }
            for source in catalog.sources {
                menu = menu.header(source_title(&source.id, source.agent));
                if let Some(failure) = source.failure.clone() {
                    let id = source.id.clone();
                    menu = menu.custom_row(move |_, _| {
                        div()
                            .debug_selector({
                                let id = id.clone();
                                move || format!("model-source-failure-{id}")
                            })
                            .max_w(px(320.))
                            .child(
                                Label::new(failure.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .into_any_element()
                    });
                }
                for model in source.models {
                    let spec = model.spec.clone();
                    let selected = current.as_ref() == Some(&spec);
                    let selector = format!("model-{spec}");
                    let name = model.name.clone();
                    let store = store.clone();
                    menu = menu.custom_entry(
                        move |_, _| model_row(selector.clone(), name.clone(), selected),
                        move |_, cx| {
                            let spec = spec.clone();
                            store
                                .update(cx, |store, cx| store.choose_model(spec, cx))
                                .ok();
                        },
                    );
                }
            }
            menu
        })
    }

    /// Opens the model selector again when the catalog it waited for arrives, so it lists it.
    pub(super) fn refresh_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self.store.read(cx).catalog_loads();
        if loaded == self.bar.model_loads {
            return;
        }
        self.bar.model_loads = loaded;
        if self.bar.model.is_deployed() {
            self.store.update(cx, |store, _| store.show_catalog());
            self.bar.model.hide(cx);
            self.bar.model.show(window, cx);
        }
    }
}

/// The header of a source: the provider's id, or the agent's name as the reference groups it.
fn source_title(id: &str, agent: bool) -> String {
    match (id, agent) {
        (CLAUDE_AGENT, _) => "Claude Agent (ACP)".to_owned(),
        (id, true) => format!("{id} (ACP)"),
        (id, false) => id.to_owned(),
    }
}

fn model_row(selector: String, name: String, selected: bool) -> AnyElement {
    h_flex()
        .debug_selector(move || selector)
        .gap_1p5()
        .child(div().w(px(14.)).when(selected, |this| {
            this.child(Icon::new(IconName::Check).size(IconSize::XSmall))
        }))
        .child(Label::new(name).size(LabelSize::Small))
        .into_any_element()
}

fn menu_note(selector: &'static str, text: &'static str) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}
