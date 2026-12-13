//! Time-based sections of the sidebar and History.

use std::collections::BTreeMap;

use super::{
    Node, Section, SectionKind, SidebarData, SortBy, ThreadListSettings, ThreadRow, Timestamp,
    filtered_forest, sorted,
};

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

/// The sections of the grouping by time, the latest first: each thread goes where `sort` puts its
/// time, as the reference's `TimeBucket`.
pub(super) fn time_sections(nodes: Vec<Node>, sort: SortBy, now: &jiff::Zoned) -> Vec<Section> {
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
    if let Some(project) = project {
        let archived: Vec<_> = data
            .archived
            .iter()
            .filter(|row| data.archived_workspaces.get(&row.id) == Some(&project))
            .cloned()
            .collect();
        nodes.extend(listed(&archived));
    } else {
        nodes.extend(listed(&data.archived));
    }
    time_sections(nodes, sort, now)
}
