//! How the sidebar organizes its threads (#144, L20), as the reference's `ThreadList`.
//!
//! The grouping (`thread_list.group_by`), the order (`thread_list.sort_by`), the limit of threads
//! per project and the owners shown are kept in the instance's settings, and give the sections.
//!
//! The "Pinned", "Unread" and "Bookmarks" sections come first, when they hold a thread. A pinned
//! or unread thread moves there with the threads below it; a bookmarked one is listed again.
//! "Unread" is experimental in the reference, and shows only with `unread_section` on.
//! Then the grouping: by project ("Projects", with each workspace, and "Threads" for the threads
//! without one), by time ("Today", "Yesterday", "This Week", the month, "Unknown date"), by state
//! ("Active" and "Archive"), by owner (only "You" until the server exists, L27) or by tag (#145):
//! a section for each tag with threads, in the order of the tags, and "Untagged" for the rest. A
//! tagged thread moves to the section of its first tag, with untagged children below it.
//!
//! The child threads follow their own choices (L53): which kinds show (`thread_list.subthreads`),
//! and how many direct children each parent shows before its own "Show more"
//! (`thread_list.subthreads_per_thread`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use trama_core::{TagColor, TagId, ThreadId, Timestamp, WorkspaceId};
use trama_runtime::{ChildKind, Settings};

use crate::sidebar_data::{SidebarData, ThreadRow};

fn choice<T: DeserializeOwned + Default>(settings: &Settings, key: &str) -> T {
    settings
        .get(&format!("thread_list.{key}"))
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(crate) const PINNED_GROUP: &str = "pinned";

/// A choice as the settings file holds it, written by serde as it is read.
pub fn setting_value<T: Serialize>(choice: T) -> Value {
    serde_json::to_value(choice).unwrap_or(Value::Null)
}

/// The text of a choice in the settings file, which also names its menu item.
pub fn setting_text<T: Serialize>(choice: T) -> String {
    match setting_value(choice) {
        Value::String(text) => text,
        _ => String::new(),
    }
}

/// How the sidebar groups its threads, as the reference's `SidebarGrouping`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    #[default]
    Project,
    Time,
    State,
    Owner,
    Tag,
}

impl GroupBy {
    pub const ALL: [Self; 5] = [
        Self::Project,
        Self::Time,
        Self::State,
        Self::Owner,
        Self::Tag,
    ];

    /// The text of the option, as the reference.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Time => "Time",
            Self::State => "State",
            Self::Owner => "Owner",
            Self::Tag => "Tag",
        }
    }
}

/// How the sidebar orders the threads and their child threads, as the reference's `SidebarSort`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    /// The newest first, the order the sidebar had before the setting.
    #[default]
    Creation,
    LastPrompted,
    LastResponse,
    /// The order the person dragged.
    Manual,
}

impl SortBy {
    pub const ALL: [Self; 4] = [
        Self::Creation,
        Self::LastPrompted,
        Self::LastResponse,
        Self::Manual,
    ];

    /// The text of the option, as the reference's sidebar.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Creation => "Creation Time",
            Self::LastPrompted => "Last Prompted",
            Self::LastResponse => "Last Response",
            Self::Manual => "Manual",
        }
    }

    /// The time the thread is ordered and grouped by. The manual order has none of its own, so
    /// the grouping by time uses the last prompt, as the reference ("Manual sorting rolls back to
    /// Last Prompted"). A thread not yet prompted or answered counts from its creation.
    fn time(self, node: &Node) -> Timestamp {
        match self {
            Self::Creation => node.row.times.created,
            Self::LastPrompted | Self::Manual => {
                node.last_prompted.unwrap_or(node.row.times.created)
            }
            Self::LastResponse => node.last_response.unwrap_or(node.row.times.created),
        }
    }
}

/// Whose threads the sidebar shows, as the reference's `SidebarOwners`. Every thread is the local
/// person's until the server exists (L27), so both show them all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Owners {
    #[default]
    Anyone,
    Me,
}

impl Owners {
    pub const ALL: [Self; 2] = [Self::Anyone, Self::Me];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Anyone => "Anyone",
            Self::Me => "Me",
        }
    }
}

/// The choices of "Threads Per Project", as the reference: a number, or `None` for "All".
pub const THREAD_LIMITS: [Option<usize>; 5] = [Some(5), Some(10), Some(25), Some(50), None];

/// The text of a limit.
pub fn limit_label(limit: Option<usize>) -> String {
    limit.map_or_else(|| "All".to_owned(), |limit| limit.to_string())
}

/// The value of a limit in the settings file.
pub fn limit_value(limit: Option<usize>) -> Value {
    limit.map_or_else(|| Value::from("all"), Value::from)
}

/// The sidebar's choices kept in `thread_list.*`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadListSettings {
    pub group_by: GroupBy,
    pub sort_by: SortBy,
    /// How many top-level threads each project shows before "Show more"; `None` shows all.
    pub threads_per_project: Option<usize>,
    pub owners: Owners,
    /// Whether the unread threads gather in "Unread" (`unread_section`), as the reference's
    /// experimental `native.unread_section`, off by default.
    pub unread_section: bool,
    /// How many direct children each parent shows before "Show more"; `None` shows all. 10 by
    /// default, as the reference's print 25 (#180).
    pub subthreads_per_thread: Option<usize>,
    /// Which kinds of child thread show.
    pub subthreads: SubthreadVisibility,
    /// Whether each row shows the names of its tags under the title (`show_tag_names`, #145), as
    /// the reference's "Show Tag Names"; off, the row shows their dots.
    pub show_tag_names: bool,
    /// The selected tag IDs. An empty selection shows all threads.
    pub tags: Vec<TagId>,
    /// The tags shown as dots in the thread's context menu, in this order (`favorite_tags`), as
    /// the reference's `portable.thread_list.favorite_tags`. `None` keeps the eight color
    /// shortcuts; an empty list shows no dot.
    pub favorite_tags: Option<Vec<TagId>>,
    /// The projects taken off the sidebar ("Remove from Sidebar", #160), as the reference's
    /// `portable.thread_list.hidden_projects`.
    pub hidden_projects: Vec<WorkspaceId>,
    /// The project the History lists, or all of them with `None` (`history_project`, #217), as
    /// the reference's `portable.thread_list.history_project`.
    pub history_project: Option<WorkspaceId>,
    /// Whether the History lists only the archived threads (`history_archived_only`, #217), as
    /// the reference's "Show Archived Threads".
    pub history_archived_only: bool,
}

/// The children each parent shows before "Show more" in a new instance (#180).
pub const DEFAULT_SUBTHREADS_PER_THREAD: Option<usize> = Some(10);

impl Default for ThreadListSettings {
    fn default() -> Self {
        Self {
            group_by: GroupBy::default(),
            sort_by: SortBy::default(),
            threads_per_project: None,
            owners: Owners::default(),
            unread_section: false,
            subthreads_per_thread: DEFAULT_SUBTHREADS_PER_THREAD,
            subthreads: SubthreadVisibility::default(),
            show_tag_names: false,
            tags: Vec::new(),
            favorite_tags: None,
            hidden_projects: Vec::new(),
            history_project: None,
            history_archived_only: false,
        }
    }
}

/// A kind of child thread the sidebar can hide, as a field of the reference's
/// `SubthreadVisibility`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubthreadFilter {
    Plain,
    Reviews,
    /// The threads of the Merge button (#153).
    Land,
    Subagents,
}

impl SubthreadFilter {
    pub const ALL: [Self; 4] = [Self::Plain, Self::Reviews, Self::Land, Self::Subagents];

    /// The text of the option, as the reference.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Plain => "Plain",
            Self::Reviews => "Reviews",
            Self::Land => "Merge",
            Self::Subagents => "Subagents",
        }
    }

    const fn index(self) -> usize {
        self as usize
    }

    const fn of(kind: ChildKind) -> Option<Self> {
        match kind {
            ChildKind::Plain => Some(Self::Plain),
            ChildKind::Review => Some(Self::Reviews),
            ChildKind::Land => Some(Self::Land),
            ChildKind::Subagent | ChildKind::NativeSubagent => Some(Self::Subagents),
            _ => None,
        }
    }
}

/// Which kinds of child thread the sidebar shows (`thread_list.subthreads`); all of them by
/// default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubthreadVisibility {
    shown: [bool; 4],
}

impl Default for SubthreadVisibility {
    fn default() -> Self {
        Self { shown: [true; 4] }
    }
}

impl SubthreadVisibility {
    /// Whether the kind is shown.
    pub const fn get(self, filter: SubthreadFilter) -> bool {
        self.shown[filter.index()]
    }

    /// The same choices, with the kind shown or hidden.
    #[must_use]
    pub const fn with(mut self, filter: SubthreadFilter, shown: bool) -> Self {
        self.shown[filter.index()] = shown;
        self
    }

    /// Whether a thread of the kind shows: a top-level thread always does.
    pub fn shows(self, kind: Option<ChildKind>) -> bool {
        kind.and_then(SubthreadFilter::of)
            .is_none_or(|filter| self.get(filter))
    }

    /// The choices of the settings object; a field that is missing or not a bool stays shown.
    fn read(value: Option<&Value>) -> Self {
        SubthreadFilter::ALL
            .into_iter()
            .fold(Self::default(), |visibility, filter| {
                let shown = value
                    .and_then(|value| value.get(setting_text(filter)))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                visibility.with(filter, shown)
            })
    }
}

/// The key of the "Unread" section, at the top of the settings file.
pub const UNREAD_SECTION_KEY: &str = "unread_section";

/// The keys of `thread_list`, as the settings file names them.
pub const GROUP_BY_KEY: &str = "group_by";
pub const SORT_BY_KEY: &str = "sort_by";
pub const THREADS_PER_PROJECT_KEY: &str = "threads_per_project";
pub const OWNERS_KEY: &str = "owners";
pub const SUBTHREADS_PER_THREAD_KEY: &str = "subthreads_per_thread";
pub const SUBTHREADS_KEY: &str = "subthreads";
pub const SHOW_TAG_NAMES_KEY: &str = "show_tag_names";
pub const TAGS_KEY: &str = "tags";
pub const FAVORITE_TAGS_KEY: &str = "favorite_tags";
pub const HIDDEN_PROJECTS_KEY: &str = "hidden_projects";
pub const HISTORY_PROJECT_KEY: &str = "history_project";
pub const HISTORY_ARCHIVED_ONLY_KEY: &str = "history_archived_only";

impl ThreadListSettings {
    /// The choices in the settings; a key that is missing or holds an unknown value gives its
    /// default.
    pub fn read(settings: &Settings) -> Self {
        let value = |key: &str| {
            settings
                .get::<Value>(&format!("thread_list.{key}"))
                .ok()
                .flatten()
        };
        Self {
            group_by: choice(settings, GROUP_BY_KEY),
            sort_by: choice(settings, SORT_BY_KEY),
            threads_per_project: read_limit(value(THREADS_PER_PROJECT_KEY).as_ref()),
            owners: choice(settings, OWNERS_KEY),
            unread_section: settings
                .get::<bool>(UNREAD_SECTION_KEY)
                .ok()
                .flatten()
                .unwrap_or_default(),
            subthreads_per_thread: read_limit_or(
                value(SUBTHREADS_PER_THREAD_KEY).as_ref(),
                DEFAULT_SUBTHREADS_PER_THREAD,
            ),
            subthreads: SubthreadVisibility::read(value(SUBTHREADS_KEY).as_ref()),
            show_tag_names: value(SHOW_TAG_NAMES_KEY)
                .as_ref()
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            tags: settings
                .get::<Vec<String>>("thread_list.tags")
                .ok()
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|id| id.parse().ok())
                .collect(),
            favorite_tags: read_favorite_tags(value(FAVORITE_TAGS_KEY).as_ref()),
            hidden_projects: read_ids(value(HIDDEN_PROJECTS_KEY).as_ref()),
            history_project: value(HISTORY_PROJECT_KEY)
                .as_ref()
                .and_then(Value::as_str)
                .and_then(|id| id.parse().ok()),
            history_archived_only: value(HISTORY_ARCHIVED_ONLY_KEY)
                .as_ref()
                .and_then(Value::as_bool)
                .unwrap_or_default(),
        }
    }

    pub(crate) fn active_tags(&self, data: &SidebarData) -> HashSet<TagId> {
        self.tags
            .iter()
            .copied()
            .filter(|id| data.tag(*id).is_some())
            .collect()
    }
}

/// The favorite tags of the settings file: a list keeps its IDs in order, without the entries that
/// are not IDs and with a repeated ID only at its first place; anything else, `null` included,
/// keeps the color shortcuts.
pub(crate) fn read_favorite_tags(value: Option<&Value>) -> Option<Vec<TagId>> {
    let items = value?.as_array()?;
    let mut seen = HashSet::new();
    Some(
        items
            .iter()
            .filter_map(Value::as_str)
            .filter_map(|id| id.parse().ok())
            .filter(|id| seen.insert(*id))
            .collect(),
    )
}

/// The ids of a list of the settings file, once each, without the entries that are not ids.
pub(crate) fn read_ids<T: std::str::FromStr + Eq + std::hash::Hash + Copy>(
    value: Option<&Value>,
) -> Vec<T> {
    let mut seen = HashSet::new();
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|id| id.parse().ok())
        .filter(|id| seen.insert(*id))
        .collect()
}

/// A limit of the settings file; "all", or anything else, shows all.
fn read_limit(value: Option<&Value>) -> Option<usize> {
    value
        .and_then(Value::as_u64)
        .and_then(|limit| usize::try_from(limit).ok())
        .filter(|limit| THREAD_LIMITS.contains(&Some(*limit)))
}

/// A limit of the settings file whose default is not "all": "all" shows all, and a missing key or
/// an unknown value gives the default.
fn read_limit_or(value: Option<&Value>, default: Option<usize>) -> Option<usize> {
    match value {
        Some(Value::String(all)) if all == "all" => None,
        Some(value) if value.as_u64().is_some() => read_limit(Some(value)).or(default),
        _ => default,
    }
}

/// Where the grouping by time puts a thread, as the reference's `TimeBucket`: the person's day,
/// the day before, the rest of the ISO week, the month, or "Unknown date" for a time out of range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TimeBucket {
    Today,
    Yesterday,
    ThisWeek,
    /// A month before this week, the latest first.
    Month {
        newer: std::cmp::Reverse<(i16, i8)>,
    },
    Unknown,
}

impl TimeBucket {
    /// The bucket of the time, in the zone of `now`.
    pub fn for_timestamp(at: Timestamp, now: &jiff::Zoned) -> Self {
        let Ok(at) = jiff::Timestamp::from_millisecond(at.as_millis()) else {
            return Self::Unknown;
        };
        let date = at.to_zoned(now.time_zone().clone()).date();
        let today = now.date();
        if date == today {
            return Self::Today;
        }
        if today.yesterday().is_ok_and(|yesterday| date == yesterday) {
            return Self::Yesterday;
        }
        let (week, this_week) = (date.iso_week_date(), today.iso_week_date());
        if (week.year(), week.week()) == (this_week.year(), this_week.week()) {
            return Self::ThisWeek;
        }
        Self::Month {
            newer: std::cmp::Reverse((date.year(), date.month())),
        }
    }

    /// The section's title, as the reference: the month alone in this year, with the year
    /// otherwise.
    pub fn label(self, now: &jiff::Zoned) -> String {
        match self {
            Self::Today => "Today".to_owned(),
            Self::Yesterday => "Yesterday".to_owned(),
            Self::ThisWeek => "This Week".to_owned(),
            Self::Month {
                newer: std::cmp::Reverse((year, month)),
            } => jiff::civil::Date::new(year, month, 1).map_or_else(
                |_| "Unknown date".to_owned(),
                |date| {
                    let format = if year == now.date().year() {
                        "%B"
                    } else {
                        "%B %Y"
                    };
                    date.strftime(format).to_string()
                },
            ),
            Self::Unknown => "Unknown date".to_owned(),
        }
    }

    /// The section's group, as kept in `sidebar.collapsed`.
    pub fn group(self) -> String {
        match self {
            Self::Today => "today".to_owned(),
            Self::Yesterday => "yesterday".to_owned(),
            Self::ThisWeek => "this_week".to_owned(),
            Self::Month {
                newer: std::cmp::Reverse((year, month)),
            } => format!("month-{year:04}-{month:02}"),
            Self::Unknown => "undated".to_owned(),
        }
    }
}

/// A thread and the threads below it, in sidebar order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub row: ThreadRow,
    pub children: Vec<Self>,
    last_prompted: Option<Timestamp>,
    last_response: Option<Timestamp>,
}

impl Node {
    fn new(row: &ThreadRow, children: Vec<Self>) -> Self {
        let times = row.times;
        // The reference uses activity in nested threads when ordering the top-level thread.
        let last_prompted = children
            .iter()
            .filter_map(|child| child.last_prompted)
            .chain(times.last_prompted)
            .max();
        let last_response = children
            .iter()
            .filter_map(|child| child.last_response)
            .chain(times.last_response)
            .max();
        Self {
            row: row.clone(),
            children,
            last_prompted,
            last_response,
        }
    }
}

/// What a section is, for its header and its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    Pinned,
    Unread,
    /// Lists bookmarked threads again, flat.
    Bookmarks,
    /// The projects, each with a list of its own.
    Projects,
    /// The threads without a project, in the grouping by project.
    Threads,
    /// A section of another grouping.
    Group,
}

/// A list of sibling threads with the same limit, the same fold and the same manual order: a
/// project, or a whole section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The workspace whose row heads the list, in "Projects".
    pub project: Option<(WorkspaceId, String)>,
    /// The group that folds the list and names its "Show more": the workspace id, or the
    /// section's group.
    pub group: String,
    pub threads: Vec<Node>,
}

/// A section of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The group, as kept in `sidebar.collapsed`.
    pub group: String,
    pub label: String,
    pub kind: SectionKind,
    /// The color of the tag the section lists, in the grouping by tag.
    pub color: Option<TagColor>,
    pub blocks: Vec<Block>,
    /// Whether every project was removed from the sidebar: "Projects" stays, and says "All
    /// projects removed" (#160).
    pub removed: bool,
}

impl Section {
    fn new(group: impl Into<String>, label: impl Into<String>, kind: SectionKind) -> Self {
        Self {
            group: group.into(),
            label: label.into(),
            kind,
            color: None,
            blocks: Vec::new(),
            removed: false,
        }
    }

    fn with_list(mut self, threads: Vec<Node>) -> Self {
        self.blocks.push(Block {
            project: None,
            group: self.group.clone(),
            threads,
        });
        self
    }

    /// Whether the section has nothing to show: "Projects" shows its workspaces even without
    /// threads.
    fn is_empty(&self) -> bool {
        match self.kind {
            SectionKind::Projects => self.blocks.is_empty() && !self.removed,
            _ => self.blocks.iter().all(|block| block.threads.is_empty()),
        }
    }
}

/// The sections of the sidebar, in order, for the threads and the choices.
///
/// `kept_unread` is the thread opened from "Unread": it stays there until the person opens
/// another one, as the reference ("A thread returns to its usual place once you have opened it
/// and moved on"). The open thread, `selected`, never moves into "Unread": the person is
/// reading it.
pub fn sections(
    data: &SidebarData,
    settings: &ThreadListSettings,
    kept_unread: Option<ThreadId>,
    selected: Option<ThreadId>,
    now: &jiff::Zoned,
) -> Vec<Section> {
    let sort = match (settings.group_by, settings.sort_by) {
        (GroupBy::Time, SortBy::Manual) => SortBy::LastPrompted,
        (_, sort) => sort,
    };
    let tags = settings.active_tags(data);
    let listed_forest = |rows: &[ThreadRow]| filtered_forest(rows, settings.subthreads, &tags);
    let (shown, all_removed) = shown_projects(data, settings);
    let mut projects: Vec<(WorkspaceId, String, Vec<Node>)> = shown
        .into_iter()
        .map(|project| {
            (
                project.id,
                project.name.clone(),
                listed_forest(&project.threads),
            )
        })
        .collect();
    projects.retain(|(_, _, threads)| tags.is_empty() || !threads.is_empty());
    let mut loose = listed_forest(&data.threads);
    let mut pinned = Vec::new();
    let mut unread = Vec::new();
    let mut bookmarked = Vec::new();
    for list in projects
        .iter_mut()
        .map(|(_, _, threads)| threads)
        .chain(std::iter::once(&mut loose))
    {
        collect_bookmarks(list, &mut bookmarked);
        pinned.extend(take(list, &|row| row.marks.pinned));
        if settings.unread_section {
            unread.extend(take(list, &|row| {
                (row.unread && Some(row.id) != selected) || Some(row.id) == kept_unread
            }));
        }
    }
    let mut sections = vec![
        Section::new(PINNED_GROUP, "Pinned", SectionKind::Pinned).with_list({
            sort_list(&mut pinned, sort, true, true);
            pinned
        }),
        Section::new("unread", "Unread", SectionKind::Unread).with_list(sorted(unread, sort)),
        Section::new("bookmarks", "Bookmarks", SectionKind::Bookmarks).with_list(bookmarked),
    ];
    let everything = || {
        projects
            .iter()
            .flat_map(|(_, _, threads)| threads.iter().cloned())
            .chain(loose.iter().cloned())
            .collect::<Vec<_>>()
    };
    match settings.group_by {
        GroupBy::Project => {
            let mut section = Section::new("projects", "Projects", SectionKind::Projects);
            section.removed = all_removed;
            for (id, name, threads) in &projects {
                section.blocks.push(Block {
                    project: Some((*id, name.clone())),
                    group: id.to_string(),
                    threads: sorted(threads.clone(), sort),
                });
            }
            sections.push(section);
            sections.push(
                Section::new("threads", "Threads", SectionKind::Threads)
                    .with_list(sorted(loose.clone(), sort)),
            );
        }
        GroupBy::Time => sections.extend(time_sections(everything(), sort, now)),
        GroupBy::State => {
            sections.push(
                Section::new("active", "Active", SectionKind::Group)
                    .with_list(sorted(everything(), sort)),
            );
            sections.push(
                Section::new("archive", "Archive", SectionKind::Group)
                    .with_list(sorted(listed_forest(&data.archived), sort)),
            );
        }
        GroupBy::Owner => sections.push(
            Section::new("you", "You", SectionKind::Group).with_list(sorted(everything(), sort)),
        ),
        GroupBy::Tag => sections.extend(tag_sections(data, everything(), sort)),
    }
    sections.retain(|section| !section.is_empty());
    sections
}

/// The sections of the grouping by time, the latest first: each thread goes where `sort` puts its
/// time, as the reference's `TimeBucket`.
fn time_sections(nodes: Vec<Node>, sort: SortBy, now: &jiff::Zoned) -> Vec<Section> {
    let mut buckets: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for node in sorted(nodes, sort) {
        let bucket = TimeBucket::for_timestamp(sort.time(&node), now);
        buckets.entry(bucket).or_default().push(node);
    }
    buckets
        .into_iter()
        .map(|(bucket, nodes)| {
            Section::new(bucket.group(), bucket.label(now), SectionKind::Group).with_list(nodes)
        })
        .collect()
}

/// The sections of the History view (#217), as the reference's: it always groups by time.
///
/// There is no Pinned, Unread or Bookmarks above it. It lists every thread, the archived ones
/// included, or only the archived ones with `history_archived_only`, and only the threads of
/// `history_project` when one is chosen. The tag filter and the kinds of child thread follow the
/// list's choices; the manual order, as in the grouping by time, rolls back to Last Prompted.
pub fn history_sections(
    data: &SidebarData,
    settings: &ThreadListSettings,
    now: &jiff::Zoned,
) -> Vec<Section> {
    let sort = match settings.sort_by {
        SortBy::Manual => SortBy::LastPrompted,
        sort => sort,
    };
    let tags = settings.active_tags(data);
    let listed = |rows: &[ThreadRow]| filtered_forest(rows, settings.subthreads, &tags);
    let project = settings.history_project;
    let mut nodes = Vec::new();
    if !settings.history_archived_only {
        for listed_project in &data.projects {
            if project.is_none_or(|chosen| chosen == listed_project.id) {
                nodes.extend(listed(&listed_project.threads));
            }
        }
        if project.is_none() {
            nodes.extend(listed(&data.threads));
        }
    }
    let archived: Vec<ThreadRow> = data
        .archived
        .iter()
        .filter(|row| {
            project.is_none_or(|chosen| data.archived_workspaces.get(&row.id) == Some(&chosen))
        })
        .cloned()
        .collect();
    nodes.extend(listed(&archived));
    let mut sections = time_sections(nodes, sort, now);
    sections.retain(|section| !section.is_empty());
    sections
}

/// The projects the sidebar shows, without the ones removed from it (#160), and whether every
/// project was removed.
fn shown_projects<'a>(
    data: &'a SidebarData,
    settings: &ThreadListSettings,
) -> (Vec<&'a crate::sidebar_data::Project>, bool) {
    let hidden: HashSet<WorkspaceId> = settings.hidden_projects.iter().copied().collect();
    let shown: Vec<_> = data
        .projects
        .iter()
        .filter(|project| !hidden.contains(&project.id))
        .collect();
    let all_removed = !data.projects.is_empty() && shown.is_empty();
    (shown, all_removed)
}

fn filtered_forest(
    rows: &[ThreadRow],
    subthreads: SubthreadVisibility,
    tags: &HashSet<TagId>,
) -> Vec<Node> {
    let mut nodes = forest(rows, subthreads);
    if !tags.is_empty() {
        nodes.retain_mut(|node| matches_tags(node, tags));
    }
    nodes
}

fn matches_tags(node: &mut Node, tags: &HashSet<TagId>) -> bool {
    node.children.retain_mut(|child| matches_tags(child, tags));
    !node.children.is_empty() || node.row.tags.iter().any(|tag| tags.contains(tag))
}

/// The sections of the grouping by tag, in catalog order, followed by "Untagged".
fn tag_sections(data: &SidebarData, everything: Vec<Node>, sort: SortBy) -> Vec<Section> {
    let mut tagged = HashMap::new();
    let untagged = partition_by_tag(everything, None, &mut tagged);
    let mut sections = Vec::with_capacity(tagged.len() + 1);
    for tag in &data.tags {
        if let Some(nodes) = tagged.remove(&tag.id) {
            let mut section = Section::new(tag_group(tag.id), tag.name.clone(), SectionKind::Group)
                .with_list(sorted(nodes, sort));
            section.color = Some(tag.color);
            sections.push(section);
        }
    }
    sections.push(
        Section::new("untagged", "Untagged", SectionKind::Group).with_list(sorted(untagged, sort)),
    );
    sections
}

fn partition_by_tag(
    nodes: Vec<Node>,
    parent_tag: Option<TagId>,
    tagged: &mut HashMap<TagId, Vec<Node>>,
) -> Vec<Node> {
    let mut kept = Vec::new();
    for mut node in nodes {
        let group = node.row.tags.first().copied().or(parent_tag);
        node.children = partition_by_tag(node.children, group, tagged);
        if let Some(tag) = group.filter(|_| group != parent_tag) {
            tagged.entry(tag).or_default().push(node);
        } else {
            kept.push(node);
        }
    }
    kept
}

/// The group of a tag's section, as kept in `sidebar.collapsed`.
pub fn tag_group(tag: trama_core::TagId) -> String {
    format!("tag-{tag}")
}

fn collect_bookmarks(nodes: &[Node], bookmarks: &mut Vec<Node>) {
    for node in nodes {
        if node.row.marks.bookmarked {
            bookmarks.push(Node::new(&node.row, Vec::new()));
        }
        collect_bookmarks(&node.children, bookmarks);
    }
}

/// The trees of a list where each child thread comes right below its parent, one level deeper,
/// without the child threads of a hidden kind and the threads below them.
fn forest(rows: &[ThreadRow], shown: SubthreadVisibility) -> Vec<Node> {
    let mut nodes = Vec::new();
    let mut next = 0;
    while next < rows.len() {
        let (node, after) = subtree(rows, next, shown);
        nodes.extend(node);
        next = after;
    }
    nodes
}

fn subtree(rows: &[ThreadRow], at: usize, shown: SubthreadVisibility) -> (Option<Node>, usize) {
    let depth = rows[at].depth;
    let mut children = Vec::new();
    let mut next = at + 1;
    while next < rows.len() && rows[next].depth > depth {
        let (child, after) = subtree(rows, next, shown);
        children.extend(child);
        next = after;
    }
    let node = shown
        .shows(rows[at].kind)
        .then(|| Node::new(&rows[at], children));
    (node, next)
}

/// Takes out of the trees the threads that match, each with the threads below it.
fn take(nodes: &mut Vec<Node>, matches: &dyn Fn(&ThreadRow) -> bool) -> Vec<Node> {
    let mut taken = Vec::new();
    let mut kept = Vec::with_capacity(nodes.len());
    for mut node in nodes.drain(..) {
        if matches(&node.row) {
            taken.push(node);
        } else {
            taken.extend(take(&mut node.children, matches));
            kept.push(node);
        }
    }
    *nodes = kept;
    taken
}

/// The trees in the order of `sort`.
///
/// Threads go newest first by activity. In Creation Time, child threads keep their creation
/// sequence (H11). In the manual order, the threads the person dragged follow their places, and
/// the others keep theirs: a new top-level thread on top, a new child below its siblings.
pub fn sorted(mut nodes: Vec<Node>, sort: SortBy) -> Vec<Node> {
    sort_list(&mut nodes, sort, true, false);
    nodes
}

fn sort_list(nodes: &mut [Node], sort: SortBy, top: bool, pinned: bool) {
    if matches!(sort, SortBy::LastPrompted | SortBy::LastResponse)
        || top && sort == SortBy::Creation
    {
        nodes.sort_by_key(|node| std::cmp::Reverse(sort.time(node)));
    }
    if pinned || sort == SortBy::Manual {
        nodes.sort_by_key(|node| {
            let marks = node.row.marks;
            let position = if pinned {
                marks.pinned_position
            } else {
                marks.manual_position
            };
            match position {
                Some(position) => (top, position),
                None => (!top, 0),
            }
        });
    }
    for node in nodes {
        sort_list(&mut node.children, sort, false, pinned);
    }
}

/// The rows of the trees, each child right below its parent and one level deeper.
pub fn flatten(nodes: &[Node], depth: usize, rows: &mut Vec<ThreadRow>) {
    for node in nodes {
        let mut row = node.row.clone();
        row.depth = depth;
        row.has_children = !node.children.is_empty();
        rows.push(row);
        flatten(&node.children, depth + 1, rows);
    }
}

/// A row of a flattened list: a thread, or the "Show more" below the children of a parent that
/// the limit of children cut, or its "Show less" once shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flat {
    Thread(ThreadRow),
    MoreChildren {
        parent: ThreadId,
        /// The depth of the children.
        depth: usize,
        hidden: usize,
        expanded: bool,
    },
}

/// The rows of the trees as [`flatten`] gives them, with at most `limit` direct children under
/// each parent, the first in the order, unless the person showed all of the parent's
/// (`shown_all`).
pub fn flatten_limited(
    nodes: &[Node],
    limit: Option<usize>,
    shown_all: &HashSet<ThreadId>,
    rows: &mut Vec<Flat>,
) {
    flatten_level(nodes, 0, limit, shown_all, rows);
}

fn flatten_level(
    nodes: &[Node],
    depth: usize,
    limit: Option<usize>,
    shown_all: &HashSet<ThreadId>,
    rows: &mut Vec<Flat>,
) {
    for node in nodes {
        let mut row = node.row.clone();
        row.depth = depth;
        row.has_children = !node.children.is_empty();
        let parent = row.id;
        rows.push(Flat::Thread(row));
        let cut = limit.filter(|limit| node.children.len() > *limit);
        let expanded = shown_all.contains(&parent);
        let children = match cut {
            Some(limit) if !expanded => &node.children[..limit],
            _ => &node.children[..],
        };
        flatten_level(children, depth + 1, limit, shown_all, rows);
        if let Some(limit) = cut {
            rows.push(Flat::MoreChildren {
                parent,
                depth: depth + 1,
                hidden: node.children.len() - limit,
                expanded,
            });
        }
    }
}

/// The ids of the trees, top-level threads only.
pub fn ids(nodes: &[Node]) -> Vec<ThreadId> {
    nodes.iter().map(|node| node.row.id).collect()
}

/// The two orders stored for the sidebar.
#[derive(Debug, Default)]
pub(crate) struct ManualOrder {
    pub ordinary: Vec<ThreadId>,
    pub pinned: Vec<ThreadId>,
}

/// Moves a thread within its siblings. The first ordinary move captures the displayed order of
/// each ordinary list, so those lists keep their order when switching to Manual.
pub(crate) fn move_thread(
    mut sections: Vec<Section>,
    group: &str,
    thread: ThreadId,
    target: ThreadId,
    sort: SortBy,
) -> Option<ManualOrder> {
    let (kind, block) = sections.iter_mut().find_map(|section| {
        let block = section
            .blocks
            .iter_mut()
            .find(|block| block.group == group)?;
        Some((section.kind, block))
    })?;
    let siblings = move_siblings(&mut block.threads, thread, target)?;
    if kind == SectionKind::Pinned {
        return Some(ManualOrder {
            pinned: ids(siblings),
            ..ManualOrder::default()
        });
    }
    if sort == SortBy::Manual {
        return Some(ManualOrder {
            ordinary: ids(siblings),
            ..ManualOrder::default()
        });
    }
    let mut order = ManualOrder::default();
    for section in sections {
        if matches!(section.kind, SectionKind::Pinned | SectionKind::Bookmarks) {
            continue;
        }
        for block in section.blocks {
            append_ids(block.threads, &mut order.ordinary);
        }
    }
    Some(order)
}

fn move_siblings(nodes: &mut [Node], thread: ThreadId, target: ThreadId) -> Option<&[Node]> {
    let from = nodes.iter().position(|node| node.row.id == thread);
    let to = nodes.iter().position(|node| node.row.id == target);
    if let (Some(from), Some(to)) = (from, to) {
        if from < to {
            nodes[from..=to].rotate_left(1);
        } else {
            nodes[to..=from].rotate_right(1);
        }
        return Some(nodes);
    }
    nodes
        .iter_mut()
        .find_map(|node| move_siblings(&mut node.children, thread, target))
}

fn append_ids(nodes: Vec<Node>, ids: &mut Vec<ThreadId>) {
    for node in nodes {
        ids.push(node.row.id);
        append_ids(node.children, ids);
    }
}
