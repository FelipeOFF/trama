//! The subagents in the thread's view (#169), as the reference: the card of each subagent in the
//! parent's transcript (`subagent-activity`), with its state, "Stop Subagent" and the click or
//! ⌥↩ that opens its thread; the "Subagents" list of the bottom bar
//! (`bottom-bar-subagents-list`); the icon of the agent beside what it sent its subagent; and the
//! composer of a subagent's thread, which its agent runs, closed with the reference's reason.

use editor::display_map::BlockContext;
use editor::{MultiBufferOffset, ToOffset as _};
use gpui::{Entity, WeakEntity};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu, PopoverMenuHandle};

use super::ThreadView;
use crate::assets::{SUBAGENT_ICON, SUBAGENT_QUEUED_ICON};
use crate::thread_store::SUBAGENT_CANT_CONTINUE;
use crate::transcript::{SubagentCard, SubagentKey, SubagentState};
use crate::{OpenSubagentAsPrimary, OpenSubagentInTab};

/// The header of the bottom bar's list, as the reference.
pub const SUBAGENTS: &str = "Subagents";
/// The card's button that stops a running subagent, as the reference's `stop-subagent`.
pub const STOP_SUBAGENT: &str = "Stop Subagent";

/// The card's tooltip, as the reference's: a click opens a tab, and the modifier the primary.
pub const CLICK_TO_OPEN_IN_TAB: &str = "Click to open in a tab";
pub const CLICK_TO_OPEN_AS_PRIMARY: &str = "+ click to open as primary";

/// Whether a click on a subagent's card opens its thread in a tab (L150): a plain click does, and
/// the platform's modifier (⌘) opens it as the primary thread.
pub fn opens_in_tab(modifiers: &gpui::Modifiers, cx: &App) -> bool {
    !modifiers.secondary(cx)
}

const AGENT_AVATAR_SIZE: Pixels = px(20.);
const AGENT_AVATAR_GAP: Pixels = px(12.);

/// The robot of a subagent, the queued one while it waits to start.
pub fn subagent_icon(queued: bool) -> Icon {
    Icon::from_path(if queued {
        SUBAGENT_QUEUED_ICON
    } else {
        SUBAGENT_ICON
    })
}

/// The bottom bar's menu of the thread's subagents.
pub(super) type SubagentsMenu = PopoverMenuHandle<ContextMenu>;

impl ThreadView {
    /// Opens the thread of the subagent (#169, #184) as the primary thread, or in a tab of the
    /// file pane (#210).
    pub fn open_subagent(&self, key: SubagentKey, in_tab: bool, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.open_subagent(key, in_tab, cx));
    }

    /// "Stop Subagent" on the card of the subagent (#169).
    pub fn stop_subagent(&self, key: SubagentKey, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.stop_subagent(key, cx));
    }

    /// Whether the bottom bar's list of the thread's subagents is open.
    pub fn subagents_list_open(&self) -> bool {
        self.subagents_menu.is_deployed()
    }

    /// Opens or closes the bottom bar's list of the thread's subagents.
    pub fn toggle_subagents_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subagents_menu.toggle(window, cx);
    }

    /// ⌥↩ on a subagent's card opens its thread, as the reference's `OpenSubagentAsPrimary`, and
    /// ⌥⇧↩ opens it in a tab, as its `OpenSubagentInTab` (#210).
    pub(super) fn open_subagent_at_caret(&self, in_tab: bool, cx: &mut Context<Self>) -> bool {
        let caret = {
            let editor = self.editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let MultiBufferOffset(caret) = editor
                .selections
                .newest_anchor()
                .head()
                .to_offset(&snapshot);
            caret
        };
        let Some(session) = self
            .shown(cx)
            .subagent_at(caret)
            .map(|card| card.key.clone())
        else {
            return false;
        };
        self.open_subagent(session, in_tab, cx);
        true
    }

    /// ⌥↩ and ⌥⇧↩ on a subagent's card, which leave other keys to the actions below.
    pub(super) fn with_subagent_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &OpenSubagentAsPrimary, _, cx| {
                if !this.open_subagent_at_caret(false, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSubagentInTab, _, cx| {
                if !this.open_subagent_at_caret(true, cx) {
                    cx.propagate();
                }
            }))
    }

    /// The bottom bar's "Subagents" button and list, when the thread started any.
    pub(super) fn render_subagents_button(&self, cx: &Context<Self>) -> AnyElement {
        let count = self.store.read(cx).subagents().len();
        if count == 0 {
            return gpui::Empty.into_any_element();
        }
        let button = Button::new("bottom-bar-subagents-button", count.to_string())
            .start_icon(subagent_icon(false).size(IconSize::Small))
            .size(ButtonSize::Compact);
        let view = cx.entity().downgrade();
        let store = self.store.downgrade();
        div()
            .debug_selector(|| "bottom-bar-subagents-button".to_owned())
            .child(
                PopoverMenu::new("bottom-bar-subagents-popover")
                    .anchor(gpui::Anchor::BottomRight)
                    .attach(gpui::Anchor::TopRight)
                    .with_handle(self.subagents_menu.clone())
                    .menu(move |window, cx| {
                        let cards = store.upgrade()?.read(cx).subagents();
                        (!cards.is_empty()).then(|| subagents_menu(&cards, &view, window, cx))
                    })
                    .trigger_with_tooltip(button, ui::Tooltip::text(SUBAGENTS)),
            )
            .into_any_element()
    }

    /// The composer of a subagent's thread, closed with the reference's reason (#169).
    pub(super) fn render_subagent_read_only(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.store.read(cx).subagent_parent()?;
        Some(
            h_flex()
                .debug_selector(|| "subagent-read-only".to_owned())
                .px_3()
                .py_1()
                .gap_1p5()
                .child(
                    subagent_icon(false)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(SUBAGENT_CANT_CONTINUE)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        )
    }
}

/// The list of the bottom bar: each subagent with its state, which opens its thread.
fn subagents_menu(
    cards: &[SubagentCard],
    view: &WeakEntity<ThreadView>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, |mut menu, _, _| {
        menu = menu.custom_row(|_, _| {
            div()
                .debug_selector(|| "bottom-bar-subagents-list".to_owned())
                .child(
                    Label::new(SUBAGENTS)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element()
        });
        for card in cards {
            let row = card.clone();
            let session = card.key.clone();
            let view = view.clone();
            menu = menu.custom_entry(
                move |_, _| {
                    let selector = format!("bottom-bar-subagent-{}", row.key);
                    h_flex()
                        .debug_selector(move || selector)
                        .gap_1p5()
                        .child(
                            subagent_icon(row.state == SubagentState::Queued)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(Label::new(row.title.clone()).size(LabelSize::Small))
                        .children(row.state.label().map(|label| {
                            Label::new(label)
                                .size(LabelSize::XSmall)
                                .color(state_color(row.state))
                        }))
                        .into_any_element()
                },
                move |_, cx| {
                    let session = session.clone();
                    view.update(cx, |view, cx| view.open_subagent(session, false, cx))
                        .ok();
                },
            );
        }
        menu
    })
}

const fn state_color(state: SubagentState) -> Color {
    match state {
        SubagentState::Running => Color::Accent,
        SubagentState::Failed => Color::Error,
        SubagentState::Queued | SubagentState::Stopped | SubagentState::Done => Color::Muted,
    }
}

/// The card of a subagent in the transcript, as the reference's `subagent-activity`: the robot,
/// the title and the state, and "Stop Subagent" while it can stop. A click opens its thread in a
/// tab of the file pane, and ⌘-click as the primary thread (L150).
pub(super) fn render_subagent_card(
    card: &SubagentCard,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let session = card.key.clone();
    let id = format!("subagent-activity-{session}");
    let state = card.state;
    let open = {
        let (view, session) = (view.clone(), session.clone());
        move |event: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            let session = session.clone();
            let in_tab = opens_in_tab(&event.modifiers(), cx);
            view.update(cx, |view, cx| view.open_subagent(session, in_tab, cx))
                .ok();
        }
    };
    let stoppable = state.stoppable();
    let stop = stoppable.then(|| {
        let (view, session) = (view.clone(), session.clone());
        let selector = format!("stop-subagent-{session}");
        div().debug_selector(move || selector).child(
            Button::new(
                SharedString::from(format!("stop-subagent-{session}")),
                STOP_SUBAGENT,
            )
            .size(ButtonSize::Compact)
            .start_icon(Icon::new(IconName::Stop).size(IconSize::XSmall))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let session = session.clone();
                view.update(cx, |view, cx| view.stop_subagent(session, cx))
                    .ok();
            }),
        )
    });
    let selector = id.clone();
    let state_selector = format!("subagent-state-{session}-{}", state.name());
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .ml(cx.margins.gutter.full_width())
        .h(cx.line_height)
        .px_1p5()
        .gap_1p5()
        .rounded_sm()
        .cursor_pointer()
        .hover(|this| this.bg(crate::style::color(crate::style::ROW_HOVER)))
        .tooltip(|_, cx| {
            let modifier = if cx.platform_info().is_mac() {
                "⌘"
            } else {
                "Ctrl"
            };
            ui::Tooltip::with_meta(
                CLICK_TO_OPEN_IN_TAB,
                None,
                format!("{modifier} {CLICK_TO_OPEN_AS_PRIMARY}"),
                cx,
            )
        })
        .child(
            subagent_icon(state == SubagentState::Queued)
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(Label::new(card.title.clone()))
        .child(
            div()
                .debug_selector(move || state_selector)
                .children(state.label().map(|label| {
                    Label::new(label)
                        .size(LabelSize::Small)
                        .color(state_color(state))
                })),
        )
        .children(stop)
        .on_click(open)
        .into_any_element()
}

/// The icon of the agent that started the subagent, in the gutter beside the first line of what
/// it sent, where the person's avatar sits beside hers.
pub(super) fn render_agent_avatar(icon: IconName, cx: &mut BlockContext) -> AnyElement {
    let left = (cx.margins.gutter.full_width() - AGENT_AVATAR_SIZE - AGENT_AVATAR_GAP).max(px(0.));
    div()
        .relative()
        .child(
            div()
                .debug_selector(|| "agent-avatar".to_owned())
                .absolute()
                .left(left)
                .top((cx.line_height - AGENT_AVATAR_SIZE) / 2.)
                .size(AGENT_AVATAR_SIZE)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted)),
        )
        .into_any_element()
}
