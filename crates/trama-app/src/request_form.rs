use editor::Editor;
use gpui::{Entity, Focusable as _};
use serde_json::{Map, Value};
use trama_runtime::elicitation_form::Field;
use ui::prelude::*;

use crate::style::{self, color};
use crate::{FocusNextRequestField, FocusPreviousRequestField};

pub struct RequestForm {
    fields: Vec<(Field, Entity<Editor>)>,
    invalid: Option<usize>,
}

impl RequestForm {
    pub fn new(fields: &[Field], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = fields
            .iter()
            .map(|field| {
                let input = cx.new(|cx| {
                    let mut editor = Editor::single_line(window, cx);
                    editor.set_placeholder_text(field.input_hint(), window, cx);
                    editor
                });
                (field.clone(), input)
            })
            .collect();
        Self {
            fields,
            invalid: None,
        }
    }

    pub fn values(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Map<String, Value>> {
        let mut values = Map::new();
        for (index, (field, input)) in self.fields.iter().enumerate() {
            match field.parse(&input.read(cx).text(cx)) {
                Ok(Some(value)) => {
                    values.insert(field.name.clone(), value);
                }
                Ok(None) => {}
                Err(_) => {
                    self.invalid = Some(index);
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                    cx.notify();
                    return None;
                }
            }
        }
        Some(values)
    }

    fn focus_field(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = window.focused(cx) else {
            return;
        };
        let Some(index) = self
            .fields
            .iter()
            .position(|(_, input)| input.read(cx).focus_handle(cx) == focus)
        else {
            return;
        };
        let target = if forward {
            Some(index + 1)
        } else {
            index.checked_sub(1)
        };
        if let Some((_, input)) = target.and_then(|index| self.fields.get(index)) {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        } else {
            cx.propagate();
        }
    }
}

impl Render for RequestForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("RequestForm")
            .on_action(cx.listener(|this, _: &FocusNextRequestField, window, cx| {
                this.focus_field(true, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &FocusPreviousRequestField, window, cx| {
                    this.focus_field(false, window, cx);
                }),
            )
            .gap_1()
            .children(self.fields.iter().map(|(field, input)| {
                let name = field.name.clone();
                v_flex()
                    .min_w_0()
                    .child(
                        Label::new(field.caption())
                            .size(LabelSize::Small)
                            .truncate(),
                    )
                    .children(field.header().into_iter().map(|line| {
                        Label::new(line)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate()
                    }))
                    .child(
                        div()
                            .debug_selector(move || format!("request-field-{name}"))
                            .rounded_sm()
                            .border_1()
                            .border_color(color(style::BORDER_VARIANT))
                            .px_2()
                            .child(input.clone()),
                    )
            }))
            .when_some(self.invalid, |form, index| {
                form.child(
                    div()
                        .debug_selector(|| "request-form-error".to_owned())
                        .child(
                            Label::new(format!(
                                "Check the value for {}.",
                                self.fields[index].0.title()
                            ))
                            .size(LabelSize::Small)
                            .color(Color::Error),
                        ),
                )
            })
    }
}
