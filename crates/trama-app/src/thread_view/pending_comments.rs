//! The stack of the comments not sent (#196), at the end of the thread above the composer, as the
//! reference's `build_comments_summaries` and `append_trailing_pending_members`: a heading with
//! the person's avatar, "1 comment" or "N comments" and the ⌄ that folds it, and an item per
//! comment, in the order of their excerpts, with the excerpt cut to a line on the accent's tint
//! and the comment. The stack is the view's only (L134): the message sent shows "N comments".
//!
//! An item takes the focus with ⌥↩ from the comment's card: there ⎋ takes the comment out, the
//! send keys send the turn and ⌥↩ goes on to the excerpt, where a click on the item also leads.

use editor::{Editor, display_map::BlockContext};
use gpui::{Entity, FocusHandle, KeyContext, WeakEntity};
use ui::prelude::*;

use super::ThreadView;
use super::comments::{
    COMMENT_SENDS_WITH_ENTER, COMMENT_SENDS_WITH_MODIFIER, card_avatar, comment_text_rows,
};
use crate::style::{self, color};
use crate::{CancelComment, SendComment, SendCommentToSubthread, ViewComment};

/// The key context of an item of the stack.
pub const PENDING_ITEM_CONTEXT: &str = "PendingCommentItem";

/// The stack as a block of the transcript draws it.
#[derive(Clone)]
pub(super) struct PendingStack {
    items: Vec<StackItem>,
    folded: bool,
    sends_with_modifier: bool,
    view: WeakEntity<ThreadView>,
}

#[derive(Clone)]
struct StackItem {
    key: String,
    quote: SharedString,
    editor: Entity<Editor>,
    focus: FocusHandle,
}

impl PendingStack {
    /// The rows the stack takes: its heading, each item's excerpt and text, and a blank row.
    pub(super) fn rows(&self, cx: &App) -> u32 {
        let items: usize = if self.folded {
            0
        } else {
            self.items
                .iter()
                .map(|item| 1 + comment_text_rows(&item.editor.read(cx).text(cx)))
                .sum()
        };
        u32::try_from(items + 2).unwrap_or(u32::MAX)
    }
}

impl ThreadView {
    /// The stack of the comments not sent, or none while there are none or the person edits an
    /// earlier prompt.
    pub(super) fn pending_stack(&self, cx: &Context<Self>) -> Option<PendingStack> {
        if self.pending.list.is_empty() || self.editing.is_some() {
            return None;
        }
        let items = self
            .ordered_pending()
            .into_iter()
            .map(|pending| StackItem {
                key: pending.key.clone(),
                quote: pending.group.quote.replace('\n', " ").into(),
                editor: pending.editor.clone(),
                focus: pending.item.clone(),
            })
            .collect();
        Some(PendingStack {
            items,
            folded: self.pending.folded,
            sends_with_modifier: self.sends_with_modifier(),
            view: cx.entity().downgrade(),
        })
    }

    /// The rows of the stack, to lay it out again when they change.
    pub(super) fn pending_stack_rows(&self, cx: &Context<Self>) -> u32 {
        self.pending_stack(cx).map_or(0, |stack| stack.rows(cx))
    }
}

/// "1 comment" or "N comments", as the reference's `comment_summary_heading` and the message's
/// own line of comments.
pub fn heading_label(count: usize) -> String {
    match count {
        1 => "1 comment".to_owned(),
        count => format!("{count} comments"),
    }
}

/// Draws the stack above the composer.
pub(super) fn render_pending_stack(stack: &PendingStack, cx: &mut BlockContext) -> AnyElement {
    let count = stack.items.len();
    let view = stack.view.clone();
    let heading = h_flex()
        .id("pending-comments-heading")
        .debug_selector(|| "pending-comments-heading".to_owned())
        .h(cx.line_height)
        .gap_2()
        .cursor_pointer()
        .child(card_avatar(false))
        .child(Label::new(heading_label(count)).color(Color::Muted))
        .child(
            div()
                .debug_selector(|| "pending-comments-fold".to_owned())
                .child(
                    Icon::new(if stack.folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                ),
        )
        .on_click(move |_, window, cx| {
            view.update(cx, |view, cx| view.toggle_pending_comments(window, cx))
                .ok();
        });
    let line_height = cx.line_height;
    let items: Vec<AnyElement> = if stack.folded {
        Vec::new()
    } else {
        stack
            .items
            .iter()
            .map(|item| render_item(stack, item, line_height, cx))
            .collect()
    };
    v_flex()
        .debug_selector(|| "pending-comments".to_owned())
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .w_full()
        .child(heading)
        .when(!items.is_empty(), |this| {
            this.child(
                v_flex()
                    // A width of its own: the block gives its children none.
                    .w(px(super::REQUEST_WIDTH))
                    .pl_2()
                    .gap_0p5()
                    .border_l_2()
                    .border_color(color(style::COMMENT_ACCENT))
                    .children(items),
            )
        })
        .into_any_element()
}

fn render_item(
    stack: &PendingStack,
    item: &StackItem,
    line_height: Pixels,
    cx: &mut BlockContext,
) -> AnyElement {
    let mut context = KeyContext::default();
    context.add(PENDING_ITEM_CONTEXT);
    context.add(if stack.sends_with_modifier {
        COMMENT_SENDS_WITH_MODIFIER
    } else {
        COMMENT_SENDS_WITH_ENTER
    });
    let key = item.key.clone();
    let focused = item.focus.is_focused(cx.window);
    let text = item.editor.read(cx.app).text(cx.app);
    let on = |action: fn(&mut ThreadView, &str, &mut Window, &mut Context<ThreadView>)| {
        let (view, key) = (stack.view.clone(), item.key.clone());
        move |window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| action(view, &key, window, cx))
                .ok();
        }
    };
    let send_view = stack.view.clone();
    let fork_view = stack.view.clone();
    let (cancel, view_next, reveal) = (
        on(ThreadView::cancel_pending),
        on(ThreadView::reveal_pending_excerpt),
        on(ThreadView::reveal_pending_excerpt),
    );
    h_flex()
        .id(SharedString::from(format!("pending-comment-item-{key}")))
        .debug_selector({
            let key = key.clone();
            move || format!("pending-comment-item-{key}")
        })
        .track_focus(&item.focus)
        .key_context(context)
        .items_start()
        .gap_2()
        .px_1()
        .py_0p5()
        .rounded_md()
        .cursor_pointer()
        .when(focused, |this| this.bg(color(style::ELEMENT_BACKGROUND)))
        .on_action(move |_: &SendComment, window, cx| {
            send_view
                .update(cx, |view, cx| view.send_comment(window, cx))
                .ok();
        })
        .on_action(move |_: &SendCommentToSubthread, window, cx| {
            fork_view
                .update(cx, |view, cx| view.send_comment_to_fork(window, cx))
                .ok();
        })
        .on_action(move |_: &CancelComment, window, cx| cancel(window, cx))
        .on_action(move |_: &ViewComment, window, cx| view_next(window, cx))
        .on_click(move |_, window, cx| reveal(window, cx))
        .child(card_avatar(false))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .debug_selector({
                            let key = key.clone();
                            move || format!("pending-comment-quote-{key}")
                        })
                        .px_1()
                        .h(line_height)
                        .flex()
                        .items_center()
                        .bg(color(style::COMMENT_BACKGROUND))
                        .child(
                            Label::new(item.quote.clone())
                                .size(LabelSize::Small)
                                .truncate(),
                        ),
                )
                .child(
                    div()
                        .debug_selector(move || format!("pending-comment-text-{key}"))
                        .text_size(px(14.))
                        .text_color(color(style::TEXT))
                        .child(text),
                ),
        )
        .into_any_element()
}
