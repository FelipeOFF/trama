use gpui::{Modifiers, TestAppContext, VisualTestContext};
use trama_app::ThreadView;

fn open(cx: &mut TestAppContext) -> (gpui::Entity<ThreadView>, &mut VisualTestContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap_or_else(|error| panic!("the app sets up: {error}"));
    });
    let (view, cx) = cx.add_window_view(ThreadView::new);
    cx.run_until_parked();
    (view, cx)
}

#[gpui::test]
fn typing_in_the_composer_appends_to_the_draft(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);

    cx.simulate_input(" as you type");

    let draft = view.read_with(cx, ThreadView::draft_text);
    assert!(
        draft.ends_with("It accepts markdown as you type"),
        "draft: {draft:?}"
    );
    assert!(view.read_with(cx, ThreadView::can_send));
}

#[gpui::test]
fn the_old_messages_stay_read_only(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);

    cx.simulate_keystrokes("cmd-a backspace");

    let draft = view.read_with(cx, ThreadView::draft_text);
    assert!(draft.is_empty(), "draft: {draft:?}");
    assert!(!view.read_with(cx, ThreadView::can_send));
    let transcript = view.read_with(cx, ThreadView::transcript_text);
    assert!(transcript.starts_with(trama_app::fixture::HISTORY));
    cx.simulate_input("new");
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "new");
}

#[gpui::test]
fn the_draft_shows_a_rendered_heading_and_a_foldable_image(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);

    assert!(cx.debug_bounds("heading").is_some());
    assert!(cx.debug_bounds("pasted-image").is_some());
    let toggle = cx
        .debug_bounds("image-toggle")
        .expect("the image label is shown");

    cx.simulate_click(toggle.center(), Modifiers::none());
    cx.run_until_parked();

    assert!(view.read_with(cx, |view, _| view.image_collapsed()));
    assert!(cx.debug_bounds("pasted-image").is_none());
}

#[gpui::test]
fn the_app_opens_its_main_window_on_the_thread(cx: &TestAppContext) {
    cx.update(|cx| {
        trama_app::init(cx).unwrap_or_else(|error| panic!("the app sets up: {error}"));
    });

    let window = cx
        .update(trama_app::open_window)
        .unwrap_or_else(|error| panic!("the window opens: {error}"));
    cx.run_until_parked();

    let draft = window
        .read_with(cx, ThreadView::draft_text)
        .unwrap_or_else(|error| panic!("the window is open: {error}"));
    assert_eq!(draft, trama_app::fixture::DRAFT);
}
