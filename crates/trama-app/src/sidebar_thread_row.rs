//! A thread's row in the sidebar: the chevron of its children, the title or its editor, and what
//! it says beside it.

use super::*;

impl Sidebar {
    pub(super) fn render_thread(
        &self,
        thread: ThreadRow,
        prefix: &str,
        block: Option<String>,
        activity: &ActiveDescendants,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = thread.id;
        let drag = block.filter(|block| self.can_reorder_in(block));
        let title = thread.title.clone();
        let listed = prefix == "thread";
        let selected = self.selected == Some(id) && listed;
        let expanded = self.expanded.contains(&id);
        #[expect(
            clippy::cast_precision_loss,
            reason = "the depth of a thread is a handful of levels"
        )]
        let indent = (thread.depth as f32).mul_add(CHILD_INDENT, THREAD_INDENT);
        let selector = format!("{prefix}-{id}");
        let subagent = listed && subagents::is_subagent(&thread);
        let indicator = subagents::indicator(&thread, subagent, attention_indicator(&thread));
        let marks = listed.then(|| marks(&thread));
        let tag_dots = self.render_row_tags(&thread);
        let tag_names = self.render_tag_names(&thread);
        let active = activity.folded_activity(&thread, listed && !expanded);
        let named = tag_names.is_some();
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .when(named, |this| this.min_h(px(ROW_HEIGHT)).py_0p5())
            .when(!named, |this| this.h(px(ROW_HEIGHT)))
            .w_full()
            .pl(px(indent))
            .pr_2()
            .gap_1()
            .cursor_pointer()
            .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
            .when(!selected, |this| {
                this.hover(|this| this.bg(color(style::ROW_HOVER)))
            })
            .when(thread.has_children, |this| {
                this.child(Self::render_children_toggle(id, indent, expanded, cx))
            })
            .children(
                subagent
                    .then(|| subagents::lead(&thread, indent))
                    .into_iter()
                    .flatten(),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_title(&thread, !listed))
                    .children(tag_names),
            )
            .children(self.render_diff_stats(&thread, listed))
            .children(tag_dots)
            .children(marks)
            .children(background_terminals(&thread))
            .children(indicator)
            .children(active)
            .when(thread.unread && !selected, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("thread-status-unread-{id}"))
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(color(style::ACCENT)),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.open_thread_menu(id, event.position, !listed, cx);
                }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select(id, cx);
            }))
            .when_some(drag, |this, block| {
                this.on_drag(DraggedThread { thread: id, title }, |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .drag_over::<DraggedThread>(|style, _, _, _| style.bg(color(style::ROW_HOVER)))
                .on_drop(cx.listener(
                    move |this, dragged: &DraggedThread, _, cx| {
                        this.move_thread(dragged.thread, id, &block, cx);
                    },
                ))
            })
            .into_any_element()
    }

    /// The chevron left of a parent's title, which shows or hides its children.
    fn render_children_toggle(
        id: ThreadId,
        indent: f32,
        expanded: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let chevron = format!("thread-children-{id}");
        div()
            .id(SharedString::from(chevron.clone()))
            .debug_selector(move || chevron)
            .absolute()
            .left(px(indent - 18.))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(IconSize::XSmall)
                .color(Color::Muted),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_children(id, cx);
            }))
    }

    /// The thread's title, the editor while the person renames it, or "Generating title…".
    fn render_title(&self, thread: &ThreadRow, bookmark: bool) -> AnyElement {
        let id = thread.id;
        if let Some(rename) = self.rename.as_ref().filter(|rename| {
            rename.location == (context_menu::RenameLocation::Row { bookmark })
                && rename.thread == id
        }) {
            return div()
                .debug_selector(move || format!("thread-rename-{id}"))
                .key_context("ThreadRename")
                .flex_1()
                .min_w_0()
                .child(rename.editor.clone())
                .into_any_element();
        }
        if self.regenerating.contains(&id) {
            return div()
                .debug_selector(move || format!("thread-generating-title-{id}"))
                .flex_1()
                .min_w_0()
                .child(Label::new(GENERATING_TITLE).color(Color::Muted).truncate())
                .into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .child(Label::new(thread.title.clone()).truncate())
            .into_any_element()
    }
}
