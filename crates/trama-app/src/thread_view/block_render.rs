//! How each block of the transcript draws, and the styles of the rendered markdown.

use std::{any::TypeId, ops::Range, sync::Arc};

use editor::{FoldPlaceholder, display_map::BlockContext};
use gpui::{Entity, FontStyle, FontWeight, HighlightStyle, StyledText, UnderlineStyle, WeakEntity};
use ui::prelude::*;

use crate::attention::{RequestCard, usage_limit_notice};
use crate::request_form::RequestForm;
use crate::style::{self, color};
use crate::transcript::{Action, ActionKind, Block, OUTPUT_LINES};

use super::{
    AVATAR_GAP, AVATAR_SIZE, CODE_FONT, CODE_FONT_SIZE, MarkdownFold, PROSE_FONT, REQUEST_WIDTH,
    ThreadView, render_comments,
};

/// The person's avatar, in the gutter left of the line below it and centered on that line.
pub(super) fn render_avatar(selector: &'static str, cx: &mut BlockContext) -> AnyElement {
    let left = (cx.margins.gutter.full_width() - AVATAR_SIZE - AVATAR_GAP).max(px(0.));
    div()
        .relative()
        .child(
            avatar_circle(selector)
                .left(left)
                .top((cx.line_height - AVATAR_SIZE) / 2.),
        )
        .into_any_element()
}

/// The person's avatar, placed absolutely by its caller.
pub(super) fn avatar_circle(selector: &'static str) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .absolute()
        .size(AVATAR_SIZE)
        .rounded_full()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .text_color(color(style::TEXT_MUTED))
        .child(
            Icon::new(IconName::Person)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
}

pub(super) fn render_heading(title: &SharedString, level: u8, cx: &mut BlockContext) -> AnyElement {
    let size = match level {
        1 => 24.0,
        2 => 20.0,
        _ => 17.0,
    };
    div()
        .debug_selector(|| "heading".into())
        .pl(cx.margins.gutter.full_width())
        .h_full()
        .flex()
        .items_center()
        .font_family(PROSE_FONT)
        .text_size(px(size))
        .font_weight(FontWeight::BOLD)
        .text_color(color(style::TEXT))
        .child(title.clone())
        .into_any_element()
}

/// A notice of the turn for the person, such as images its model did not read.
/// The notice of a turn that waits for the usage limit, with when it resumes.
pub(super) fn render_usage_limit(resume_at: trama_core::Timestamp) -> impl IntoElement {
    let at = crate::attention::time_of_day(resume_at);
    h_flex()
        .debug_selector(move || format!("thread-usage-limit-{at}"))
        .px_3()
        .py_1()
        .gap_1p5()
        .child(
            Icon::new(IconName::Clock)
                .size(IconSize::XSmall)
                .color(Color::Warning),
        )
        .child(
            Label::new(usage_limit_notice(resume_at))
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
}

pub(super) fn render_notice(notice: String) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "thread-notice".to_owned())
        .px_3()
        .py_1()
        .gap_1p5()
        .child(
            Icon::new(IconName::Warning)
                .size(IconSize::XSmall)
                .color(Color::Warning),
        )
        .child(
            Label::new(notice)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
}

/// A text the person attached: a chip with the file's icon, its name and its size.
pub(super) fn render_attachment(label: &SharedString, cx: &mut BlockContext) -> AnyElement {
    div()
        .pl(cx.margins.gutter.full_width())
        .h_full()
        .flex()
        .items_center()
        .child(
            h_flex()
                .debug_selector(|| "attachment".into())
                .gap_1p5()
                .px_2()
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER))
                .bg(color(style::ELEMENT_BACKGROUND))
                .child(
                    Icon::new(IconName::File)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(label.clone())
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
        )
        .into_any_element()
}

/// The result of a task on the runtime, with the failure of either as text.
pub(super) fn flatten<T>(
    result: Result<Result<T, trama_runtime::RuntimeError>, tokio::task::JoinError>,
) -> Result<T, String> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

pub(super) fn render_code(
    code: &str,
    highlights: &[(Range<usize>, HighlightStyle)],
    occurrence: usize,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 4.)
        .h_full()
        .child(
            div()
                .debug_selector(move || {
                    if occurrence == 0 {
                        "code-block".to_owned()
                    } else {
                        format!("code-block-{}", occurrence + 1)
                    }
                })
                .size_full()
                .px_3()
                .py(line_height / 4.)
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER))
                .bg(color(style::CODE_BACKGROUND))
                .font_family(CODE_FONT)
                .text_size(px(CODE_FONT_SIZE))
                .line_height(line_height)
                .text_color(color(style::TEXT))
                .child(StyledText::new(code.to_owned()).with_highlights(highlights.to_vec())),
        )
        .into_any_element()
}

pub(super) fn render_table(rows: &[Vec<String>], cx: &mut BlockContext) -> AnyElement {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let line_height = cx.line_height;
    let row = |cells: &Vec<String>, header: bool| {
        h_flex()
            .h(line_height)
            .border_b_1()
            .border_color(color(style::BORDER))
            .children((0..columns).map(|index| {
                div()
                    .flex_1()
                    .px_2()
                    .overflow_hidden()
                    .when(header, |this| this.font_weight(FontWeight::BOLD))
                    .child(cells.get(index).cloned().unwrap_or_default())
            }))
    };
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .child(
            v_flex()
                .debug_selector(|| "table".into())
                .mt(line_height / 2.)
                .border_1()
                .rounded_sm()
                .border_color(color(style::BORDER))
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(index, cells)| row(cells, index == 0)),
                ),
        )
        .into_any_element()
}

pub(super) fn render_transcript_block(
    block: &Block,
    view: &WeakEntity<ThreadView>,
    form: Option<&Entity<RequestForm>>,
    cx: &mut BlockContext,
) -> AnyElement {
    match block {
        Block::Avatar => render_avatar("user-avatar", cx),
        Block::Fold {
            key, label, open, ..
        } => render_fold(key, label, *open, view, cx),
        Block::Action(action) => {
            let highlighted = view.upgrade().is_some_and(|view| {
                view.read(cx.app).terminals.highlighted_call.as_deref() == Some(action.id.as_str())
            });
            render_action(action, highlighted, cx)
        }
        Block::Queue(messages) => render_queue(messages, cx),
        Block::Request(card) => render_request(card, view, form, cx),
        Block::Land(report) => render_land_result(report, cx),
        Block::AgentAvatar => {
            let provider = view.upgrade().and_then(|view| {
                let store = view.read(cx.app).store().read(cx.app);
                store.next_model().map(|model| model.provider.clone())
            });
            super::subagents::render_agent_avatar(
                super::composer_bar::provider_icon(provider.as_deref()),
                cx,
            )
        }
        Block::Subagent(card) => super::subagents::render_subagent_card(card, view, cx),
        Block::Comments {
            key,
            comments,
            open,
        } => render_comments(key, comments, *open, view, cx),
    }
}

/// The result a land thread sent back (#153), as the reference's "Merged changes into" or "Merge
/// Failed" event, with the commit and the state of CI.
pub(super) fn render_land_result(
    report: &trama_core::LandReport,
    cx: &mut BlockContext,
) -> AnyElement {
    let landed = report.outcome == trama_core::LandOutcome::Landed;
    let (name, icon, tint) = if landed {
        ("merged", IconName::Check, Color::Success)
    } else {
        ("failed", IconName::XCircle, Color::Error)
    };
    let details = crate::transcript::land_details(report).join(" · ");
    h_flex()
        .debug_selector(move || format!("land-result-{name}"))
        .pl(cx.margins.gutter.full_width())
        .h(cx.line_height)
        .gap_1p5()
        .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
        .child(Label::new(crate::transcript::land_title(report)))
        .when(!details.is_empty(), |this| {
            this.child(
                Label::new(details)
                    .color(Color::Muted)
                    .size(LabelSize::Small),
            )
        })
        .into_any_element()
}

/// The card of a request in the transcript (#138): what it asks and one button per answer, as the
/// reference's inline permission controls.
pub(super) fn render_request(
    card: &RequestCard,
    view: &WeakEntity<ThreadView>,
    form: Option<&Entity<RequestForm>>,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    let key = card.key;
    let buttons = card.choices.iter().map(|choice| {
        let view = view.clone();
        let id = choice.id.clone();
        let submit = form.is_some() && id == "submit";
        let selector = format!("request-choice-{}", choice.id);
        div().debug_selector(move || selector).child(
            Button::new(
                SharedString::from(format!("request-{key}-{}", choice.id)),
                choice.label.clone(),
            )
            .style(ButtonStyle::Outlined)
            .size(ButtonSize::Compact)
            .on_click(move |_, window, cx| {
                view.update(cx, |view, cx| {
                    if submit {
                        view.submit_request(key, window, cx);
                    } else {
                        view.answer(key, &id, cx);
                    }
                })
                .ok();
            }),
        )
    });
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 4.)
        .h_full()
        .child(
            v_flex()
                .debug_selector(|| "request-card".into())
                .h_full()
                .max_w(px(REQUEST_WIDTH))
                .overflow_hidden()
                .px_3()
                .py(line_height / 4.)
                .gap(line_height / 4.)
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER_VARIANT))
                .bg(color(style::ELEMENT_BACKGROUND))
                .child(
                    h_flex()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Warning)
                                .size(IconSize::XSmall)
                                .color(Color::Warning),
                        )
                        .child(
                            Label::new(card.kind)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            div()
                                .id(("request-title", key))
                                .flex_1()
                                .min_w_0()
                                .child(Label::new(card.text.clone()).truncate())
                                .tooltip(ui::Tooltip::text(card.text.clone())),
                        ),
                )
                .children(card.details.iter().enumerate().map(|(index, detail)| {
                    div()
                        .id(("request-detail", index))
                        .child(Label::new(detail.clone()).size(LabelSize::Small).truncate())
                        .tooltip(ui::Tooltip::text(detail.clone()))
                }))
                .when_some(form, |card, form| {
                    let view = view.clone();
                    card.child(
                        div()
                            .on_action(move |_: &crate::SubmitRequestForm, window, cx| {
                                view.update(cx, |view, cx| view.submit_request(key, window, cx))
                                    .ok();
                            })
                            .child(form.clone()),
                    )
                })
                .child(h_flex().gap_1().children(buttons)),
        )
        .into_any_element()
}

pub(super) fn render_fold(
    key: &str,
    label: &str,
    open: bool,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let view = view.clone();
    let key = key.to_owned();
    let selector = format!("fold-{key}");
    h_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .pl(cx.margins.gutter.full_width())
        .h(cx.line_height)
        .gap_1()
        .cursor_pointer()
        .child(Label::new(label.to_owned()).color(Color::Muted))
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(IconSize::XSmall)
            .color(Color::Muted),
        )
        .on_click(move |_, window, cx| {
            view.update(cx, |view, cx| view.toggle_fold(&key, window, cx))
                .ok();
        })
        .into_any_element()
}

pub(super) fn render_action(
    action: &Action,
    highlighted: bool,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    let selector = format!("action-{}", action.id);
    if matches!(
        action.kind,
        ActionKind::TerminalUpdate | ActionKind::SubagentReport
    ) {
        return h_flex()
            .debug_selector(move || selector)
            .pl(cx.margins.gutter.full_width())
            .h(line_height)
            .child(
                Label::new(action.title.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .into_any_element();
    }
    if action.kind != ActionKind::Command {
        let verb = match action.kind {
            ActionKind::Read => "Read",
            ActionKind::Edit => "Edited",
            ActionKind::Search => "Searched",
            ActionKind::List => "Listed",
            ActionKind::Other if action.tool == "read_tool_output" => "Read:",
            ActionKind::Command
            | ActionKind::TerminalUpdate
            | ActionKind::SubagentReport
            | ActionKind::Other => action.tool.as_str(),
        };
        return h_flex()
            .debug_selector(move || selector)
            .pl(cx.margins.gutter.full_width())
            .h(line_height)
            .gap_1p5()
            .child(
                Label::new(verb.to_owned())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .font_family(CODE_FONT)
                    .text_size(px(CODE_FONT_SIZE))
                    .text_color(color(style::TEXT_MUTED))
                    .child(action.title.clone()),
            )
            .into_any_element();
    }
    render_command_action(action, highlighted, selector, cx)
}

pub(super) fn render_command_action(
    action: &Action,
    highlighted: bool,
    selector: String,
    cx: &mut BlockContext,
) -> AnyElement {
    let line_height = cx.line_height;
    let output: String = action
        .output
        .as_deref()
        .unwrap_or_default()
        .lines()
        .take(OUTPUT_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .pl(cx.margins.gutter.full_width())
        .pr_4()
        .py(line_height / 8.)
        .h_full()
        .child(
            v_flex()
                .debug_selector(move || selector)
                .size_full()
                .px_3()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color(if highlighted {
                    style::ACCENT
                } else {
                    style::BORDER
                }))
                .bg(color(style::TERMINAL_BACKGROUND))
                .font_family(CODE_FONT)
                .text_size(px(CODE_FONT_SIZE))
                .child(
                    h_flex()
                        .h(line_height)
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .when(highlighted, |title| {
                                    let id = action.id.clone();
                                    title.debug_selector(move || {
                                        format!("highlighted-tool-call-{id}")
                                    })
                                })
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_color(color(style::TEXT_MUTED))
                                .whitespace_nowrap()
                                .child(action.title.clone()),
                        )
                        .child(render_card_controls(action)),
                )
                .child(
                    div()
                        .line_height(line_height)
                        .whitespace_nowrap()
                        .text_color(if action.failed {
                            color(style::TEXT_ERROR)
                        } else {
                            color(style::TEXT)
                        })
                        .child(output),
                ),
        )
        .into_any_element()
}

/// The top right of a command's card: the chevron and, once the command ended, how long it ran,
/// as the reference's `terminal-header-controls` and `terminal-execution-timing`.
pub(super) fn render_card_controls(action: &Action) -> impl IntoElement {
    h_flex()
        .flex_none()
        .gap_1()
        .child(
            Icon::new(IconName::ChevronDown)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .when_some(action.duration_ms, |this, duration| {
            let label = crate::transcript::duration_label(duration);
            let selector = format!("terminal-execution-timing-{label}");
            this.child(
                div()
                    .debug_selector(move || selector)
                    .font_family(PROSE_FONT)
                    .text_size(px(11.))
                    .text_color(color(style::TEXT_TERTIARY))
                    .child(label),
            )
        })
}

pub(super) fn render_queue(messages: &[String], cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    v_flex()
        .debug_selector(|| "queue".into())
        .pl(cx.margins.gutter.full_width())
        .child(
            h_flex()
                .h(line_height)
                .gap_1()
                .child(
                    Icon::new(IconName::ListTodo)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
                .child(Label::new(crate::transcript::QUEUED).color(Color::Muted)),
        )
        .children(messages.iter().enumerate().map(|(index, message)| {
            h_flex()
                .debug_selector(move || format!("queued-{index}"))
                .h(line_height)
                .pl_4()
                .child(Label::new(message.clone()).truncate())
        }))
        .into_any_element()
}

pub(super) fn hidden_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| gpui::Empty.into_any_element()),
        constrain_width: false,
        merge_adjacent: false,
        type_tag: Some(TypeId::of::<MarkdownFold>()),
        collapsed_text: None,
    }
}

pub(super) fn bullet_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| {
            div()
                .w(px(18.))
                .text_color(color(style::TEXT_MUTED))
                .child("•")
                .into_any_element()
        }),
        ..hidden_placeholder()
    }
}

pub(super) fn bold() -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    }
}

pub(super) fn italic() -> HighlightStyle {
    HighlightStyle {
        font_style: Some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}

pub(super) fn code() -> HighlightStyle {
    HighlightStyle {
        background_color: Some(color(style::CODE_BACKGROUND)),
        ..HighlightStyle::default()
    }
}

pub(super) fn link() -> HighlightStyle {
    HighlightStyle {
        color: Some(color(style::ACCENT)),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color(style::ACCENT)),
            wavy: false,
        }),
        ..HighlightStyle::default()
    }
}

pub(super) fn muted_style() -> HighlightStyle {
    HighlightStyle {
        color: Some(color(style::TEXT_MUTED)),
        font_style: Some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}
