//! The sidebar's settings, in the instance's settings file.
//!
//! The agent can read and change them too: the width and the folded groups (`sidebar.*`) come
//! back as the person left them, and the grouping, the order, the limit per project, the owners
//! shown, the child threads shown (`thread_list.*`, #144), whether the rows show their tags'
//! names (#145) and the favorite tags of the thread's menu (#158) too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use trama_core::{TagId, WorkspaceId};
use trama_runtime::{Settings, SettingsScope, edit_settings_file};

use crate::thread_list::{
    FAVORITE_TAGS_KEY, GROUP_BY_KEY, GroupBy, HIDDEN_PROJECTS_KEY, HISTORY_ARCHIVED_ONLY_KEY,
    HISTORY_PROJECT_KEY, OWNERS_KEY, Owners, PROJECT_ORDER_KEY, SHOW_DIFF_STATS_KEY,
    SHOW_TAG_NAMES_KEY, SORT_BY_KEY, SUBTHREADS_KEY, SUBTHREADS_PER_THREAD_KEY, SortBy,
    SubthreadFilter, TAGS_KEY, THREADS_PER_PROJECT_KEY, ThreadListSettings, limit_value,
    move_project, read_favorite_tags, read_ids, setting_text, setting_value,
};

/// The width the sidebar has by default, in pixels, as measured on the reference.
pub const DEFAULT_WIDTH: f32 = 276.0;
/// The narrowest the sidebar can be, as the settings schema allows, and the widest the app lets it
/// be.
pub const MIN_WIDTH: f32 = 180.0;
pub const MAX_WIDTH: f32 = 480.0;

const WIDTH_KEY: &str = "sidebar.width";
const COLLAPSED_KEY: &str = "sidebar.collapsed";
const PROJECT_NAMES_KEY: &str = "sidebar.project_names";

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
    /// The names the person gave the projects in the sidebar ("Rename in Sidebar", #160), which
    /// change only what the sidebar shows.
    pub project_names: BTreeMap<WorkspaceId, String>,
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
            project_names: BTreeMap::new(),
        };
        match read(&settings.file) {
            Ok((width, collapsed, list, names)) => {
                settings.width = width.map_or(DEFAULT_WIDTH, clamp_width);
                settings.collapsed = collapsed.unwrap_or_default().into_iter().collect();
                settings.list = list;
                settings.project_names = names;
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

    /// Unfolds the group if it is folded.
    pub fn unfold(&mut self, group: &str) {
        if self.is_collapsed(group) {
            self.toggle(group);
        }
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
        self.save_list(GROUP_BY_KEY, setting_value(group_by));
    }

    /// Orders the threads another way and keeps the choice.
    pub fn set_sort_by(&mut self, sort_by: SortBy) {
        self.list.sort_by = sort_by;
        self.save_list(SORT_BY_KEY, setting_value(sort_by));
    }

    /// A drag chooses Manual only if the sort preference is still the one the drag started with.
    pub fn select_manual_after_drag(&mut self, previous: SortBy) {
        if previous == SortBy::Manual {
            return;
        }
        match edit_settings_file(&self.file, |root| {
            if list_sort(root) == previous {
                object(root, "thread_list")
                    .insert(SORT_BY_KEY.to_owned(), setting_value(SortBy::Manual));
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
        self.save_list(OWNERS_KEY, setting_value(owners));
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
                .insert(setting_text(filter), Value::from(shown));
        }) {
            tracing::warn!(%error, "the shown child threads could not be saved");
        }
    }

    /// Shows the names of each row's tags under its title, or their dots, and keeps the choice.
    pub fn set_show_tag_names(&mut self, shown: bool) {
        self.list.show_tag_names = shown;
        self.save_list(SHOW_TAG_NAMES_KEY, Value::from(shown));
    }

    /// Shows or hides the branch diff of the rows, and keeps the choice.
    pub fn set_show_diff_stats(&mut self, shown: bool) {
        self.list.show_diff_stats = shown;
        self.save_list(SHOW_DIFF_STATS_KEY, Value::from(shown));
    }

    /// Lists only the project's threads in the History, or all of them with `None`, and keeps the
    /// choice (#217).
    pub fn set_history_project(&mut self, project: Option<WorkspaceId>) {
        self.list.history_project = project;
        self.save_list(
            HISTORY_PROJECT_KEY,
            project.map_or(Value::Null, |project| Value::from(project.to_string())),
        );
    }

    /// Lists only the archived threads in the History, or all of them, and keeps the choice
    /// (#217).
    pub fn set_history_archived_only(&mut self, archived_only: bool) {
        self.list.history_archived_only = archived_only;
        self.save_list(HISTORY_ARCHIVED_ONLY_KEY, Value::from(archived_only));
    }

    /// Applies a drop relative to the projects shown, using the latest saved order.
    pub fn move_project(
        &mut self,
        all: &[WorkspaceId],
        shown: &[WorkspaceId],
        dragged: WorkspaceId,
        slot: usize,
    ) {
        let Some(from) = shown.iter().position(|id| *id == dragged) else {
            return;
        };
        if slot == from || slot == from + 1 {
            return;
        }
        let read_order = |root: &Map<String, Value>| {
            read_ids(
                root.get("thread_list")
                    .and_then(|list| list.get(PROJECT_ORDER_KEY)),
            )
        };
        match edit_settings_file(&self.file, |root| {
            let saved = read_order(root);
            let mut order: Vec<_> = all
                .iter()
                .copied()
                .filter(|id| !saved.contains(id))
                .collect();
            order.extend(saved);
            if let Some(order) = move_project(&order, shown, dragged, slot) {
                object(root, "thread_list").insert(
                    PROJECT_ORDER_KEY.to_owned(),
                    order.iter().map(|id| Value::from(id.to_string())).collect(),
                );
            }
        }) {
            Ok(root) => self.list.project_order = read_order(&root),
            Err(error) => tracing::warn!(%error, "the project order could not be saved"),
        }
    }

    /// Reads the favorite tags again from the file, so an edit by the agent shows in the next
    /// context menu; a file that cannot be read keeps the color shortcuts.
    pub fn reload_favorite_tags(&mut self) {
        self.list.favorite_tags = match read(&self.file) {
            Ok((_, _, list, _)) => list.favorite_tags,
            Err(error) => {
                tracing::warn!(%error, "the favorite tags could not be read; using the color shortcuts");
                None
            }
        };
    }

    /// Favorites the tag, or takes it back, from the tag manager (#160), as the reference's
    /// `render_managed_tag`: a tag in the list leaves it; another goes to its end, and the first
    /// one turns the unset list, the color shortcuts, into a list. The file's list is the one
    /// changed, so an edit by the agent is kept.
    pub fn toggle_favorite_tag(&mut self, tag: TagId) {
        self.edit_favorite_tags(|current| {
            let ids = current.get_or_insert_default();
            if ids.contains(&tag) {
                ids.retain(|id| *id != tag);
            } else {
                ids.push(tag);
            }
        });
    }

    /// Drops a deleted tag from the explicit favorites, preserving the color-shortcut default.
    pub fn remove_favorite_tag(&mut self, tag: TagId) {
        self.edit_favorite_tags(|ids| {
            if let Some(ids) = ids {
                ids.retain(|id| *id != tag);
            }
        });
    }

    fn edit_favorite_tags(&mut self, change: impl Fn(&mut Option<Vec<TagId>>)) {
        match edit_settings_file(&self.file, |root| {
            let current = read_favorite_tags(
                root.get("thread_list")
                    .and_then(|list| list.get(FAVORITE_TAGS_KEY)),
            );
            let mut updated = current.clone();
            change(&mut updated);
            if updated != current
                && let Some(ids) = updated
            {
                object(root, "thread_list").insert(
                    FAVORITE_TAGS_KEY.to_owned(),
                    ids.iter().map(|id| Value::from(id.to_string())).collect(),
                );
            }
        }) {
            Ok(root) => {
                self.list.favorite_tags = read_favorite_tags(
                    root.get("thread_list")
                        .and_then(|list| list.get(FAVORITE_TAGS_KEY)),
                );
            }
            Err(error) => tracing::warn!(%error, "the favorite tags could not be saved"),
        }
    }

    /// The name the sidebar shows for the project, when the person gave it one.
    pub fn project_name(&self, project: WorkspaceId) -> Option<&str> {
        self.project_names.get(&project).map(String::as_str)
    }

    /// Gives the project a name in the sidebar ("Rename in Sidebar"), or its own name back with a
    /// blank one, and keeps the choice in `sidebar.project_names`.
    pub fn set_project_name(&mut self, project: WorkspaceId, name: &str) {
        let name = name.trim().to_owned();
        match edit_settings_file(&self.file, |root| {
            let names = object(sidebar_object(root), "project_names");
            names.retain(|id, _| id.parse::<WorkspaceId>().ok() != Some(project));
            if !name.is_empty() {
                names.insert(project.to_string(), Value::from(name.clone()));
            }
        }) {
            Ok(root) => {
                self.project_names = read_project_names(
                    root.get("sidebar")
                        .and_then(|sidebar| sidebar.get("project_names")),
                );
            }
            Err(error) => tracing::warn!(%error, "the project name could not be saved"),
        }
    }

    /// Takes the project off the sidebar ("Remove from Sidebar"), or brings it back, and keeps the
    /// list in `thread_list.hidden_projects`.
    pub fn set_project_hidden(&mut self, project: WorkspaceId, hidden: bool) {
        self.edit_hidden_projects(move |ids| {
            ids.retain(|id| *id != project);
            if hidden {
                ids.push(project);
            }
        });
    }

    /// Brings every project back to the sidebar ("All Projects").
    pub fn show_all_projects(&mut self) {
        self.edit_hidden_projects(Vec::clear);
    }

    fn edit_hidden_projects(&mut self, change: impl Fn(&mut Vec<WorkspaceId>)) {
        match edit_settings_file(&self.file, |root| {
            let list = object(root, "thread_list");
            let mut ids = read_ids(list.get(HIDDEN_PROJECTS_KEY));
            change(&mut ids);
            list.insert(
                HIDDEN_PROJECTS_KEY.to_owned(),
                ids.iter().map(|id| Value::from(id.to_string())).collect(),
            );
        }) {
            Ok(root) => {
                self.list.hidden_projects = read_ids(
                    root.get("thread_list")
                        .and_then(|list| list.get(HIDDEN_PROJECTS_KEY)),
                );
            }
            Err(error) => tracing::warn!(%error, "the hidden projects could not be saved"),
        }
    }

    /// Adds or removes a tag in the sidebar's filter.
    pub fn toggle_tag_filter(&mut self, tag: TagId) {
        let selected = !self.list.tags.contains(&tag);
        match edit_settings_file(&self.file, |root| {
            let list = object(root, "thread_list");
            let mut tags = read_ids(list.get(TAGS_KEY));
            if selected {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            } else {
                tags.retain(|id| *id != tag);
            }
            list.insert(
                TAGS_KEY.to_owned(),
                tags.iter().map(|id| Value::from(id.to_string())).collect(),
            );
        }) {
            Ok(root) => {
                self.list.tags =
                    read_ids(root.get("thread_list").and_then(|list| list.get(TAGS_KEY)));
            }
            Err(error) => tracing::warn!(%error, "the thread list tags could not be saved"),
        }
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

type Read = (
    Option<f32>,
    Option<Vec<String>>,
    ThreadListSettings,
    BTreeMap<WorkspaceId, String>,
);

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
        read_project_names(settings.get::<Value>(PROJECT_NAMES_KEY)?.as_ref()),
    ))
}

/// The names of `sidebar.project_names`, without the keys that are not ids and the values that are
/// not text or are blank.
fn read_project_names(value: Option<&Value>) -> BTreeMap<WorkspaceId, String> {
    value
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, name)| {
            let name = name.as_str()?.trim();
            (!name.is_empty()).then(|| Some((id.parse().ok()?, name.to_owned())))?
        })
        .collect()
}

fn sidebar_object(root: &mut Map<String, Value>) -> &mut Map<String, Value> {
    object(root, "sidebar")
}

/// The object under the key, made anew if the key holds something else.
pub(crate) fn object<'a>(
    root: &'a mut Map<String, Value>,
    key: &str,
) -> &'a mut Map<String, Value> {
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
