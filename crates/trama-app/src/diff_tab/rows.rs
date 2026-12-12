//! Rendering for the file headers, context gaps and lines of the review diff.

use std::ops::Range;

use ui::{Tooltip, prelude::*};

use crate::changes_panel::diff_stat;
use crate::diff_rows::LineKind;
use crate::style::{self, color};
use crate::{ExpandExcerpts, OpenDiffFile, ToggleDiffFileSeen};

use super::{
    BINARY, COLLAPSE_FILE, DiffRow, DiffTab, EXPAND_EXCERPT, EXPAND_FILE, GUTTER_WIDTH,
    MARK_FILE_AS_SEEN, MARK_FILE_AS_UNSEEN, OPEN_FILE, ROW_HEIGHT,
};

impl DiffTab {
    pub(super) fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.focus.contains_focused(window, cx);
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?;
                let cursor = focused && index == self.cursor;
                Some(self.render_row(row, index, cursor, cx))
            })
            .collect()
    }

    fn render_row(
        &self,
        row: &DiffRow,
        index: usize,
        cursor: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let element = match row {
            DiffRow::ProjectError { name, text } => h_flex()
                .px_2()
                .gap_2()
                .child(Label::new(name.clone()).size(LabelSize::Small))
                .child(
                    div()
                        .debug_selector(move || format!("diff-project-error-{text}"))
                        .child(Label::new(*text).size(LabelSize::Small).color(Color::Muted)),
                )
                .into_any_element(),
            DiffRow::Header(file) => self.render_header(*file, cx),
            DiffRow::Line { file, line } => self.render_line(*file, *line, cx),
            DiffRow::Gap {
                file,
                hidden,
                above,
                below,
            } => render_gap(index, *file, hidden.len(), *above, *below, cx),
            DiffRow::Comment { card, part } => {
                return self.render_comment_row(*card, *part, cx);
            }
            DiffRow::Binary(_) => div()
                .pl(px(GUTTER_WIDTH.mul_add(2., 8.)))
                .child(
                    Label::new(BINARY)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        };
        let width = if matches!(row, DiffRow::Line { .. }) {
            None
        } else {
            let scroll = &self.scroll.0.borrow().base_handle;
            let width = scroll.bounds().size.width;
            (width > px(0.)).then(|| (width, -scroll.offset().x))
        };
        div()
            .id(("diff-row", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .when_some(width, |this, (width, left)| this.w(width).ml(left))
                    .child(element),
            )
            .when(cursor, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("diff-cursor-{index}"))
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(px(2.))
                        .bg(color(style::ACCENT)),
                )
            })
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    // ⇧ and a click select the lines from the cursor (#208).
                    if event.modifiers().shift {
                        this.comments.anchor.get_or_insert(this.cursor);
                    } else {
                        this.comments.anchor = None;
                    }
                    this.cursor = index;
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_header(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let file = &self.files[index];
        let path = file.diff.path.display().to_string();
        let shown = file
            .diff
            .old_path
            .as_ref()
            .map_or_else(|| path.clone(), |old| format!("{} → {path}", old.display()));
        let shown = file
            .project
            .as_ref()
            .map_or_else(|| shown.clone(), |project| format!("{project}/{shown}"));
        let folded = self.folded.contains(&file.key());
        let (icon, tooltip) = if folded {
            (IconName::ChevronRight, EXPAND_FILE)
        } else {
            (IconName::ChevronDown, COLLAPSE_FILE)
        };
        let selector = format!("diff-file-{path}");
        h_flex()
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .size_full()
            .pr_2()
            .gap_1()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_t_1()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                div()
                    .debug_selector({
                        let selector = format!("{selector}-fold");
                        move || selector
                    })
                    .child(
                        IconButton::new(("diff-file-fold", index), icon)
                            .icon_size(IconSize::XSmall)
                            .icon_color(Color::Muted)
                            .tooltip(Tooltip::text(tooltip))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_fold(index, cx);
                            })),
                    ),
            )
            .child(self.render_seen_checkbox(index, &selector, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(".ZedMono")
                    .text_size(px(12.))
                    .text_color(color(style::TEXT))
                    .child(shown),
            )
            .child(diff_stat(file.diff.counts, format!("{selector}-stat")))
            .child(
                div()
                    .debug_selector({
                        let selector = format!("{selector}-open");
                        move || selector
                    })
                    .child(
                        IconButton::new(("open-file", index), IconName::FileCode)
                            .icon_size(IconSize::XSmall)
                            .icon_color(Color::Muted)
                            .tooltip(|_, cx| Tooltip::for_action(OPEN_FILE, &OpenDiffFile, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_file(index, None, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The reference's `seen-checkbox`: "Mark File as Seen" / "Mark File as Unseen".
    fn render_seen_checkbox(&self, index: usize, selector: &str, cx: &Context<Self>) -> AnyElement {
        let file = &self.files[index];
        let seen = self
            .changes
            .read(cx)
            .is_seen(file.checkout, &file.diff.path);
        let tooltip = if seen {
            MARK_FILE_AS_UNSEEN
        } else {
            MARK_FILE_AS_SEEN
        };
        div()
            .debug_selector({
                let selector = format!("{selector}-seen{}", if seen { "-on" } else { "" });
                move || selector
            })
            .child(
                ui::Checkbox::new(("seen-checkbox", index), seen.into())
                    .tooltip(move |_, cx| Tooltip::for_action(tooltip, &ToggleDiffFileSeen, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_seen(index, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_line(&self, file: usize, line: usize, cx: &Context<Self>) -> AnyElement {
        let diff_file = &self.files[file];
        let info = diff_file.lines[line];
        let text = diff_file
            .text(&info)
            .trim_end_matches(['\n', '\r'])
            .to_owned();
        let number = |at: Option<usize>| at.map(|at| (at + 1).to_string()).unwrap_or_default();
        // The theme's diff colors, as the reference's "Green/Red" default.
        let status = cx.theme().status();
        let (background, kind) = match info.kind {
            LineKind::Context => (None, "context"),
            LineKind::Added => (Some(status.created_background), "added"),
            LineKind::Deleted => (Some(status.deleted_background), "deleted"),
        };
        h_flex()
            .debug_selector(move || format!("diff-line-{file}-{line}-{kind}"))
            .size_full()
            .font_family(".ZedMono")
            .text_size(px(12.))
            .when_some(background, Styled::bg)
            .child(gutter(number(info.old)))
            .child(gutter(number(info.new)))
            .child(
                div()
                    .flex_none()
                    .pl_2()
                    .whitespace_nowrap()
                    .text_color(color(style::TEXT))
                    .child(text),
            )
            .into_any_element()
    }
}

fn gutter(number: String) -> impl IntoElement {
    div()
        .w(px(GUTTER_WIDTH))
        .flex_none()
        .pr_1()
        .text_right()
        .text_color(color(style::TEXT_TERTIARY))
        .child(number)
}

/// The hidden lines between excerpts, with "Expand Excerpt" up and down.
fn render_gap(
    row: usize,
    file: usize,
    hidden: usize,
    above: bool,
    below: bool,
    cx: &Context<DiffTab>,
) -> AnyElement {
    let button = |up: bool| {
        let (id, icon) = if up {
            ("expand-up", IconName::ArrowUp)
        } else {
            ("expand-down", IconName::ArrowDown)
        };
        div()
            .debug_selector(move || format!("{id}-{file}-{row}"))
            .child(
                IconButton::new((id, row), icon)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(|_, cx| Tooltip::for_action(EXPAND_EXCERPT, &ExpandExcerpts, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.expand(row, up, cx);
                    })),
            )
    };
    h_flex()
        .size_full()
        .gap_1()
        .bg(color(style::ELEMENT_BACKGROUND).opacity(0.4))
        .child(
            h_flex()
                .w(px(GUTTER_WIDTH * 2.))
                .justify_center()
                // Lines above the gap reveal downwards; lines below it, upwards.
                .when(below, |this| this.child(button(true)))
                .when(above, |this| this.child(button(false))),
        )
        .child(
            Label::new(format!("{hidden} hidden lines"))
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
}
