//! The right-side drawer's state (L152), as the reference's `RightSideLayout`: whether it shows,
//! which of its three panels it shows, one at a time, and how wide it is.
//!
//! The state lives in the instance's settings file (`right_drawer.*`), so it comes back after a
//! restart and the agent can read and change it too.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use trama_runtime::{Settings, SettingsScope, edit_settings_file};

/// The width the drawer has by default, in pixels, as the reference's.
pub const DEFAULT_WIDTH: f32 = 260.0;
/// The narrowest the drawer can be, as the settings schema allows, and the widest the app lets it
/// be, as the reference's.
pub const MIN_WIDTH: f32 = 180.0;
pub const MAX_WIDTH: f32 = 600.0;
/// Dragging the drawer's edge so it would be narrower than this hides it, as the reference's
/// `resize_panel_from_right_edge`.
pub const HIDE_BELOW: f32 = 108.0;

const OPEN_KEY: &str = "right_drawer.open";
const PANEL_KEY: &str = "right_drawer.panel";
const WIDTH_KEY: &str = "right_drawer.width";

/// A panel of the drawer, as the reference's `StoredRightPanel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPanel {
    /// The file tree of the thread's checkout.
    Project,
    /// The files the thread changed.
    Changes,
    /// The thread's highlights.
    Highlights,
}

/// The drawer: whether it shows, the panel it shows and its width, with the settings file that
/// keeps them.
#[derive(Debug, Clone, PartialEq)]
pub struct RightDrawer {
    file: PathBuf,
    open: bool,
    panel: Option<RightPanel>,
    width: f32,
    /// The unclamped width while the person drags the edge.
    dragged_width: Option<f32>,
}

impl RightDrawer {
    /// Reads the drawer from the instance's settings file. A file that is missing or does not hold
    /// valid settings gives a closed drawer without a panel, with a warning in the log.
    pub fn load(file: PathBuf) -> Self {
        let mut drawer = Self {
            file,
            open: false,
            panel: None,
            width: DEFAULT_WIDTH,
            dragged_width: None,
        };
        match read(&drawer.file) {
            Ok((open, panel, width)) => {
                drawer.open = open.unwrap_or(false);
                drawer.panel = panel.or_else(|| drawer.open.then_some(RightPanel::Project));
                drawer.width = width.map_or(DEFAULT_WIDTH, clamp_width);
            }
            Err(error) => {
                tracing::warn!(%error, "the right drawer settings could not be read; using the defaults");
            }
        }
        drawer
    }

    /// Whether the drawer shows: open, and not dragged shut.
    pub const fn is_open(&self) -> bool {
        self.open && !matches!(self.dragged_width, Some(width) if width < HIDE_BELOW)
    }

    /// The panel the drawer shows, if it shows one.
    pub fn visible_panel(&self) -> Option<RightPanel> {
        self.panel.filter(|_| self.is_open())
    }

    /// The width of the drawer, in pixels.
    pub const fn width(&self) -> f32 {
        match self.dragged_width {
            Some(width) => clamp_width(width),
            None => self.width,
        }
    }

    /// "Toggle Right Sidebar": hides the drawer, or shows it with the panel last chosen. Without
    /// one, it shows the Changes panel when the thread has changes and the Project panel when it
    /// has none, as the reference's `handle_toggle_right_sidebar`.
    pub fn toggle(&mut self, has_changes: bool) {
        if self.open {
            self.open = false;
        } else {
            self.open = true;
            self.panel.get_or_insert(if has_changes {
                RightPanel::Changes
            } else {
                RightPanel::Project
            });
        }
        self.save();
    }

    /// Whether "Toggle Right Sidebar" will have to choose a panel, because it opens the drawer
    /// without a panel chosen.
    pub const fn needs_choice(&self) -> bool {
        !self.open && self.panel.is_none()
    }

    /// A panel's button: hides the drawer when it shows the panel, and forgets the choice, or
    /// shows the panel in the drawer, as the reference's `RightSideLayout::toggle_panel`.
    pub fn toggle_panel(&mut self, panel: RightPanel) {
        if self.visible_panel() == Some(panel) {
            self.open = false;
            self.panel = None;
        } else {
            self.open = true;
            self.panel = Some(panel);
        }
        self.save();
    }

    /// Drops a remembered Highlights panel when the current thread has no highlights.
    pub(crate) fn dismiss_highlights(&mut self) -> bool {
        if self.panel != Some(RightPanel::Highlights) {
            return false;
        }
        self.open = false;
        self.panel = None;
        self.save();
        true
    }

    /// Follows a drag of the edge to the width, within the limits, without saving it; below
    /// `HIDE_BELOW` the drawer hides.
    pub const fn resize(&mut self, width: f32) {
        self.dragged_width = Some(width);
    }

    /// The drop of the edge: saves the width, in whole pixels, and closes the drawer when it was
    /// dragged shut.
    pub fn finish_resize(&mut self) -> bool {
        let Some(width) = self.dragged_width.take() else {
            return false;
        };
        let closed = width < HIDE_BELOW;
        self.width = clamp_width(width);
        if closed {
            self.open = false;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the width is clamped to a few hundred pixels"
        )]
        let width = self.width.round() as i64;
        if let Err(error) = edit_settings_file(&self.file, |root| {
            let drawer = drawer_object(root);
            drawer.insert("width".to_owned(), Value::from(width));
            if closed {
                drawer.insert("open".to_owned(), Value::from(false));
            }
        }) {
            tracing::warn!(%error, "the right drawer could not be saved");
        }
        true
    }

    fn save(&self) {
        let panel = self
            .panel
            .and_then(|panel| serde_json::to_value(panel).ok())
            .unwrap_or(Value::Null);
        if let Err(error) = edit_settings_file(&self.file, |root| {
            let drawer = drawer_object(root);
            drawer.insert("open".to_owned(), Value::from(self.open));
            drawer.insert("panel".to_owned(), panel.clone());
        }) {
            tracing::warn!(%error, "the right drawer could not be saved");
        }
    }
}

/// The width within the limits.
pub const fn clamp_width(width: f32) -> f32 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

fn drawer_object(root: &mut serde_json::Map<String, Value>) -> &mut serde_json::Map<String, Value> {
    crate::sidebar_settings::object(root, "right_drawer")
}

type Read = (Option<bool>, Option<RightPanel>, Option<f32>);

fn read(file: &Path) -> Result<Read, trama_runtime::SettingsError> {
    let settings = Settings::load([(SettingsScope::Instance, file)])?;
    Ok((
        settings.get(OPEN_KEY)?,
        settings.get(PANEL_KEY)?,
        settings.get(WIDTH_KEY)?,
    ))
}
