//! The `trama-app` binary: the desktop app's window on the instance of `TRAMA_HOME` (or
//! `~/.trama`), with the runtime in the same process.

use std::sync::Arc;

use trama_app::{Host, LocalAccount};
use trama_runtime::{Instance, Options};

fn main() {
    // From the Dock or the Finder, the app starts again with the login shell's PATH (#157).
    #[cfg(unix)]
    trama_app::login_path::adopt();
    gpui_platform::application()
        .with_assets(trama_app::Assets)
        .run(|cx| {
            if let Err(error) = start(cx) {
                report(&error);
                cx.quit();
                return;
            }
            cx.activate(true);
        });
}

fn start(cx: &mut gpui::App) -> Result<(), trama_app::Error> {
    trama_app::init(cx)?;
    let host = Arc::new(Host::open(Instance::from_env()?, Options::default())?);
    let dir = std::env::current_dir()?;
    let account = Arc::new(LocalAccount::from_git_config(&dir));
    trama_app::open_window(Arc::clone(&host), account, cx)?;
    cx.on_app_quit(move |_| {
        // SessionEnd can take longer than GPUI's budget for async quit handlers.
        host.close();
        std::future::ready(())
    })
    .detach();
    Ok(())
}

#[expect(
    clippy::print_stderr,
    reason = "the binary reports a failed start on stderr"
)]
fn report(error: &trama_app::Error) {
    eprintln!("trama-app failed to start: {error}");
}
