//! A subthread in a tab of the file pane (#210, L150), as the reference's `SubagentTab`.
//!
//! The tab shows the child's whole view, its transcript and its composer, beside the parent, and
//! follows the child's turns as they run. "Open as Primary" takes the child to the main thread.

use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Window};
use ui::{Tooltip, prelude::*};

use crate::OpenAsPrimary;
use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};
use crate::thread_view::{STOP_SUBAGENT, ThreadView};
use crate::transcript::SubagentKey;
use trama_core::{ThreadId, ThreadStatus};
use trama_runtime::{ChildKind, Progress};

/// The reference gives the attached agent and the interactive child different promotion keys.
pub const SUBAGENT_TAB_CONTEXT: &str = "SubagentTab";
pub const SUBTHREAD_TAB_CONTEXT: &str = "SubthreadTab";
/// The tab's button that takes the subthread to the main thread, as the reference's.
pub const OPEN_AS_PRIMARY: &str = "Open as Primary";

/// What the tab asks of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubthreadTabEvent {
    /// "Open as Primary": the thread opens as the main one.
    OpenAsPrimary(ThreadId),
    /// "Back to Parent Thread", as the reference's `open-parent-thread`: the parent shows.
    OpenParent(ThreadId),
}

/// The tab of a subthread: its thread, its view and the title the sidebar lists.
pub struct SubthreadTab {
    thread: ThreadId,
    view: Entity<ThreadView>,
    title: SharedString,
    /// The thread's parent, when it is a subagent's, for the way back.
    parent: Option<ThreadId>,
    /// Whether the thread is a native subagent that runs or waits for a slot, which the tab's
    /// header can stop (L114).
    stoppable: bool,
    /// The tab's own focus, outside the thread's editor.
    focus: FocusHandle,
}

impl std::fmt::Debug for SubthreadTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubthreadTab")
            .field("thread", &self.thread)
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<SubthreadTabEvent> for SubthreadTab {}

impl SubthreadTab {
    pub fn new(
        thread: ThreadId,
        view: Entity<ThreadView>,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let parent = view.read(cx).store().read(cx).subagent_parent();
        Self {
            thread,
            view,
            title,
            parent,
            stoppable: false,
            focus: cx.focus_handle(),
        }
    }

    /// The thread the tab shows.
    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// The thread's view, with its transcript and composer.
    pub const fn view(&self) -> &Entity<ThreadView> {
        &self.view
    }

    pub(crate) fn split(tab: &Entity<Self>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let tab = tab.read(cx);
        let (thread, title) = (tab.thread, tab.title.clone());
        let (parent, stoppable) = (tab.parent, tab.stoppable);
        let view = tab.view.clone();
        let view = ThreadView::split(&view, window, cx);
        cx.new(|cx| Self {
            thread,
            view,
            title,
            parent,
            stoppable,
            focus: cx.focus_handle(),
        })
    }

    /// The tab's title: the thread's.
    pub fn title(&self) -> SharedString {
        self.title.clone()
    }

    /// Follows the thread as the sidebar lists it: its title, its parent and whether it can stop.
    pub fn follow_row(&mut self, row: &ThreadRow, cx: &mut Context<Self>) {
        let title = SharedString::from(row.title.clone());
        let parent = row
            .kind
            .is_some_and(ChildKind::is_subagent)
            .then_some(row.parent)
            .flatten();
        let stoppable = row.kind == Some(ChildKind::NativeSubagent)
            && (row.progress == Progress::Queued || row.status == ThreadStatus::Running);
        if (&self.title, self.parent, self.stoppable) != (&title, parent, stoppable) {
            self.title = title;
            self.parent = parent;
            self.stoppable = stoppable;
            cx.notify();
        }
    }

    /// Where the focus goes in the tab: the composer of the thread's view.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.read(cx).editor().focus_handle(cx)
    }

    /// "Open as Primary".
    pub fn open_as_primary(&mut self, cx: &mut Context<Self>) {
        cx.emit(SubthreadTabEvent::OpenAsPrimary(self.thread));
    }

    /// "Stop Subagent" in the tab's header, as in the header of the primary thread (L114).
    pub fn stop(&self, cx: &mut Context<Self>) {
        let key = SubagentKey::Thread(self.thread);
        self.view.update(cx, |view, cx| view.stop_subagent(key, cx));
    }

    fn render_parent_navigation(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let parent = self.parent?;
        Some(
            div()
                .debug_selector(|| "open-parent-thread".to_owned())
                .child(
                    IconButton::new("open-parent-thread", IconName::ArrowLeft)
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .tooltip(Tooltip::text(crate::window::BACK_TO_PARENT))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(SubthreadTabEvent::OpenParent(parent));
                        })),
                ),
        )
    }

    fn render_stop(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let thread = self.thread;
        self.stoppable.then(|| {
            div()
                .debug_selector(move || format!("stop-subagent-tab-{thread}"))
                .child(
                    Button::new("stop-subagent-tab", STOP_SUBAGENT)
                        .size(ButtonSize::Compact)
                        .start_icon(Icon::new(IconName::Stop).size(IconSize::XSmall))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
        })
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        h_flex()
            .debug_selector(|| "subthread-tab-header".to_owned())
            .h(px(30.))
            .flex_none()
            .px_2()
            .gap_1()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .children(self.render_parent_navigation(cx))
                    .child(
                        crate::thread_view::subagent_icon(false)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        Label::new(self.title.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    ),
            )
            .children(self.render_stop(cx))
            .child(
                div().debug_selector(|| "open-as-primary".to_owned()).child(
                    Button::new("open-as-primary", OPEN_AS_PRIMARY)
                        .size(ButtonSize::Compact)
                        .tooltip(move |_, cx| {
                            Tooltip::for_action_in(OPEN_AS_PRIMARY, &OpenAsPrimary, &focus, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.open_as_primary(cx))),
                ),
            )
    }
}

impl Render for SubthreadTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = if self
            .view
            .read(cx)
            .store()
            .read(cx)
            .subagent_parent()
            .is_some()
        {
            SUBAGENT_TAB_CONTEXT
        } else {
            SUBTHREAD_TAB_CONTEXT
        };
        v_flex()
            .key_context(context)
            .track_focus(&self.focus)
            .debug_selector(|| "subthread-tab".to_owned())
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .on_action(cx.listener(|this, _: &OpenAsPrimary, _, cx| this.open_as_primary(cx)))
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}
