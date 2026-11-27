//! The Mermaid diagrams and formulas of the transcript (#148, L36), in the GPUI test context with
//! the runtime inside the app over the fake provider: a diagram and a display formula show drawn,
//! a diagram switches between "Preview" and "Source", and a source that does not draw shows as
//! code while the thread goes on.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, loaded, shows, until};

const DIAGRAM: &str = "```mermaid\nflowchart LR\n  Draft --> Review --> Merge\n```";
const FORMULA: &str = "$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$";

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    until(cx, |cx| {
        loaded(window, cx) && shows(cx, format!("thread-{thread}"))
    });
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// Waits until every diagram and formula of the view drew or failed.
fn drawn(view: &Entity<ThreadView>, cx: &mut VisualTestContext) {
    until(cx, |cx| {
        view.read_with(cx, |view, _| view.pending_drawings() == 0)
    });
}

#[gpui::test]
fn a_mermaid_diagram_and_a_display_formula_show_drawn(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(&format!(
        "The flow:\n\n{DIAGRAM}\n\nAnd the area:\n\n{FORMULA}\n\nDone."
    )));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        shows(cx, "mermaid-diagram".to_owned()) && shows(cx, "math-formula".to_owned())
    });
    assert!(!shows(cx, "code-block".to_owned()));
    let diagram = bounds(cx, "mermaid-diagram".to_owned());
    assert!(diagram.size.width > gpui::px(100.) && diagram.size.height > gpui::px(10.));
    let formula = bounds(cx, "math-formula".to_owned());
    assert!(formula.size.width > gpui::px(20.) && formula.size.height > gpui::px(10.));
    // The drawing replaces the source's lines; the document keeps the source.
    let text = view.read_with(cx, ThreadView::transcript_text);
    assert!(text.contains("Draft --> Review --> Merge"), "{text}");
}

#[gpui::test]
fn a_diagram_switches_between_its_preview_and_its_source(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(DIAGRAM));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "mermaid-diagram".to_owned()));

    let source = bounds(cx, "mermaid-source-tab".to_owned()).center();
    cx.simulate_click(source, Modifiers::none());
    until(cx, |cx| shows(cx, "mermaid-source".to_owned()));
    assert!(!shows(cx, "mermaid-diagram".to_owned()));

    let preview = bounds(cx, "mermaid-preview-tab".to_owned()).center();
    cx.simulate_click(preview, Modifiers::none());
    until(cx, |cx| shows(cx, "mermaid-diagram".to_owned()));
    assert!(!shows(cx, "mermaid-source".to_owned()));
}

#[gpui::test]
fn an_invalid_diagram_and_formula_show_as_code_and_the_thread_goes_on(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(
        "```mermaid\nthis is not a diagram -->\n```\n\n$$\n\\frac{1}{\n$$",
    ));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    drawn(&view, cx);

    assert!(shows(cx, "code-block".to_owned()));
    assert!(shows(cx, "code-block-2".to_owned()));
    assert!(!shows(cx, "mermaid-diagram".to_owned()));
    assert!(!shows(cx, "math-formula".to_owned()));

    env.server.reply(answer("Still here."));
    cx.simulate_input("Try again");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        view.read_with(cx, |view, _| view.document().text.contains("Still here."))
    });
}

#[gpui::test]
fn a_formula_typed_in_the_draft_is_drawn_and_goes_away_with_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    view.update_in(cx, |view, window, cx| {
        view.set_draft(&format!("{FORMULA}\nso"), window, cx);
    });
    until(cx, |cx| shows(cx, "math-formula".to_owned()));

    view.update_in(cx, |view, window, cx| view.set_draft("so", window, cx));
    drawn(&view, cx);
    assert!(!shows(cx, "math-formula".to_owned()));
    assert!(!shows(cx, "code-block".to_owned()));
}
