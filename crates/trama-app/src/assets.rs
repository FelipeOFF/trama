//! The app's assets: Zed's, which the Zed crates look up by path, and the Trama's own icons, such
//! as the robot of the subagents (#169), drawn for the Trama.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// The robot of a subagent's row and card (#169), as the reference's `subagent.svg`.
pub const SUBAGENT_ICON: &str = "icons/trama/subagent.svg";
/// The robot of a subagent that waits to start (#169), as the reference's `subagent_queued.svg`.
pub const SUBAGENT_QUEUED_ICON: &str = "icons/trama/subagent_queued.svg";

/// The sliders of the agent's options in the composer's footer (#183), as print 39.
pub const SLIDERS_ICON: &str = "icons/trama/sliders.svg";

/// The comment button of a file tab (#208), in its three states, as the reference's
/// `comment_outlined`, `comment_filled` and `chat_invisible`, drawn for the Trama.
pub const COMMENT_OUTLINED_ICON: &str = "icons/trama/comment_outlined.svg";
pub const COMMENT_FILLED_ICON: &str = "icons/trama/comment_filled.svg";
pub const COMMENT_HIDDEN_ICON: &str = "icons/trama/comment_hidden.svg";

/// The Trama's own assets, by path.
const OWN: [(&str, &[u8]); 6] = [
    (
        SUBAGENT_ICON,
        include_bytes!("../assets/icons/subagent.svg"),
    ),
    (
        SUBAGENT_QUEUED_ICON,
        include_bytes!("../assets/icons/subagent_queued.svg"),
    ),
    (SLIDERS_ICON, include_bytes!("../assets/icons/sliders.svg")),
    (
        COMMENT_OUTLINED_ICON,
        include_bytes!("../assets/icons/comment_outlined.svg"),
    ),
    (
        COMMENT_FILLED_ICON,
        include_bytes!("../assets/icons/comment_filled.svg"),
    ),
    (
        COMMENT_HIDDEN_ICON,
        include_bytes!("../assets/icons/comment_hidden.svg"),
    ),
];

/// The app's asset source: the Trama's own assets, then Zed's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(own, _)| *own == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => ::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut listed = ::assets::Assets.list(path)?;
        listed.extend(
            OWN.iter()
                .filter(|(own, _)| own.starts_with(path))
                .map(|(own, _)| SharedString::from(*own)),
        );
        Ok(listed)
    }
}
