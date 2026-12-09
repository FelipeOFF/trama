//! The model and context controls of the composer bar (#151, L05), as the reference's
//! `render_bottom_bar_context_window` and `ModelSelector`.
//!
//! - The ring is the use of the model's context window, from the usage of the thread's last
//!   request. Its menu (#168) has the bar of the use with the trigger's marker, the numbers,
//!   "View Context Breakdown" with what the request carries by category and by tool, "Compact
//!   Now", "Soft Compaction" and "Automatic Compaction".
//! - The model selector lists the models of the providers and of the external agents in one
//!   menu, with a search (#160); the one chosen runs the next turn.
//!
//! The runner selector stays out until the remote runner of the account and server milestone
//! (L64).

use gpui::{AnyElement, PathBuilder, Stateful, anchored, canvas, deferred, point, relative};
use trama_runtime::{CLAUDE_AGENT, ContextBreakdown, ContextUsage};
use ui::prelude::*;
use ui::{ButtonLike, PopoverMenu, PopoverMenuHandle, Tooltip};

use super::ThreadView;
use super::model_picker::{ModelPicker, SELECT_MODEL};
use crate::model_picker_settings::ModelPickerSettings;
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::{CycleFavoriteModels, ToggleModelSelector};

/// The reference's texts of the ring's menu.
pub const CONTEXT_WINDOW: &str = "Context Window";
pub const CONTEXT_UNAVAILABLE: &str = "Context usage unavailable";
pub const COMPACT_NOW: &str = "Compact Now";
pub const COMPACTING: &str = "Compacting";
pub const VIEW_CONTEXT_BREAKDOWN: &str = "View Context Breakdown";
pub const HIDE_CONTEXT_BREAKDOWN: &str = "Hide Context Breakdown";
pub const SOFT_COMPACTION: &str = "Soft Compaction";
pub const AUTOMATIC_COMPACTION: &str = "Automatic Compaction";
pub const COMPACT_AT: &str = "Compact at";

/// The width of the ring's menu, as print 19.
const MENU_WIDTH: f32 = 352.;

/// The colors of the categories of the breakdown, as prints 19 and 20; the reference's colors of
/// the thinking blocks and of the compaction were not in a print.
const SYSTEM_PROMPT_COLOR: u32 = 0x00a0_a4aa;
const TOOL_DEFINITIONS_COLOR: u32 = 0x005b_63c9;
const USER_MESSAGES_COLOR: u32 = 0x00c4_a07a;
const ASSISTANT_PROSE_COLOR: u32 = 0x00b7_8bd8;
const TOOL_INPUTS_COLOR: u32 = 0x007d_b8c4;
const TOOL_OUTPUTS_COLOR: u32 = 0x00d0_757a;
const THINKING_COLOR: u32 = 0x0098_c379;
const COMPACTION_COLOR: u32 = 0x00e5_c07b;

/// The size of the ring, in pixels, as the bar's icons.
const RING: f32 = 14.;
const RING_STROKE: f32 = 1.75;

/// A count of tokens, short: `950`, `12.3k`, `1M`.
pub fn tokens(count: u64) -> String {
    #[allow(
        clippy::cast_precision_loss,
        reason = "a short count of tokens needs no more than an `f64` holds"
    )]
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
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "the share is clamped between 0 and 1, which an `f32` holds"
    )]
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

/// A size in bytes, as the reference's breakdown: `512B`, `188.0KB`, `1.2MB`, in powers of 1000.
///
/// The reference formats each row with Zed's `util::size::format_file_size(bytes, true)`
/// (`render_prompt_structure_breakdown::{closure#1}`), the same function this uses.
pub fn byte_size(bytes: u64) -> String {
    util::size::format_file_size(bytes, true)
}

/// A share from 0 to 1 as a percentage: `36.4%`.
pub fn percent(share: f32) -> String {
    format!("{:.1}%", share * 100.)
}

/// A row of the breakdown: a category, or a tool under "Tool Outputs".
#[derive(Debug, Clone, PartialEq)]
pub struct BreakdownRow {
    pub name: String,
    pub bytes: u64,
    /// The share of everything the request carries, from 0 to 1.
    pub share: f32,
    pub color: u32,
    /// The tools of "Tool Outputs", the largest first.
    pub tools: Vec<Self>,
}

/// The rows of the breakdown, as the reference's: the categories that carry something, the
/// largest first, with a row per tool under "Tool Outputs".
pub fn breakdown_rows(breakdown: &ContextBreakdown) -> Vec<BreakdownRow> {
    let total = breakdown.total();
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "a share from 0 to 1 fits an `f32`"
    )]
    let share = |bytes: u64| {
        if total == 0 {
            0.
        } else {
            (bytes as f64 / total as f64) as f32
        }
    };
    let row = |name: &str, bytes: u64, color: u32| BreakdownRow {
        name: name.to_owned(),
        bytes,
        share: share(bytes),
        color,
        tools: Vec::new(),
    };
    let mut rows = vec![
        row(
            "System Prompt",
            breakdown.system_prompt,
            SYSTEM_PROMPT_COLOR,
        ),
        row(
            "Tool Definitions",
            breakdown.tool_definitions,
            TOOL_DEFINITIONS_COLOR,
        ),
        row(
            "User Messages",
            breakdown.user_messages,
            USER_MESSAGES_COLOR,
        ),
        row(
            "Assistant Prose",
            breakdown.assistant_prose,
            ASSISTANT_PROSE_COLOR,
        ),
        row("Tool Inputs", breakdown.tool_inputs, TOOL_INPUTS_COLOR),
        BreakdownRow {
            tools: breakdown
                .tool_outputs
                .iter()
                .filter(|(_, bytes)| *bytes > 0)
                .map(|(tool, bytes)| row(tool, *bytes, TOOL_OUTPUTS_COLOR))
                .collect(),
            ..row(
                "Tool Outputs",
                breakdown.tool_output_bytes(),
                TOOL_OUTPUTS_COLOR,
            )
        },
        row("Thinking Blocks", breakdown.thinking, THINKING_COLOR),
        row("Compaction", breakdown.compaction, COMPACTION_COLOR),
    ];
    rows.retain(|row| row.bytes > 0);
    rows.sort_by_key(|row| std::cmp::Reverse(row.bytes));
    rows
}

/// Where the trigger of the compaction falls in the window, from 0 to 1.
pub fn trigger_share(usage: &ContextUsage) -> Option<f32> {
    let (at, window) = (usage.compact_at?, usage.window?);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "the share is clamped between 0 and 1, which an `f32` holds"
    )]
    (window > 0).then(|| (at as f64 / window as f64).clamp(0., 1.) as f32)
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

/// The bar of the use, as wide as the menu: blue with the breakdown closed and split in the
/// colors of the rows with it open, with a light marker where the compaction triggers.
fn usage_bar(usage: &ContextUsage, rows: Option<&[BreakdownRow]>) -> impl IntoElement {
    let used = used_share(usage).unwrap_or_default();
    let fill = match rows {
        Some(rows) => h_flex()
            .h_full()
            .w(relative(used))
            .overflow_hidden()
            .rounded_full()
            .children(rows.iter().map(|row| {
                let name = row.name.clone();
                div()
                    .debug_selector(move || format!("context-usage-bar-{name}"))
                    .h_full()
                    .w(relative(row.share))
                    .bg(color(row.color))
            }))
            .into_any_element(),
        None => div()
            .debug_selector(|| "context-usage-bar-fill".to_owned())
            .h_full()
            .w(relative(used))
            .rounded_full()
            .bg(color(style::ACCENT))
            .into_any_element(),
    };
    div()
        .debug_selector(|| "context-usage-bar".to_owned())
        .relative()
        .w_full()
        .h(px(10.))
        .flex()
        .items_center()
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(color(style::BORDER_VARIANT))
                .child(fill),
        )
        .when_some(trigger_share(usage), |this, at| {
            this.child(
                div()
                    .debug_selector(|| "context-usage-marker".to_owned())
                    .absolute()
                    .top_0()
                    .left(relative(at))
                    .ml(px(-1.5))
                    .w(px(3.))
                    .h(px(10.))
                    .rounded_full()
                    .bg(color(style::TEXT)),
            )
        })
}

/// "146.6k / 6.2k" on the left and "Compact at 6.2k" on the right.
fn usage_numbers(usage: &ContextUsage) -> impl IntoElement {
    let used = usage.used.map(tokens).unwrap_or_default();
    h_flex()
        .debug_selector(|| "context-usage-numbers".to_owned())
        .justify_between()
        .child(
            h_flex()
                .gap_1()
                .child(Label::new(used).size(LabelSize::Small))
                .when_some(usage.window, |this, window| {
                    this.child(
                        Label::new("/")
                            .size(LabelSize::Small)
                            .color(Color::Disabled),
                    )
                    .child(
                        Label::new(tokens(window))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                }),
        )
        .when_some(usage.compact_at, |this, at| {
            this.child(
                h_flex()
                    .debug_selector(|| "context-compact-at".to_owned())
                    .gap_1()
                    .child(
                        Label::new(COMPACT_AT)
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .child(Label::new(tokens(at)).size(LabelSize::Small)),
            )
        })
}

/// A row of the breakdown: the marker in the category's color, the name, a faint leader, the
/// size and the share; a tool's row is indented under "Tool Outputs".
fn breakdown_row(row: &BreakdownRow, tool: bool) -> AnyElement {
    let name = row.name.clone();
    h_flex()
        .debug_selector(move || {
            if tool {
                format!("context-breakdown-tool-{name}")
            } else {
                format!("context-breakdown-{name}")
            }
        })
        .w_full()
        .gap_2()
        .when(tool, Styled::pl_4)
        .child(
            div()
                .w(px(3.))
                .h(px(14.))
                .rounded_full()
                .bg(color(row.color)),
        )
        .child(Label::new(row.name.clone()))
        .child(div().flex_1().h_px().bg(color(style::BORDER_VARIANT)))
        .child(Label::new(byte_size(row.bytes)))
        .child(
            div()
                .w(px(48.))
                .flex()
                .justify_end()
                .child(Label::new(percent(row.share)).color(Color::Muted)),
        )
        .into_any_element()
}

/// A row of the ring's menu.
fn menu_item(id: &'static str, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .w_full()
        .px_2()
        .py_0p5()
        .gap_1()
        .rounded_sm()
        .child(Label::new(label))
}

/// A row of the ring's menu that does something on a click.
fn menu_action(id: &'static str, label: &'static str) -> Stateful<Div> {
    menu_item(id, label)
        .cursor_pointer()
        .hover(|this| this.bg(color(style::ROW_HOVER)))
}

fn divider() -> Div {
    div()
        .my_1()
        .h_px()
        .w_full()
        .bg(color(style::BORDER_VARIANT))
}

/// "Context Window", with the bar and the numbers once the use is measured, or the description.
fn usage_header(usage: Option<&ContextUsage>, rows: Option<&[BreakdownRow]>) -> impl IntoElement {
    v_flex()
        .px_2()
        .pt_0p5()
        .gap_1p5()
        .child(
            Label::new(CONTEXT_WINDOW)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .child(match usage {
            Some(usage) if usage.used.is_some() => v_flex()
                .gap_1()
                .child(usage_bar(usage, rows))
                .child(usage_numbers(usage))
                .into_any_element(),
            _ => div()
                .debug_selector(|| "context-usage-description".to_owned())
                .child(Label::new(usage_description(usage)).size(LabelSize::Small))
                .into_any_element(),
        })
}

/// The menus of the composer bar: the ring's, open with or without the breakdown, and the
/// model selector.
#[derive(Default)]
pub struct BarMenus {
    /// `Some` while the ring's menu is open, with whether it shows the breakdown.
    context: Option<bool>,
    model: PopoverMenuHandle<ModelPicker>,
    /// Whether the menu of the thinking effort is open (#183).
    pub(super) effort: bool,
    /// The agent's menu that is open (#183).
    pub(super) agent: Option<super::agent_menus::AgentMenu>,
    /// The model picker the selector opened last, for the tests and the screenshots.
    picker: std::rc::Rc<std::cell::RefCell<Option<gpui::WeakEntity<ModelPicker>>>>,
}

impl ThreadView {
    pub(super) fn with_selector_actions(element: Div, cx: &Context<Self>) -> Div {
        Self::with_effort_actions(element, cx)
            .on_action(cx.listener(|this, _: &ToggleModelSelector, window, cx| {
                this.toggle_model_menu(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CycleFavoriteModels, _, cx| {
                this.cycle_favorite_models(cx);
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

    /// Whether the automatic compaction is on, as "Automatic Compaction" shows it.
    pub fn automatic_compaction(&self, cx: &App) -> bool {
        self.store
            .read(cx)
            .context_usage()
            .is_none_or(|usage| usage.automatic)
    }

    /// Whether the thread compacts by soft compaction, as "Soft Compaction" shows it (#180).
    pub fn soft_compaction(&self, cx: &App) -> bool {
        self.store
            .read(cx)
            .context_usage()
            .is_some_and(|usage| usage.soft)
    }

    /// "Automatic Compaction" (#168): turns the compaction at the trigger on or off, for the
    /// thread alone (#180).
    pub fn toggle_automatic_compaction(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, ThreadStore::toggle_automatic_compaction);
    }

    /// "Soft Compaction" (#180): turns the thread's soft compaction on or off, as the
    /// reference's `toggle_soft_compaction`.
    pub fn toggle_soft_compaction(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, ThreadStore::toggle_soft_compaction);
    }

    /// Whether the model selector is open.
    pub fn model_menu_open(&self) -> bool {
        self.bar.model.is_deployed()
    }

    /// ⌥⇥: the next turn runs on the favorite after the current model, in the order of
    /// `model_picker.favorites`, back to the first after the last; without the current model among
    /// them, on the first.
    pub fn cycle_favorite_models(&mut self, cx: &mut Context<Self>) {
        let favorites = ModelPickerSettings::load(&self.settings_file).favorites;
        let current = self.store.read(cx).next_model().cloned();
        let at = current
            .and_then(|spec| favorites.iter().position(|favorite| favorite.is(&spec)))
            .map_or(0, |at| (at + 1) % favorites.len());
        if let Some(favorite) = favorites.get(at) {
            let spec = favorite.spec();
            self.store
                .update(cx, |store, cx| store.choose_model(spec, cx));
        }
    }

    /// The open model picker.
    pub fn model_picker(&self) -> Option<gpui::Entity<ModelPicker>> {
        if !self.model_menu_open() {
            return None;
        }
        self.bar
            .picker
            .borrow()
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
    }

    /// Opens or closes the model selector (⌘⌥/ in the reference).
    pub fn toggle_model_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bar.model.toggle(window, cx);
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
        let usage = self.store.read(cx).context_usage().cloned();
        let breakdown = self.shows_context_breakdown();
        let rows = usage
            .as_ref()
            .map(|usage| breakdown_rows(&usage.breakdown))
            .unwrap_or_default();
        let toggle = menu_item(
            "context-breakdown-toggle",
            if breakdown {
                HIDE_CONTEXT_BREAKDOWN
            } else {
                VIEW_CONTEXT_BREAKDOWN
            },
        )
        .cursor_pointer()
        .child(
            Icon::new(if breakdown {
                IconName::Close
            } else {
                IconName::ChevronUpDown
            })
            .size(IconSize::XSmall)
            .color(Color::Muted),
        )
        .when(breakdown, |this| this.bg(color(style::ROW_SELECTED)))
        .hover(|this| this.bg(color(style::ROW_HOVER)))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_context_breakdown(cx)));
        v_flex()
            .id("context-usage-menu")
            .debug_selector(|| "context-usage-menu".to_owned())
            .mb_1()
            .p_1()
            .w(px(MENU_WIDTH))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.bar.context = None;
                cx.notify();
            }))
            .child(usage_header(
                usage.as_ref(),
                breakdown.then_some(rows.as_slice()),
            ))
            .child(divider())
            .when(breakdown, |this| {
                this.child(
                    v_flex()
                        .debug_selector(|| "context-breakdown".to_owned())
                        .id("context-breakdown-rows")
                        .max_h(rems(20.))
                        .overflow_y_scroll()
                        .px_2()
                        .pb_1()
                        .gap_1()
                        .children(rows.iter().flat_map(|row| {
                            std::iter::once(breakdown_row(row, false))
                                .chain(row.tools.iter().map(|tool| breakdown_row(tool, true)))
                        })),
                )
            })
            .child(toggle)
            .child(divider())
            .children(self.compaction_actions(usage.is_some(), cx))
    }

    /// "Compact Now", and "Soft Compaction" and "Automatic Compaction", the thread's modes, each
    /// with its check when on (#180).
    fn compaction_actions(&self, measured: bool, cx: &Context<Self>) -> [Stateful<Div>; 3] {
        let compacting = self.store.read(cx).compacting();
        let can_compact = !compacting && self.editing.is_none() && measured;
        let can_change = measured && !self.store.read(cx).changing_compaction_mode();
        [
            if compacting {
                menu_item("bottom-bar-compacting", COMPACTING).opacity(0.6)
            } else if can_compact {
                menu_action("bottom-bar-compact-now", COMPACT_NOW)
                    .on_click(cx.listener(|this, _, _, cx| this.compact_now(cx)))
            } else {
                menu_item("bottom-bar-compact-now-disabled", COMPACT_NOW).opacity(0.5)
            },
            mode_item(
                "bottom-bar-soft-compaction",
                SOFT_COMPACTION,
                self.soft_compaction(cx),
                can_change.then(|| {
                    cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                        this.toggle_soft_compaction(cx);
                    })
                }),
            ),
            mode_item(
                "bottom-bar-auto-compaction",
                AUTOMATIC_COMPACTION,
                self.automatic_compaction(cx),
                can_change.then(|| {
                    cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                        this.toggle_automatic_compaction(cx);
                    })
                }),
            ),
        ]
    }

    /// The model selector: the icon of the provider or agent and the model's name, with the
    /// catalog of the providers and agents in its menu.
    pub(super) fn render_model_selector(&self, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let label = store.model_label();
        let icon = provider_icon(store.next_model().map(|spec| spec.provider.as_str()));
        let selector = store
            .next_model()
            .map(|spec| spec.model.clone())
            .unwrap_or_default();
        let trigger = ButtonLike::new("model-selector-button").child(
            h_flex()
                .debug_selector(move || format!("model-selector-{selector}"))
                .gap_1()
                .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                .child(Label::new(label).size(LabelSize::Small)),
        );
        let store = self.store.downgrade();
        let settings_file = self.settings_file.clone();
        let opened = self.bar.picker.clone();
        div()
            .debug_selector(|| "model-selector".to_owned())
            .child(
                PopoverMenu::new("model-selector-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.bar.model.clone())
                    .menu(move |window, cx| {
                        let picker = ModelPicker::build(&store, settings_file.clone(), window, cx);
                        *opened.borrow_mut() = Some(picker.downgrade());
                        Some(picker)
                    })
                    .trigger_with_tooltip(trigger, Tooltip::text(SELECT_MODEL)),
            )
            .into_any_element()
    }
}

/// A mode of the thread in the context menu, with its check when on; it changes on a click while
/// `toggle` is there.
fn mode_item(
    id: &'static str,
    label: &'static str,
    on: bool,
    toggle: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
) -> Stateful<Div> {
    match toggle {
        Some(toggle) => menu_action(id, label).on_click(toggle),
        None => menu_item(id, label),
    }
    .justify_between()
    .when(on, |this| {
        this.child(
            div().debug_selector(move || format!("{id}-check")).child(
                Icon::new(IconName::Check)
                    .size(IconSize::Small)
                    .color(Color::Accent),
            ),
        )
    })
}

/// The icon of the provider or agent of a model, as the model selector shows it.
pub(super) fn provider_icon(provider: Option<&str>) -> IconName {
    match provider {
        Some(CLAUDE_AGENT) => IconName::AiClaude,
        Some("anthropic") => IconName::AiAnthropic,
        Some("openai") => IconName::AiOpenAi,
        Some("chatgpt") => IconName::AiOpenAiGptSub,
        Some("google") => IconName::AiGemini,
        Some("grok") => IconName::AiXAi,
        Some("opencode" | "opencode-go") => IconName::AiOpenCode,
        Some("openrouter") => IconName::AiOpenRouter,
        _ => IconName::AcpRegistry,
    }
}

impl ThreadView {
    pub(super) fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let muted = |name| Icon::new(name).size(IconSize::Small).color(Color::Muted);
        let place = store.place().cloned();
        let running = store.is_running();
        let can_send = self.can_send(cx);
        h_flex()
            .h(px(36.))
            .flex_none()
            .px_3()
            .justify_between()
            .border_t_1()
            .border_color(color(style::BORDER))
            .child(
                h_flex()
                    .gap_1p5()
                    // A thread without a project (#155) has no checkout nor branch to show.
                    .when_some(
                        place.and_then(|place| Some((place.project?, place.branch))),
                        |this, (project, branch)| {
                            this.child(
                                self.render_checkout_chip(checkout_chip(project, branch), cx),
                            )
                        },
                    )
                    .children(self.render_attached_projects(cx))
                    // "Add Project to Thread" (#150) also applies to a thread without a project.
                    .child(self.render_add_project_button()),
            )
            .child(
                h_flex()
                    .gap_2p5()
                    .child(self.render_subagents_button(cx))
                    .child(self.render_terminals_button(cx))
                    .child(self.render_context_ring(cx))
                    .child(muted(IconName::Chat))
                    .children(self.render_options_menu(cx))
                    .children(self.render_mode_selector(cx))
                    .children(self.render_effort_selector(cx))
                    .child(self.render_model_selector(cx))
                    .when(running && can_send, |this| {
                        this.child(
                            div().debug_selector(|| "send-now".to_owned()).child(
                                Button::new("send-now", "Send Now")
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_now(window, cx);
                                    })),
                            ),
                        )
                    })
                    .child(self.render_send_button(running, can_send, cx)),
            )
    }
}

/// The chip of the checkout in the bar: the project and, in git, the branch.
fn checkout_chip(project: String, branch: Option<String>) -> impl IntoElement {
    let selector = project.clone();
    h_flex()
        .debug_selector(|| "bar-checkout".to_owned())
        .gap_1p5()
        .child(
            Icon::new(IconName::Folder)
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(
            div()
                .debug_selector(move || format!("bar-project-{selector}"))
                .child(Label::new(project).size(LabelSize::Small)),
        )
        .when_some(branch, |this, branch| {
            let selector = branch.clone();
            this.child(Label::new("/").size(LabelSize::Small).color(Color::Muted))
                .child(
                    div()
                        .debug_selector(move || format!("bar-branch-{selector}"))
                        .child(
                            Label::new(branch)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
        })
}
