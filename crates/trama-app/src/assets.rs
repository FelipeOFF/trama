//! The app's assets: Zed's, which the Zed crates look up by path, and the Trama's own icons, such
//! as the robot of the subagents (#169), drawn for the Trama.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// The robot of a subagent's row and card (#169), as the reference's `subagent.svg`.
pub const SUBAGENT_ICON: &str = "icons/trama/subagent.svg";
/// The robot of a subagent that waits to start (#169), as the reference's `subagent_queued.svg`.
pub const SUBAGENT_QUEUED_ICON: &str = "icons/trama/subagent_queued.svg";

/// The Trama's own assets, by path.
const OWN: [(&str, &[u8]); 2] = [
    (
        SUBAGENT_ICON,
        include_bytes!("../assets/icons/subagent.svg"),
    ),
    (
        SUBAGENT_QUEUED_ICON,
        include_bytes!("../assets/icons/subagent_queued.svg"),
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
