//! The sidebar's settings, in the instance's settings file (`sidebar.*`), so the agent can read
//! and change them too: the width and the folded groups come back as the person left them.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_runtime::{Settings, SettingsScope};

/// The width the sidebar has by default, in pixels, as measured on the reference.
pub const DEFAULT_WIDTH: f32 = 276.0;
/// The narrowest the sidebar can be, as the settings schema allows, and the widest the app lets it
/// be.
pub const MIN_WIDTH: f32 = 180.0;
pub const MAX_WIDTH: f32 = 480.0;

const WIDTH_KEY: &str = "sidebar.width";
const COLLAPSED_KEY: &str = "sidebar.collapsed";

/// The group of the "Projects" section, as kept in `sidebar.collapsed`.
pub const PROJECTS_GROUP: &str = "projects";
/// The group of the "Threads" section, as kept in `sidebar.collapsed`.
pub const THREADS_GROUP: &str = "threads";

/// The sidebar's settings and the file that keeps them.
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarSettings {
    file: PathBuf,
    pub width: f32,
    /// The folded groups: `projects`, `threads` or the id of a workspace.
    pub collapsed: BTreeSet<String>,
}

impl SidebarSettings {
    /// Reads the settings from the instance's settings file. A file that is missing or does not
    /// hold valid settings gives the defaults, with a warning in the log.
    pub fn load(file: PathBuf) -> Self {
        let mut settings = Self {
            file,
            width: DEFAULT_WIDTH,
            collapsed: BTreeSet::new(),
        };
        match read(&settings.file) {
            Ok((width, collapsed)) => {
                settings.width = width.map_or(DEFAULT_WIDTH, clamp_width);
                settings.collapsed = collapsed.unwrap_or_default().into_iter().collect();
            }
            Err(error) => {
                tracing::warn!(%error, "the sidebar settings could not be read; using the defaults");
            }
        }
        settings
    }

    /// The settings file.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Whether the group is folded.
    pub fn is_collapsed(&self, group: &str) -> bool {
        self.collapsed.contains(group)
    }

    /// Folds or unfolds the group and saves the folded groups.
    pub fn toggle(&mut self, group: &str) {
        if !self.collapsed.remove(group) {
            self.collapsed.insert(group.to_owned());
        }
        let groups = self.collapsed.iter().cloned().map(Value::String).collect();
        self.save(COLLAPSED_KEY, Value::Array(groups));
    }

    /// Sets the width, within the limits, without saving it.
    pub const fn resize(&mut self, width: f32) {
        self.width = clamp_width(width);
    }

    /// Saves the width, in whole pixels.
    pub fn save_width(&self) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the width is clamped to a few hundred pixels"
        )]
        let width = self.width.round() as i64;
        self.save(WIDTH_KEY, Value::from(width));
    }

    fn save(&self, key: &str, value: Value) {
        if let Err(error) = write(&self.file, key, value) {
            tracing::warn!(%error, key, "the sidebar setting could not be saved");
        }
    }
}

/// The width within the limits.
pub const fn clamp_width(width: f32) -> f32 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

type Read = (Option<f32>, Option<Vec<String>>);

fn read(file: &Path) -> Result<Read, trama_runtime::SettingsError> {
    let settings = Settings::load([(SettingsScope::Instance, file)])?;
    Ok((settings.get(WIDTH_KEY)?, settings.get(COLLAPSED_KEY)?))
}

/// Writes the key into the settings file, keeping every other key: through a temporary file and a
/// rename, so a reader never sees half a file. A file that is not a JSON object is left alone.
fn write(file: &Path, key: &str, value: Value) -> io::Result<()> {
    let mut root = match fs::read_to_string(file) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(io::Error::other)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(error),
    };
    let mut object = root
        .as_object_mut()
        .ok_or_else(|| io::Error::other("the settings file is not a JSON object"))?;
    let mut parts = key.split('.').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            object.insert(part.to_owned(), value);
            break;
        }
        let child = object
            .entry(part.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !child.is_object() {
            *child = Value::Object(Map::new());
        }
        object = child
            .as_object_mut()
            .ok_or_else(|| io::Error::other("the settings key is not an object"))?;
    }
    let mut text = serde_json::to_string_pretty(&root).map_err(io::Error::other)?;
    text.push('\n');
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension("json.sidebar");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, file)
}
