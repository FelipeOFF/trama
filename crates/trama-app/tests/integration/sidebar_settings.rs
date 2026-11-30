//! The sidebar's settings in the instance's settings file: what a file the app cannot use gives,
//! and what the app keeps when it writes.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use trama_app::sidebar_settings::{
    DEFAULT_WIDTH, MAX_WIDTH, MIN_WIDTH, PROJECTS_GROUP, SidebarSettings,
};

#[test]
fn a_settings_file_that_breaks_the_schema_gives_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, r#"{ "sidebar": { "width": "wide" } }"#).unwrap();

    let settings = SidebarSettings::load(file);

    assert!((settings.width - DEFAULT_WIDTH).abs() < f32::EPSILON);
    assert!(settings.collapsed.is_empty());
}

#[test]
fn a_settings_file_that_is_not_an_object_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, "[1, 2]").unwrap();
    let mut settings = SidebarSettings::load(file.clone());

    settings.toggle(PROJECTS_GROUP);

    assert!(settings.is_collapsed(PROJECTS_GROUP));
    assert_eq!(fs::read_to_string(&file).unwrap(), "[1, 2]");
}

#[test]
fn the_width_stays_within_the_limits_and_is_saved_in_whole_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("instance").join("settings.json");
    let mut settings = SidebarSettings::load(file.clone());

    settings.resize(9_000.0);
    assert!((settings.width - MAX_WIDTH).abs() < f32::EPSILON);
    settings.resize(10.0);
    assert!((settings.width - MIN_WIDTH).abs() < f32::EPSILON);
    settings.resize(300.6);
    settings.save_width();

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["sidebar"]["width"], 301);
    assert_eq!(settings.file(), file);
    let again = SidebarSettings::load(file);
    assert!((again.width - 301.0).abs() < f32::EPSILON);
}

#[test]
fn a_sidebar_key_that_is_not_an_object_is_replaced_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, r#"{ "sidebar": 3, "auto_resume": true }"#).unwrap();
    let mut settings = SidebarSettings::load(file.clone());

    settings.toggle(PROJECTS_GROUP);
    settings.toggle(PROJECTS_GROUP);

    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved["sidebar"]["collapsed"], serde_json::json!([]));
    assert_eq!(saved["auto_resume"], true);
}

#[test]
fn collapsing_a_group_keeps_another_edit_made_since_opening_the_sidebar() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("shared.json");
    let link = dir.path().join("settings.json");
    fs::write(&target, "{}").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &link).unwrap();
    let mut sidebar = SidebarSettings::load(link.clone());

    fs::write(
        &target,
        r#"{"sidebar":{"collapsed":["threads"],"width":320}}"#,
    )
    .unwrap();
    sidebar.toggle(PROJECTS_GROUP);

    assert!(link.is_symlink());
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(sidebar.is_collapsed("threads"));
    let saved = SidebarSettings::load(link);
    assert!(saved.is_collapsed(PROJECTS_GROUP));
    assert!(saved.is_collapsed("threads"));
    assert!((saved.width - 320.0).abs() < f32::EPSILON);
}

#[test]
fn the_favorite_tags_come_again_from_the_file_and_a_broken_file_keeps_the_color_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let tag = trama_core::TagId::new();
    fs::write(
        &file,
        serde_json::json!({ "thread_list": { "favorite_tags": ["not an id", tag.to_string()] } })
            .to_string(),
    )
    .unwrap();
    let mut settings = SidebarSettings::load(file.clone());
    assert_eq!(settings.list.favorite_tags, Some(vec![tag]));

    let other = trama_core::TagId::new();
    fs::write(
        &file,
        serde_json::json!({ "thread_list": { "favorite_tags": [
            tag.to_string(), other.to_string(), tag.to_string()
        ] } })
        .to_string(),
    )
    .unwrap();
    settings.reload_favorite_tags();
    assert_eq!(
        settings.list.favorite_tags,
        Some(vec![tag, other]),
        "a repeated ID is one dot, at its first place"
    );

    fs::write(&file, r#"{ "thread_list": { "favorite_tags": "all" } }"#).unwrap();
    settings.reload_favorite_tags();
    assert_eq!(settings.list.favorite_tags, None);

    fs::write(&file, r#"{ "thread_list": { "favorite_tags": [] } }"#).unwrap();
    settings.reload_favorite_tags();
    assert_eq!(settings.list.favorite_tags, Some(Vec::new()));
}

#[test]
fn changing_a_tag_filter_keeps_other_changes_since_the_sidebar_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let first_tag = trama_core::TagId::new();
    let second_tag = trama_core::TagId::new();
    let mut first = SidebarSettings::load(file.clone());
    let mut second = SidebarSettings::load(file.clone());

    first.toggle_tag_filter(first_tag);
    second.toggle_tag_filter(second_tag);
    assert_eq!(second.list.tags, [first_tag, second_tag]);

    first.toggle_tag_filter(first_tag);
    assert_eq!(first.list.tags, [second_tag]);
    assert_eq!(SidebarSettings::load(file).list.tags, [second_tag]);
}

#[test]
fn each_choice_of_the_thread_list_is_saved_under_its_serde_name_and_read_back() {
    use trama_app::thread_list::{GroupBy, Owners, SortBy, SubthreadFilter, setting_text};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut settings = SidebarSettings::load(file.clone());
    let saved = || -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap()
    };

    for group_by in GroupBy::ALL {
        settings.set_group_by(group_by);
        assert_eq!(saved()["thread_list"]["group_by"], setting_text(group_by));
        assert_eq!(SidebarSettings::load(file.clone()).list.group_by, group_by);
    }
    for sort_by in SortBy::ALL {
        settings.set_sort_by(sort_by);
        assert_eq!(saved()["thread_list"]["sort_by"], setting_text(sort_by));
        assert_eq!(SidebarSettings::load(file.clone()).list.sort_by, sort_by);
    }
    for owners in Owners::ALL {
        settings.set_owners(owners);
        assert_eq!(saved()["thread_list"]["owners"], setting_text(owners));
        assert_eq!(SidebarSettings::load(file.clone()).list.owners, owners);
    }
    for filter in SubthreadFilter::ALL {
        settings.set_subthread_shown(filter, false);
        assert_eq!(
            saved()["thread_list"]["subthreads"][setting_text(filter)],
            false
        );
        assert!(
            !SidebarSettings::load(file.clone())
                .list
                .subthreads
                .get(filter)
        );
    }
    assert_eq!(setting_text(SortBy::LastResponse), "last_response");
    assert_eq!(setting_text(SubthreadFilter::Land), "land");
}
