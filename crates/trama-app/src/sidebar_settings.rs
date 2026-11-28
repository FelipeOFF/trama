//! The sidebar's settings, in the instance's settings file.
//!
//! The agent can read and change them too: the width and the folded groups (`sidebar.*`) come
//! back as the person left them, and the grouping, the order, the limit per project, the owners
//! shown, the child threads shown (`thread_list.*`, #144), whether the rows show their tags'
//! names (#145) and the favorite tags of the thread's menu (#158) too.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_core::TagId;
use trama_runtime::{Settings, SettingsScope, edit_settings_file};

use crate::thread_list::{
    GROUP_BY_KEY, GroupBy, OWNERS_KEY, Owners, SHOW_TAG_NAMES_KEY, SORT_BY_KEY, SUBTHREADS_KEY,
    SUBTHREADS_PER_THREAD_KEY, SortBy, SubthreadFilter, TAGS_KEY, THREADS_PER_PROJECT_KEY,
    ThreadListSettings, limit_value,
};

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
    /// The folded groups: the group of a section, as `projects` or `today`, or the id of a
    /// workspace.
    pub collapsed: BTreeSet<String>,
    /// How the threads are grouped, ordered and limited (`thread_list.*`).
    pub list: ThreadListSettings,
}

impl SidebarSettings {
    /// Reads the settings from the instance's settings file. A file that is missing or does not
    /// hold valid settings gives the defaults, with a warning in the log.
    pub fn load(file: PathBuf) -> Self {
        let mut settings = Self {
            file,
            width: DEFAULT_WIDTH,
            collapsed: BTreeSet::new(),
            list: ThreadListSettings::default(),
        };
        match read(&settings.file) {
            Ok((width, collapsed, list)) => {
                settings.width = width.map_or(DEFAULT_WIDTH, clamp_width);
                settings.collapsed = collapsed.unwrap_or_default().into_iter().collect();
                settings.list = list;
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
        let collapsed = !self.is_collapsed(group);
        set_collapsed(&mut self.collapsed, group, collapsed);
        match edit_settings_file(&self.file, |root| {
            let sidebar = sidebar_object(root);
            let mut groups = collapsed_groups(sidebar);
            set_collapsed(&mut groups, group, collapsed);
            sidebar.insert(
                "collapsed".to_owned(),
                groups.into_iter().map(Value::String).collect(),
            );
        }) {
            Ok(root) => {
                if let Some(sidebar) = root.get("sidebar").and_then(Value::as_object) {
                    self.collapsed = collapsed_groups(sidebar);
                }
            }
            Err(error) => tracing::warn!(%error, "the collapsed sidebar groups could not be saved"),
        }
    }

    /// Groups the threads another way and keeps the choice.
    pub fn set_group_by(&mut self, group_by: GroupBy) {
        self.list.group_by = group_by;
        self.save_list(GROUP_BY_KEY, Value::from(group_by.as_str()));
    }

    /// Orders the threads another way and keeps the choice.
    pub fn set_sort_by(&mut self, sort_by: SortBy) {
        self.list.sort_by = sort_by;
        self.save_list(SORT_BY_KEY, Value::from(sort_by.as_str()));
    }

    /// A drag chooses Manual only if the sort preference is still the one the drag started with.
    pub fn select_manual_after_drag(&mut self, previous: SortBy) {
        if previous == SortBy::Manual {
            return;
        }
        match edit_settings_file(&self.file, |root| {
            if list_sort(root) == previous {
                object(root, "thread_list")
                    .insert(SORT_BY_KEY.to_owned(), Value::from(SortBy::Manual.as_str()));
            }
        }) {
            Ok(root) => self.list.sort_by = list_sort(&root),
            Err(error) => tracing::warn!(%error, "the manual sidebar sort could not be saved"),
        }
    }

    /// Limits the top-level threads of each project, or shows them all with `None`, and keeps the
    /// choice.
    pub fn set_threads_per_project(&mut self, limit: Option<usize>) {
        self.list.threads_per_project = limit;
        self.save_list(THREADS_PER_PROJECT_KEY, limit_value(limit));
    }

    /// Shows the threads of anyone or only the person's, and keeps the choice.
    pub fn set_owners(&mut self, owners: Owners) {
        self.list.owners = owners;
        self.save_list(OWNERS_KEY, Value::from(owners.as_str()));
    }

    /// Limits the direct children of each parent, or shows them all with `None`, and keeps the
    /// choice.
    pub fn set_subthreads_per_thread(&mut self, limit: Option<usize>) {
        self.list.subthreads_per_thread = limit;
        self.save_list(SUBTHREADS_PER_THREAD_KEY, limit_value(limit));
    }

    /// Shows or hides a kind of child thread, and keeps the choice beside the other kinds.
    pub fn set_subthread_shown(&mut self, filter: SubthreadFilter, shown: bool) {
        self.list.subthreads = self.list.subthreads.with(filter, shown);
        if let Err(error) = edit_settings_file(&self.file, |root| {
            object(object(root, "thread_list"), SUBTHREADS_KEY)
                .insert(filter.key().to_owned(), Value::from(shown));
        }) {
            tracing::warn!(%error, "the shown child threads could not be saved");
        }
    }

    /// Shows the names of each row's tags under its title, or their dots, and keeps the choice.
    pub fn set_show_tag_names(&mut self, shown: bool) {
        self.list.show_tag_names = shown;
        self.save_list(SHOW_TAG_NAMES_KEY, Value::from(shown));
    }

    /// Reads the favorite tags again from the file, so an edit by the agent shows in the next
    /// context menu; a file that cannot be read keeps the color shortcuts.
    pub fn reload_favorite_tags(&mut self) {
        self.list.favorite_tags = match read(&self.file) {
            Ok((_, _, list)) => list.favorite_tags,
            Err(error) => {
                tracing::warn!(%error, "the favorite tags could not be read; using the color shortcuts");
                None
            }
        };
    }

    /// Adds or removes a tag in the sidebar's filter.
    pub fn toggle_tag_filter(&mut self, tag: TagId) {
        if self.list.tags.contains(&tag) {
            self.list.tags.retain(|id| *id != tag);
        } else {
            self.list.tags.push(tag);
        }
        self.save_list(
            TAGS_KEY,
            Value::Array(
                self.list
                    .tags
                    .iter()
                    .map(|id| Value::from(id.to_string()))
                    .collect(),
            ),
        );
    }

    fn save_list(&self, key: &str, value: Value) {
        if let Err(error) = edit_settings_file(&self.file, |root| {
            object(root, "thread_list").insert(key.to_owned(), value.clone());
        }) {
            tracing::warn!(%error, key, "the thread list setting could not be saved");
        }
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
        if let Err(error) = edit_settings_file(&self.file, |root| {
            sidebar_object(root).insert("width".to_owned(), Value::from(width));
        }) {
            tracing::warn!(%error, "the sidebar width could not be saved");
        }
    }
}

/// The width within the limits.
pub const fn clamp_width(width: f32) -> f32 {
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

type Read = (Option<f32>, Option<Vec<String>>, ThreadListSettings);

fn list_sort(root: &Map<String, Value>) -> SortBy {
    root.get("thread_list")
        .and_then(|list| list.get(SORT_BY_KEY))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn read(file: &Path) -> Result<Read, trama_runtime::SettingsError> {
    let settings = Settings::load([(SettingsScope::Instance, file)])?;
    Ok((
        settings.get(WIDTH_KEY)?,
        settings.get(COLLAPSED_KEY)?,
        ThreadListSettings::read(&settings),
    ))
}

fn sidebar_object(root: &mut Map<String, Value>) -> &mut Map<String, Value> {
    object(root, "sidebar")
}

/// The object under the key, made anew if the key holds something else.
fn object<'a>(root: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = root.entry(key).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let Value::Object(entry) = entry else {
        unreachable!()
    };
    entry
}

fn collapsed_groups(sidebar: &Map<String, Value>) -> BTreeSet<String> {
    sidebar
        .get("collapsed")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn set_collapsed(groups: &mut BTreeSet<String>, group: &str, collapsed: bool) {
    if collapsed {
        groups.insert(group.to_owned());
    } else {
        groups.remove(group);
    }
}
