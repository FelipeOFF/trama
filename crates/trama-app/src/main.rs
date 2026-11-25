//! The `trama-app` binary: the desktop app's window.

fn main() {
    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(|cx| {
            if let Err(error) = trama_app::init(cx).and_then(|()| trama_app::open_window(cx)) {
                report(&error);
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}

#[expect(
    clippy::print_stderr,
    reason = "the binary reports a failed start on stderr"
)]
fn report(error: &trama_app::Error) {
    eprintln!("trama-app failed to start: {error}");
}
