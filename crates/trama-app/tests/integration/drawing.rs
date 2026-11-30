//! The Mermaid diagrams and formulas of the transcript (#148, L36), in the GPUI test context with
//! the runtime inside the app over the fake provider: a diagram and a display formula show drawn,
//! a diagram switches between "Preview" and "Source", and a source that does not draw shows as
//! code while the thread goes on. A diagram sits in a frame with its tabs and controls, zooms,
//! pans and copies its source, and the keys move over its nodes (#176).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{
    Bounds, DevicePixels, Entity, Modifiers, MouseButton, Pixels, ScrollDelta, ScrollEvent,
    ScrollSource, TestAppContext, TouchPhase, VisualTestContext, point, px, size,
};
use trama_app::drawing::{DrawingKey, DrawingKind, MAX_ZOOM, MIN_ZOOM, PanZoom, ZOOM_IN, ZOOM_OUT};
use trama_app::{
    ExitMermaidDiagram, FocusMermaidDiagram, NextMermaidNode, ThreadView, TramaWindow, drawing,
};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, loaded, shows, until};

const DIAGRAM: &str = "```mermaid\nflowchart LR\n  Draft --> Review --> Merge\n```";
const FORMULA: &str = "$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$";

#[gpui::test]
fn a_large_svg_is_rasterized_at_its_display_size(cx: &TestAppContext) {
    cx.update(|cx| {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 5000 2500">
            <rect width="5000" height="2500" />
        </svg>"#;
        let image = drawing::rasterize(&cx.svg_renderer(), svg).unwrap();
        assert_eq!(image.size(0), size(DevicePixels(1280), DevicePixels(640)));
    });
}

#[gpui::test]
fn the_lines_and_arrows_of_a_diagram_stand_out_from_its_background(cx: &TestAppContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap();
        let theme = drawing::mermaid_theme(cx);
        let ratio = drawing::contrast_ratio(theme.line_color, theme.background);
        assert!(ratio >= drawing::LINE_CONTRAST, "{ratio}");
    });
    let black = gpui::hsla(0., 0., 0., 1.);
    let white = gpui::hsla(0., 0., 1., 1.);
    let ratio = drawing::contrast_ratio(black, white);
    assert!((ratio - 21.).abs() < 0.01, "{ratio}");
}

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
fn a_diagram_fits_the_transcript_after_the_window_narrows(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(DIAGRAM));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "mermaid-diagram".to_owned()));
    let original = bounds(cx, "mermaid-diagram".to_owned());

    let narrow = gpui::px(580.);
    cx.simulate_resize(size(narrow, gpui::px(780.)));

    until(cx, |cx| {
        shows(cx, "mermaid-diagram".to_owned())
            && bounds(cx, "mermaid-diagram".to_owned()).size.width < original.size.width
    });
    let diagram = bounds(cx, "mermaid-diagram".to_owned());
    assert!(diagram.right() <= narrow, "{diagram:?}");
    assert!(diagram.size.height < original.size.height, "{diagram:?}");
}

#[gpui::test]
fn identical_diagrams_switch_between_preview_and_source_independently(cx: &mut TestAppContext) {
    let env = Env::new();
    let diagram = "flowchart LR\n  Draft --> Review --> Merge";
    env.server.reply(answer(&format!(
        "  ~~~mermaid\n{diagram}\n  ~~~~\n\n````mermaid\n{diagram}\n````"
    )));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "mermaid-diagram".to_owned()) && shows(cx, "mermaid-diagram-2".to_owned())
    });

    let source = bounds(cx, "mermaid-source-tab".to_owned()).center();
    cx.simulate_click(source, Modifiers::none());
    until(cx, |cx| shows(cx, "mermaid-source".to_owned()));
    assert!(!shows(cx, "mermaid-diagram".to_owned()));
    assert!(shows(cx, "mermaid-diagram-2".to_owned()));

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
        let draft = format!("{FORMULA}\nso");
        view.set_draft(&draft, window, cx);
        assert_eq!(view.pending_drawings(), 1);
        view.set_draft("so", window, cx);
        assert_eq!(view.pending_drawings(), 0);
        view.set_draft(&draft, window, cx);
    });
    until(cx, |cx| shows(cx, "math-formula".to_owned()));

    view.update_in(cx, |view, window, cx| view.set_draft("so", window, cx));
    drawn(&view, cx);
    assert!(!shows(cx, "math-formula".to_owned()));
    assert!(!shows(cx, "code-block".to_owned()));
}

#[test]
fn the_zoom_steps_like_the_references_within_its_limits() {
    let mut view = PanZoom::default();
    assert!(view.is_default());
    let frame = size(400., 300.);
    let image = size(200., 100.);

    view.zoom_by(ZOOM_IN, point(0., 0.), frame, image);
    assert!((view.zoom - 1.25).abs() < 1e-6);
    assert!(!view.is_default());
    view.zoom_by(ZOOM_OUT, point(0., 0.), frame, image);
    assert!((view.zoom - 1.0).abs() < 1e-6);

    for _ in 0..20 {
        view.zoom_by(ZOOM_IN, point(0., 0.), frame, image);
    }
    assert!((view.zoom - 6.0).abs() < 1e-6 && (MAX_ZOOM - 6.0).abs() < 1e-6);
    for _ in 0..30 {
        view.zoom_by(ZOOM_OUT, point(0., 0.), frame, image);
    }
    assert!((view.zoom - 0.5).abs() < 1e-6 && (MIN_ZOOM - 0.5).abs() < 1e-6);
}

#[test]
fn zooming_at_a_point_keeps_it_still_and_a_pan_keeps_a_fifth_of_the_frame_covered() {
    let frame = size(400., 300.);
    let image = size(200., 100.);
    let mut view = PanZoom::default();

    // The point 100 px right of the center stays under the pointer at twice the size.
    view.zoom_by(2.0, point(100., 0.), frame, image);
    assert_eq!(view.offset, point(-100., 0.));

    let mut view = PanZoom::default();
    view.pan_by(point(1000., -1000.), frame, image);
    // (400 + 200) / 2 - 400 / 5 across, (300 + 100) / 2 - 300 / 5 down.
    assert_eq!(view.offset, point(220., -140.));

    let view = PanZoom::default();
    assert_eq!(
        view.image_bounds(frame, image),
        Bounds::new(point(100., 100.), size(200., 100.))
    );
}

#[test]
fn the_nodes_of_an_svg_are_its_node_groups_moved_by_their_groups_in_reading_order() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
        <g transform="translate(10, 20)">
          <g id="rect" class="node default" transform="translate(30, 40)">
            <rect x="-5" y="-5" width="10" height="10"/><text>Late</text>
          </g>
        </g>
        <g id="circle" class="node" transform="translate(50,10)"><circle r="5"/></g>
        <g id="polygon" class="node"><polygon points="70,60 80,70 70,80 60,70"/></g>
        <g id="path" class="node"><path d="M 0 0 h 10 a 5 5 0 0 1 0 10 h -10 Z" transform="translate(20 60)"/></g>
        <g id="ellipse" class="node"><ellipse cx="90" cy="90" rx="4" ry="2"/></g>
        <g id="fallback" class="node" data-merman-foreignobject="fallback"><rect width="5" height="5"/></g>
        <g id="label" class="label"><rect width="5" height="5"/></g>
        <g id="empty" class="node"><rect width="0" height="4"/></g>
    </svg>"#;

    let nodes = drawing::nodes(svg);

    let close = |a: Bounds<f32>, b: Bounds<f32>| {
        (a.origin.x - b.origin.x).abs() < 1e-4
            && (a.origin.y - b.origin.y).abs() < 1e-4
            && (a.size.width - b.size.width).abs() < 1e-4
            && (a.size.height - b.size.height).abs() < 1e-4
    };
    let expected = [
        Bounds::new(point(0.45, 0.05), size(0.1, 0.1)),
        Bounds::new(point(0.35, 0.55), size(0.1, 0.1)),
        Bounds::new(point(0.2, 0.6), size(0.15, 0.1)),
        Bounds::new(point(0.6, 0.6), size(0.2, 0.2)),
        Bounds::new(point(0.86, 0.88), size(0.08, 0.04)),
    ];
    assert_eq!(nodes.len(), expected.len(), "{nodes:?}");
    for (node, expected) in nodes.iter().zip(expected) {
        assert!(close(*node, expected), "{node:?} is not {expected:?}");
    }
    assert!(drawing::nodes("<svg/>").is_empty());
}

#[gpui::test]
fn a_flowchart_s_nodes_come_top_down_then_left_to_right(cx: &TestAppContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap();
        let theme = drawing::mermaid_theme(cx);
        let key = DrawingKey {
            kind: DrawingKind::Mermaid,
            source: "flowchart TD\n  A[One] --> B[Two]\n  A --> C[Three]".to_owned(),
        };
        let svg = drawing::svg(&key, &theme).unwrap();
        let nodes = drawing::nodes(&svg);
        assert_eq!(nodes.len(), 3, "{svg}");
        assert!(nodes[0].center().y < nodes[1].center().y);
        assert!((nodes[1].center().y - nodes[2].center().y).abs() < 0.01);
        assert!(nodes[1].center().x < nodes[2].center().x);
        for node in &nodes {
            assert!(node.origin.x >= 0. && node.origin.y >= 0., "{node:?}");
            assert!(node.right() <= 1. && node.bottom() <= 1., "{node:?}");
        }
    });
}

#[gpui::test]
fn a_right_to_left_flowchart_focuses_nodes_in_source_order(cx: &TestAppContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap();
        let key = DrawingKey {
            kind: DrawingKind::Mermaid,
            source: "flowchart RL\n  A[(Database)] --> B[Worker] --> C[Result]".to_owned(),
        };
        let svg = drawing::svg(&key, &drawing::mermaid_theme(cx)).unwrap();
        let nodes = drawing::nodes(&svg);
        assert_eq!(nodes.len(), 3, "{nodes:?}");
        assert!(nodes[0].left() >= nodes[1].right(), "{nodes:?}");
        assert!(nodes[1].left() >= nodes[2].right(), "{nodes:?}");
        assert!(nodes[0].right() <= 1., "{nodes:?}");
    });
}

#[gpui::test]
fn a_diagram_takes_the_references_node_colors_over_the_frames_background(cx: &TestAppContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap();
        let theme = drawing::mermaid_theme(cx);
        let hsla = |hex: u32| gpui::Hsla::from(gpui::rgb(hex));
        let accents: Vec<gpui::Hsla> = theme
            .accent_colors
            .iter()
            .map(|accent| accent.foreground)
            .collect();
        // Blue, indigo, amber, purple, teal, red, yellow and orange, as the print of 28/11.
        let expected = [
            0x0073_ade8,
            0x0052_54b9,
            0x00bf_956a,
            0x00b4_77cf,
            0x006e_b4bf,
            0x00d0_7277,
            0x00de_c184,
            0x00be_5046,
        ]
        .map(hsla);
        assert_eq!(accents, expected);
        assert_eq!(theme.background, hsla(0x000f_1112));
    });
}

#[test]
fn copy_source_gives_the_diagram_as_a_mermaid_block() {
    assert_eq!(
        drawing::fenced_source("flowchart LR\n  A --> B"),
        "```mermaid\nflowchart LR\n  A --> B\n```"
    );
    assert_eq!(
        drawing::fenced_source("graph TD\n"),
        "```mermaid\ngraph TD\n```"
    );
}

/// The flow of the frame's tests: three nodes, the first above the other two.
const FLOW: &str = "flowchart TD\n  Prompt[prompt] --> Queue[queue]\n  Prompt --> Owner[owner]";

/// The window, the thread and the view of an answer with [`FLOW`], drawn.
struct Flow<'a> {
    window: Entity<TramaWindow>,
    thread: ThreadId,
    view: Entity<ThreadView>,
    cx: &'a mut VisualTestContext,
}

fn open_flow<'a>(env: &Env, cx: &'a mut TestAppContext) -> Flow<'a> {
    env.server.reply(answer(&format!(
        "The flow:\n\n```mermaid\n{FLOW}\n```\n\nDone."
    )));
    let thread = env.answered("Draw the flow");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "mermaid-diagram".to_owned()));
    Flow {
        window,
        thread,
        view,
        cx,
    }
}

#[gpui::test]
fn a_diagram_sits_in_a_frame_with_its_tabs_and_controls(cx: &mut TestAppContext) {
    let env = Env::new();
    let cx = open_flow(&env, cx).cx;

    let frame = bounds(cx, "mermaid-frame".to_owned());
    let body = bounds(cx, "mermaid-body".to_owned());
    let diagram = bounds(cx, "mermaid-diagram".to_owned());
    for control in [
        "mermaid-preview-tab",
        "mermaid-source-tab",
        "mermaid-zoom-in",
        "mermaid-zoom-out",
        "mermaid-copy-source",
    ] {
        let at = bounds(cx, control.to_owned());
        assert!(frame.contains(&at.center()), "{control} {at:?} {frame:?}");
        assert!(
            at.bottom() <= body.top() + px(1.),
            "{control} {at:?} {body:?}"
        );
    }
    // The tabs on the left, the controls on the right.
    assert!(bounds(cx, "mermaid-source-tab".to_owned()).right() < diagram.left());
    let zoom_in = bounds(cx, "mermaid-zoom-in".to_owned());
    assert!(
        zoom_in.left() > diagram.right(),
        "{zoom_in:?} {diagram:?} {frame:?}"
    );
    assert!(!shows(cx, "mermaid-reset".to_owned()));
    // Centered in the frame, with room above and below.
    assert!(
        (diagram.center().x - body.center().x).abs() < px(1.),
        "{diagram:?} {body:?}"
    );
    assert!(
        (diagram.center().y - body.center().y).abs() < px(1.),
        "{diagram:?} {body:?}"
    );
    assert!(diagram.top() - body.top() > px(40.));
    // The frame takes 70% of the window's height, as the reference's.
    let height = cx.update(|window, _| window.viewport_size().height);
    assert!(
        (body.size.height - height * 0.7).abs() < px(1.),
        "{body:?} {height:?}"
    );

    let source = bounds(cx, "mermaid-source-tab".to_owned()).center();
    cx.simulate_click(source, Modifiers::none());
    until(cx, |cx| shows(cx, "mermaid-source".to_owned()));
    assert!(frame.contains(&bounds(cx, "mermaid-source".to_owned()).center()));
    assert!(!shows(cx, "mermaid-zoom-in".to_owned()));
    assert!(shows(cx, "mermaid-copy-source".to_owned()));
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn diagram(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(cx, "mermaid-diagram".to_owned())
}

#[gpui::test]
fn a_drag_started_outside_the_diagram_never_pans_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let cx = open_flow(&env, cx).cx;
    let body = bounds(cx, "mermaid-body".to_owned());
    let outside = point(body.center().x, body.top() - px(4.));
    let inside = point(body.center().x, body.top() + px(20.));
    let moved = inside + point(px(30.), px(10.));
    let original = diagram(cx);
    let down = |cx: &mut VisualTestContext, at| {
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    };
    let drag = |cx: &mut VisualTestContext, at| {
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    };
    let up = |cx: &mut VisualTestContext, at| {
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    };

    down(cx, outside);
    drag(cx, inside);
    drag(cx, moved);
    up(cx, moved);
    assert_eq!(diagram(cx), original);

    down(cx, inside);
    drag(cx, moved);
    up(cx, outside);
    let panned = diagram(cx);
    assert_ne!(panned, original);

    down(cx, outside);
    drag(cx, inside);
    drag(cx, moved);
    up(cx, moved);
    assert_eq!(diagram(cx), panned);
}

#[gpui::test]
fn the_buttons_zoom_a_drag_pans_and_the_scale_starts_over_when_the_thread_reopens(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Another."));
    let other = env.answered("Something else");
    let Flow {
        window, thread, cx, ..
    } = open_flow(&env, cx);
    let original = diagram(cx);

    click(cx, "mermaid-zoom-in");
    let zoomed = diagram(cx);
    assert!(
        (zoomed.size.width / original.size.width - 1.25).abs() < 0.01,
        "{zoomed:?}"
    );
    assert!((zoomed.center().x - original.center().x).abs() < px(1.));
    assert!(shows(cx, "mermaid-reset".to_owned()));
    click(cx, "mermaid-zoom-out");
    assert!((diagram(cx).size.width - original.size.width).abs() < px(0.5));

    let from = original.center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(40.), px(10.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        from + point(px(40.), px(10.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    let panned = diagram(cx);
    assert!(
        (panned.origin.x - original.origin.x - px(40.)).abs() < px(0.5),
        "{panned:?}"
    );
    assert!(
        (panned.origin.y - original.origin.y - px(10.)).abs() < px(0.5),
        "{panned:?}"
    );
    // A move with no button held does not pan.
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(diagram(cx), panned);

    click(cx, "mermaid-reset");
    assert_eq!(diagram(cx), original);
    assert!(!shows(cx, "mermaid-reset".to_owned()));

    // ⌘-scroll zooms at the pointer; a plain scroll leaves the diagram be.
    let scroll = |modifiers: Modifiers| ScrollEvent {
        position: original.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(20.))),
        modifiers,
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    };
    cx.simulate_event(scroll(Modifiers::none()));
    cx.run_until_parked();
    assert_eq!(diagram(cx).size, original.size);
    let secondary = cx.update(|_, cx| {
        if cx.platform_info().is_mac() {
            Modifiers::command()
        } else {
            Modifiers::control()
        }
    });
    cx.simulate_event(scroll(secondary));
    cx.run_until_parked();
    assert!(diagram(cx).size.width > original.size.width);

    open_thread(&window, other, cx);
    let view = open_thread(&window, thread, cx);
    drawn(&view, cx);
    until(cx, |cx| shows(cx, "mermaid-diagram".to_owned()));
    assert_eq!(diagram(cx).size, original.size);
    assert!(!shows(cx, "mermaid-reset".to_owned()));
}

#[gpui::test]
fn copy_source_puts_the_diagram_in_the_clipboard_as_a_mermaid_block(cx: &mut TestAppContext) {
    let env = Env::new();
    let cx = open_flow(&env, cx).cx;

    click(cx, "mermaid-copy-source");

    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some(format!("```mermaid\n{FLOW}\n```").as_str())
    );
}

#[gpui::test]
fn enter_tab_shift_tab_and_escape_move_over_the_nodes_of_the_diagram_at_the_caret(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let Flow { view, cx, .. } = open_flow(&env, cx);
    let fence = view.read_with(cx, |view, cx| {
        view.transcript_text(cx).find("```mermaid").unwrap()
    });
    let before = view.read_with(cx, ThreadView::transcript_text);

    // Off the diagram, its keys do nothing.
    cx.dispatch_action(FocusMermaidDiagram);
    cx.dispatch_action(NextMermaidNode);
    cx.dispatch_action(ExitMermaidDiagram);
    cx.run_until_parked();
    assert!(!shows(cx, "mermaid-node-focus".to_owned()));

    view.update_in(cx, |view, window, cx| view.move_caret_to(fence, window, cx));
    cx.run_until_parked();
    // The caret on the diagram keeps it drawn.
    assert!(shows(cx, "mermaid-diagram".to_owned()));
    assert!(!shows(cx, "code-block".to_owned()));

    let fitted_size = diagram(cx).size;
    click(cx, "mermaid-zoom-in");
    let zoomed_size = diagram(cx).size;
    assert!(zoomed_size.width > fitted_size.width);
    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, "mermaid-node-focus".to_owned()));
    assert_eq!(diagram(cx).size, fitted_size);
    let ring = |cx: &mut VisualTestContext| bounds(cx, "mermaid-node-focus".to_owned());
    let first = ring(cx);
    // The focused node sits in the middle of the frame.
    let body = bounds(cx, "mermaid-body".to_owned());
    assert!(
        (first.center().x - body.center().x).abs() < px(1.),
        "{first:?} {body:?}"
    );
    assert!(
        (first.center().y - body.center().y).abs() < px(1.),
        "{first:?} {body:?}"
    );

    // The diagram moves under the ring, so the nodes tell apart by the diagram's place.
    let place = |cx: &mut VisualTestContext| diagram(cx).origin;
    let on_first = place(cx);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let on_second = place(cx);
    assert!(on_second.y < on_first.y, "{on_first:?} {on_second:?}");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let on_third = place(cx);
    assert!(on_third.x < on_second.x, "{on_second:?} {on_third:?}");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(place(cx), on_first);
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(place(cx), on_third);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!shows(cx, "mermaid-node-focus".to_owned()));
    assert!(shows(cx, "mermaid-diagram".to_owned()));
    assert_eq!(diagram(cx).size, zoomed_size);

    // Leaving the diagram lets go of its node.
    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, "mermaid-node-focus".to_owned()));
    let end = before.len();
    view.update_in(cx, |view, window, cx| view.move_caret_to(end, window, cx));
    cx.run_until_parked();
    assert!(!shows(cx, "mermaid-node-focus".to_owned()));
    // ↩ on the diagram never sent anything.
    let after = view.read_with(cx, ThreadView::transcript_text);
    assert_eq!(after, before);

    // With text selected over the diagram, ↩ does not move to its nodes.
    view.update_in(cx, |view, window, cx| {
        view.select_transcript(fence..fence + 3, window, cx);
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!shows(cx, "mermaid-node-focus".to_owned()));
}

#[gpui::test]
fn mermaid_shortcuts_do_not_intercept_vim_search(cx: &mut TestAppContext) {
    let env = Env::new();
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(env.settings_file(), r#"{ "vim_mode": true }"#).unwrap();
    let Flow { view, cx, .. } = open_flow(&env, cx);
    let fence = view.read_with(cx, |view, cx| {
        view.transcript_text(cx).find("```mermaid").unwrap()
    });
    view.update_in(cx, |view, window, cx| view.move_caret_to(fence, window, cx));
    cx.simulate_keystrokes("/");
    assert!(shows(cx, "vim-search-forward".to_owned()));
    cx.simulate_input("missing query");
    cx.simulate_keystrokes("enter");
    assert!(shows(cx, "vim-search-not-found".to_owned()));
    assert!(!shows(cx, "mermaid-node-focus".to_owned()));
}
