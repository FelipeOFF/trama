//! The tags in the sidebar (#145, L27) in the GPUI test context: "Manage Tags…" creates, renames,
//! recolors and deletes them, the thread's menu applies them ("More Tags…" and the color
//! shortcuts), asks the model for them ("Auto-tag Thread") and gives them to the threads below
//! ("Apply Tag to Subthreads"), the row shows them, and the grouping by tag lists a section for
//! each tag and "Untagged".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, MouseButton, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::sidebar::{CHOOSING_TAG, DELETE_TAG_MESSAGE, Dialog, MenuItem, Row};
use trama_app::sidebar_data::{Marks, SidebarData, ThreadRow, Times};
use trama_app::thread_list::{self, GroupBy, ThreadListSettings};
use trama_core::{Tag, TagColor, TagId, ThreadId, ThreadStatus, Timestamp};
use trama_runtime::{Runtime, ThreadTags};

use crate::common::{Env, Piece, Reply, answer, anthropic, bounds, shows, until};

/// Runs the work on the runtime's threads and waits for it.
fn on_runtime<T, F>(env: &Env, work: impl FnOnce(Runtime) -> F) -> T
where
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let future = work(env.runtime().clone());
    env.tokio.block_on(env.host.spawn(future)).unwrap()
}

fn tags(env: &Env) -> ThreadTags {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.thread_tags().await.unwrap() }),
        )
        .unwrap()
}

fn create(env: &Env, name: &str, color: TagColor) -> Tag {
    let (runtime, name) = (env.runtime().clone(), name.to_owned());
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.create_tag(name, color).await.unwrap() }),
        )
        .unwrap()
}

fn tag_thread(env: &Env, thread: ThreadId, tag: TagId) {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime.set_thread_tag(thread, tag, true).await.unwrap();
        }))
        .unwrap();
}

fn names_of(env: &Env, thread: ThreadId) -> Vec<String> {
    let tags = tags(env);
    tags.of(thread)
        .iter()
        .map(|id| tags.tag(*id).unwrap().name.clone())
        .collect()
}

fn wait_titles(env: &Env) {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move { runtime.wait_titles().await }))
        .unwrap();
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    until(cx, |cx| shows(cx, selector.to_owned()));
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn open_menu(cx: &mut VisualTestContext, thread: ThreadId) {
    let selector = format!("thread-{thread}");
    until(cx, |cx| shows(cx, selector.clone()));
    let at = bounds(cx, selector).center();
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "sidebar-thread-menu".to_owned()));
}

fn labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<&'static str> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .thread_menu_items()
            .into_iter()
            .map(|(_, label)| label)
            .collect()
    })
}

fn manager_error(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<String> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .tag_manager_error()
            .map(str::to_owned)
    })
}

fn section_labels(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Vec<String> {
    window.read_with(cx, |window, cx| {
        window
            .sidebar()
            .read(cx)
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Section { label, .. } => Some(label),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn manage_tags_creates_renames_recolors_and_deletes_a_tag(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);

    open_menu(cx, thread);
    // As the reference's tag picker, "Manage Tags…" is in "More Tags…" (#215).
    click(cx, MenuItem::MoreTags.selector());
    click(cx, MenuItem::ManageTags.selector());
    until(cx, |cx| shows(cx, "tag-manager-empty".to_owned()));
    click(cx, "create-tag");
    until(cx, |cx| shows(cx, "tag-settings-name".to_owned()));
    cx.simulate_input("Parser");
    click(cx, "tag-editor-color-blue");
    until(cx, |cx| {
        shows(cx, "tag-editor-color-blue-checked".to_owned())
    });
    click(cx, "save-tag-settings");
    until(cx, |cx| shows(cx, "tag-manager".to_owned()));
    let created = tags(&env).tags;
    assert_eq!(created.len(), 1);
    assert_eq!(
        (created[0].name.as_str(), created[0].color),
        ("Parser", TagColor::Blue)
    );
    let id = created[0].id;
    until(cx, |cx| shows(cx, format!("tag-row-{id}")));

    click(cx, "create-tag");
    until(cx, |cx| shows(cx, "tag-settings-name".to_owned()));
    cx.simulate_input("parser");
    click(cx, "save-tag-settings");
    until(cx, |cx| shows(cx, "tag-settings-error".to_owned()));
    assert_eq!(
        manager_error(&window, cx).as_deref(),
        Some("Another tag already has this name.")
    );
    click(cx, "cancel-tag-settings");

    click(cx, &format!("edit-tag-{id}"));
    until(cx, |cx| {
        shows(cx, "tag-editor-color-blue-checked".to_owned())
    });
    cx.simulate_input("Parsing");
    click(cx, "tag-editor-color-amber");
    cx.simulate_keystrokes("enter");
    until(cx, |_| {
        tags(&env)
            .tags
            .first()
            .map(|tag| (tag.name.clone(), tag.color))
            == Some(("Parsing".to_owned(), TagColor::Amber))
    });

    until(cx, |cx| shows(cx, format!("delete-tag-{id}")));
    click(cx, &format!("favorite-tag-{id}"));
    until(cx, |_| {
        favorites_in_file(&env) == serde_json::json!([id.to_string()])
    });
    click(cx, &format!("delete-tag-{id}"));
    until(cx, |cx| shows(cx, "tag-delete-confirmation".to_owned()));
    assert_eq!(
        DELETE_TAG_MESSAGE,
        "Remove this tag from all threads? The threads are kept."
    );
    click(cx, "confirm-delete-tag");
    until(cx, |_| tags(&env).tags.is_empty());
    until(cx, |_| favorites_in_file(&env) == serde_json::json!([]));
    until(cx, |cx| shows(cx, "tag-manager-empty".to_owned()));
    click(cx, "back-from-tag-manager");
    until(cx, |cx| !shows(cx, "tag-manager".to_owned()));
}

#[gpui::test]
fn the_menu_applies_and_removes_tags_and_the_row_shows_them(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    let (window, cx) = env.open(cx);

    open_menu(cx, thread);
    let shown = labels(&window, cx);
    assert!(
        shown.contains(&"Auto-tag Thread")
            && shown.contains(&"More Tags…")
            && !shown.contains(&"Manage Tags…")
            && !shown.contains(&"Apply Tag to Subthreads"),
        "{shown:?}"
    );
    click(cx, MenuItem::MoreTags.selector());
    click(cx, &format!("thread-tag-option-{}", parser.id));
    until(cx, |cx| {
        shows(cx, format!("thread-tag-{thread}-{}", parser.id))
    });
    assert_eq!(names_of(&env, thread), ["Parser"]);
    // Another process sees the tag the app applied.
    let other = env.other_runtime();
    let seen = env
        .tokio
        .block_on(
            env.host
                .spawn(async move { other.thread_tags().await.unwrap() }),
        )
        .unwrap();
    assert_eq!(seen.of(thread), [parser.id]);

    click(cx, &format!("thread-tag-option-{}-checked", parser.id));
    until(cx, |cx| !shows(cx, format!("thread-tags-{thread}")));
    assert!(names_of(&env, thread).is_empty());

    click(cx, "quick-tag-lime");
    until(cx, |cx| shows(cx, "quick-tag-lime-checked".to_owned()));
    assert_eq!(names_of(&env, thread), ["Lime"]);
    // "Parser" is orange but not the color's tag: as the reference's `ensure_color_shortcut`,
    // the shortcut makes "Orange" and keeps it (#160).
    click(cx, "quick-tag-orange");
    until(cx, |cx| shows(cx, "quick-tag-orange-checked".to_owned()));
    assert_eq!(names_of(&env, thread), ["Lime", "Orange"]);
    assert_eq!(
        tags(&env).color_shortcut(TagColor::Orange),
        tags(&env)
            .tags
            .iter()
            .find(|tag| tag.name == "Orange")
            .map(|tag| tag.id)
    );
    click(cx, "quick-tag-lime-checked");
    until(cx, |cx| shows(cx, "quick-tag-lime".to_owned()));
    assert_eq!(names_of(&env, thread), ["Orange"]);
}

#[gpui::test]
fn show_tag_names_puts_the_names_under_the_title_and_stays(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    tag_thread(&env, thread, parser.id);
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-tags-{thread}")));

    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "thread-list-filter");
    click(cx, "filter-show-tag-names");

    until(cx, |cx| {
        shows(cx, format!("thread-tag-name-{thread}-{}", parser.id))
    });
    assert!(!shows(cx, format!("thread-tags-{thread}")));
    let kept = std::fs::read_to_string(env.settings_file()).unwrap();
    assert!(kept.contains("\"show_tag_names\": true"), "{kept}");
    assert!(window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).settings().list.show_tag_names
    }));
}

#[gpui::test]
fn show_tag_names_in_the_thread_menu_turns_the_setting_on_and_off(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    tag_thread(&env, thread, parser.id);
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-tags-{thread}")));

    open_menu(cx, thread);
    assert!(!shows(cx, "thread-menu-show-tag-names-check".to_owned()));
    click(cx, MenuItem::ShowTagNames.selector());

    until(cx, |cx| {
        shows(cx, format!("thread-tag-name-{thread}-{}", parser.id))
    });
    let kept = std::fs::read_to_string(env.settings_file()).unwrap();
    assert!(kept.contains("\"show_tag_names\": true"), "{kept}");
    open_menu(cx, thread);
    assert!(shows(cx, "thread-menu-show-tag-names-check".to_owned()));
    click(cx, MenuItem::ShowTagNames.selector());
    until(cx, |cx| shows(cx, format!("thread-tags-{thread}")));
    assert!(!window.read_with(cx, |window, cx| {
        window.sidebar().read(cx).settings().list.show_tag_names
    }));
}

#[gpui::test]
fn the_tag_filter_shows_matching_threads_and_persists(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let tagged = env.answered("Fix the parser");
    env.server.reply(answer("Done."));
    let untagged = env.answered("Write the docs");
    let parser = create(&env, "Parser", TagColor::Orange);
    tag_thread(&env, tagged, parser.id);
    let (_window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{untagged}")));

    let header = bounds(cx, "section-projects".to_owned()).center();
    cx.simulate_mouse_move(header, None, Modifiers::none());
    click(cx, "thread-list-filter");
    click(cx, "filter-tags");
    click(cx, &format!("filter-tag-{}", parser.id));

    until(cx, |cx| !shows(cx, format!("thread-{untagged}")));
    assert!(shows(cx, format!("thread-{tagged}")));
    let settings = trama_app::sidebar_settings::SidebarSettings::load(env.settings_file());
    assert_eq!(settings.list.tags, [parser.id]);

    click(cx, &format!("filter-tag-{}-checked", parser.id));
    until(cx, |cx| shows(cx, format!("thread-{untagged}")));
}

#[gpui::test]
fn auto_tag_applies_the_tags_the_model_chose(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    wait_titles(&env);
    create(&env, "Docs", TagColor::Lime);
    let parser = create(&env, "Parser", TagColor::Orange);
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let json = serde_json::json!({ "name": "Parser" }).to_string();
    let mut reply = Reply::sse(
        anthropic::message_start("msg_t", 40)
            + &anthropic::text_block(0, &[&json])
            + &anthropic::message_end("end_turn", 30),
    );
    reply
        .body
        .insert(0, Piece::Wait(std::sync::Arc::clone(&release)));
    let (window, cx) = env.open(cx);
    env.server.side_reply(reply);

    open_menu(cx, thread);
    click(cx, MenuItem::AutoTag.selector());
    until(cx, |cx| labels(&window, cx).contains(&CHOOSING_TAG));
    release.notify_one();

    until(cx, |cx| {
        shows(cx, format!("thread-tag-{thread}-{}", parser.id))
    });
    assert_eq!(names_of(&env, thread), ["Parser"]);
}

#[gpui::test]
fn auto_tag_with_an_invalid_reply_says_why_in_a_notice(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    wait_titles(&env);
    env.server.side_reply(answer("Malformed tag reply."));
    let (window, cx) = env.open(cx);

    open_menu(cx, thread);
    click(cx, MenuItem::AutoTag.selector());

    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            matches!(
                window.sidebar().read(cx).dialog(),
                Some(Dialog::Notice { title, message })
                    if title == "Auto-tag Thread" && message.contains("the reply has no tag name")
            )
        })
    });
}

#[gpui::test]
fn apply_tag_to_subthreads_tags_every_thread_below(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let parent = env.answered("Fix the parser");
    let (child, grandchild) = on_runtime(&env, move |runtime| async move {
        let child = runtime.fork_thread(parent, None).await.unwrap().id;
        let grandchild = runtime.fork_thread(child, None).await.unwrap().id;
        (child, grandchild)
    });
    let parser = create(&env, "Parser", TagColor::Orange);
    tag_thread(&env, parent, parser.id);
    let (window, cx) = env.open(cx);

    open_menu(cx, parent);
    assert!(labels(&window, cx).contains(&"Apply Tag to Subthreads"));
    click(cx, MenuItem::ApplyTagsToSubthreads.selector());

    until(cx, |_| {
        names_of(&env, child) == ["Parser"] && names_of(&env, grandchild) == ["Parser"]
    });
    until(cx, |cx| !shows(cx, "sidebar-thread-menu".to_owned()));
    open_menu(cx, parent);
    until(cx, |cx| {
        !labels(&window, cx).contains(&"Apply Tag to Subthreads")
    });
}

#[gpui::test]
fn the_grouping_by_tag_shows_a_section_for_each_tag_and_untagged(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let untagged = env.answered("Write the docs");
    env.server.reply(answer("Done."));
    let tagged = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    create(&env, "Unused", TagColor::Gray);
    tag_thread(&env, tagged, parser.id);
    let (window, cx) = env.open(cx);

    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, |sidebar, cx| sidebar.set_group_by(GroupBy::Tag, cx));
    });

    until(cx, |cx| shows(cx, format!("section-tag-{}", parser.id)));
    assert_eq!(section_labels(&window, cx), ["Parser", "Untagged"]);
    let section = bounds(cx, format!("section-tag-{}", parser.id)).origin.y;
    let other = bounds(cx, "section-untagged".to_owned()).origin.y;
    let at = bounds(cx, format!("thread-{tagged}")).origin.y;
    assert!(section < at && at < other);
    assert!(bounds(cx, format!("thread-{untagged}")).origin.y > other);
}

fn row(tags: Vec<TagId>, parent: Option<ThreadId>) -> ThreadRow {
    ThreadRow {
        id: ThreadId::new(),
        checkout_id: trama_core::CheckoutId::new(),
        title: "A thread".to_owned(),
        status: ThreadStatus::Idle,
        mutation_version: trama_core::MutationVersion::INITIAL,
        waiting_on: None,
        unread: false,
        parent,
        depth: usize::from(parent.is_some()),
        has_children: false,
        marks: Marks::default(),
        without_project: true,
        kind: None,
        times: Times {
            created: Timestamp::from_millis(1_000),
            last_prompted: None,
            last_response: None,
        },
        tags,
        background_terminals: 0,
        progress: trama_runtime::Progress::Started,
    }
}

#[test]
fn a_thread_shows_in_its_first_tag_section() {
    let (a, b) = (
        Tag {
            id: TagId::new(),
            name: "A".to_owned(),
            color: TagColor::Red,
        },
        Tag {
            id: TagId::new(),
            name: "B".to_owned(),
            color: TagColor::Blue,
        },
    );
    let only_a = row(vec![a.id], None);
    let both = row(vec![a.id, b.id], None);
    let parent = row(Vec::new(), None);
    let child = row(vec![b.id], Some(parent.id));
    let data = SidebarData {
        threads: vec![only_a.clone(), both.clone(), parent.clone(), child.clone()],
        tags: vec![a, b],
        ..SidebarData::default()
    };
    let settings = ThreadListSettings {
        group_by: GroupBy::Tag,
        ..ThreadListSettings::default()
    };
    let now: jiff::Zoned = "2026-11-25T12:00:00+00:00[UTC]".parse().unwrap();

    let listed: Vec<(String, Vec<ThreadId>)> =
        thread_list::sections(&data, &settings, None, None, &now)
            .iter()
            .map(|section| {
                let ids = section
                    .blocks
                    .iter()
                    .flat_map(|block| thread_list::ids(&block.threads))
                    .collect();
                (section.label.clone(), ids)
            })
            .collect();

    assert_eq!(
        listed,
        [
            ("A".to_owned(), vec![only_a.id, both.id]),
            ("B".to_owned(), vec![child.id]),
            ("Untagged".to_owned(), vec![parent.id]),
        ]
    );
}

/// Writes `thread_list.favorite_tags` in the instance's settings file, as the agent would.
fn set_favorites(env: &Env, favorites: &serde_json::Value) {
    std::fs::write(
        env.settings_file(),
        serde_json::json!({ "thread_list": { "favorite_tags": favorites } }).to_string(),
    )
    .unwrap();
}

#[gpui::test]
fn the_favorite_tags_show_as_dots_in_their_order_and_toggle_the_tag(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    let review = create(&env, "Review", TagColor::Purple);
    let gone = TagId::new();
    set_favorites(
        &env,
        &serde_json::json!([
            review.id.to_string(),
            gone.to_string(),
            parser.id.to_string()
        ]),
    );
    let (_window, cx) = env.open(cx);

    open_menu(cx, thread);
    let (first, second) = (
        format!("quick-tag-{}", review.id),
        format!("quick-tag-{}", parser.id),
    );
    until(cx, |cx| {
        shows(cx, first.clone()) && shows(cx, second.clone())
    });
    assert!(bounds(cx, first.clone()).left() < bounds(cx, second.clone()).left());
    assert!(!shows(cx, format!("quick-tag-{gone}")));
    for shortcut in TagColor::ALL {
        assert!(!shows(cx, format!("quick-tag-{}", shortcut.as_str())));
    }

    click(cx, &second);
    until(cx, |cx| shows(cx, format!("{second}-checked")));
    assert_eq!(names_of(&env, thread), ["Parser"]);
    click(cx, &first);
    until(cx, |cx| shows(cx, format!("{first}-checked")));
    assert_eq!(names_of(&env, thread), ["Parser", "Review"]);
    click(cx, &format!("{second}-checked"));
    until(cx, |cx| shows(cx, second.clone()));
    assert_eq!(names_of(&env, thread), ["Review"]);
    assert_eq!(tags(&env).tags.len(), 2, "a favorite never creates a tag");
}

#[gpui::test]
fn a_long_favorite_list_keeps_its_last_dot_clickable(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let favorites: Vec<_> = (1..=46)
        .map(|i| {
            create(&env, &format!("Favorite {i}"), TagColor::Blue)
                .id
                .to_string()
        })
        .collect();
    set_favorites(&env, &serde_json::json!(favorites));
    let (_window, cx) = env.open(cx);
    open_menu(cx, thread);

    let first = format!("quick-tag-{}", favorites.first().unwrap());
    let last = format!("quick-tag-{}", favorites.last().unwrap());
    let row = "quick-tag-row".to_owned();
    until(cx, |cx| shows(cx, first.clone()) && shows(cx, row.clone()));
    let row_bounds = bounds(cx, row.clone());
    assert!(!shows(cx, last.clone()) || !row_bounds.contains(&bounds(cx, last.clone()).center()));
    cx.simulate_event(gpui::ScrollEvent {
        position: row_bounds.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-160.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    until(cx, |cx| {
        shows(cx, last.clone())
            && bounds(cx, row.clone()).contains(&bounds(cx, last.clone()).center())
    });
    click(cx, &last);
    until(cx, |cx| shows(cx, format!("{last}-checked")));
    assert_eq!(names_of(&env, thread), ["Favorite 46"]);
}

#[gpui::test]
fn a_favorite_click_toggles_the_tag_in_the_database_even_with_a_stale_dot(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    set_favorites(&env, &serde_json::json!([parser.id.to_string()]));
    let (_window, cx) = env.open(cx);
    open_menu(cx, thread);
    let selector = format!("quick-tag-{}", parser.id);
    until(cx, |cx| shows(cx, selector.clone()));

    let mut db = trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap();
    assert!(db.set_thread_tag(thread, parser.id, true).unwrap());
    assert!(shows(cx, selector.clone()));
    click(cx, &selector);

    until(cx, |_| tags(&env).of(thread).is_empty());
}

#[gpui::test]
fn null_keeps_the_color_shortcuts_an_empty_list_shows_no_dot_and_an_edit_shows_in_the_next_menu(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    set_favorites(&env, &serde_json::Value::Null);
    let (_window, cx) = env.open(cx);

    open_menu(cx, thread);
    until(cx, |cx| {
        TagColor::ALL
            .iter()
            .all(|tag| shows(cx, format!("quick-tag-{}", tag.as_str())))
    });

    // The agent empties the list while the app is open.
    set_favorites(&env, &serde_json::json!([]));
    open_menu(cx, thread);
    until(cx, |cx| !shows(cx, "quick-tag-orange".to_owned()));
    // The row keeps the "Auto-tag Thread" button.
    assert!(shows(cx, MenuItem::AutoTag.selector().to_owned()));

    set_favorites(&env, &serde_json::json!([parser.id.to_string()]));
    open_menu(cx, thread);
    until(cx, |cx| shows(cx, format!("quick-tag-{}", parser.id)));
    assert!(!shows(cx, "quick-tag-orange".to_owned()));
}

fn favorites_in_file(env: &Env) -> serde_json::Value {
    let text = std::fs::read_to_string(env.settings_file()).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|root| root.pointer("/thread_list/favorite_tags").cloned())
        .unwrap_or(serde_json::Value::Null)
}

#[gpui::test]
fn the_manager_favorites_a_tag_into_the_settings_and_takes_it_back(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let parser = create(&env, "Parser", TagColor::Orange);
    let review = create(&env, "Review", TagColor::Purple);
    let orange = create(&env, "Orange", TagColor::Orange);
    let (_window, cx) = env.open(cx);

    open_menu(cx, thread);
    click(cx, "quick-tag-orange");
    until(cx, |cx| shows(cx, "quick-tag-orange-checked".to_owned()));
    on_runtime(&env, move |runtime| async move {
        runtime
            .update_tag(orange.id, "Orange", TagColor::Red)
            .await
            .unwrap();
    });
    until(cx, |cx| shows(cx, "quick-tag-orange-dot-red".to_owned()));
    click(cx, MenuItem::MoreTags.selector());
    click(cx, MenuItem::ManageTags.selector());
    until(cx, |cx| shows(cx, "tag-manager-favorites-hint".to_owned()));
    assert!(shows(cx, format!("favorite-tag-{}-checked", orange.id)));
    assert_eq!(favorites_in_file(&env), serde_json::Value::Null);
    // The first favorite turns the null list, the color shortcuts, into a list of one, as the
    // reference's `render_managed_tag`.
    click(cx, &format!("favorite-tag-{}", review.id));
    until(cx, |cx| {
        shows(cx, format!("favorite-tag-{}-checked", review.id))
    });
    assert_eq!(
        favorites_in_file(&env),
        serde_json::json!([review.id.to_string()])
    );
    assert!(shows(cx, format!("favorite-tag-{}", orange.id)));
    click(cx, &format!("favorite-tag-{}", parser.id));
    until(cx, |_| {
        favorites_in_file(&env) == serde_json::json!([review.id.to_string(), parser.id.to_string()])
    });
    click(cx, "back-from-tag-manager");

    open_menu(cx, thread);
    until(cx, |cx| shows(cx, format!("quick-tag-{}", parser.id)));
    assert!(shows(cx, format!("quick-tag-{}", review.id)));
    assert!(!shows(cx, "quick-tag-orange".to_owned()));

    // Taking every favorite back leaves an empty list, which shows no dot.
    click(cx, MenuItem::MoreTags.selector());
    click(cx, MenuItem::ManageTags.selector());
    click(cx, &format!("favorite-tag-{}-checked", review.id));
    click(cx, &format!("favorite-tag-{}-checked", parser.id));
    until(cx, |_| favorites_in_file(&env) == serde_json::json!([]));
    until(cx, |cx| shows(cx, format!("favorite-tag-{}", parser.id)));
    click(cx, "back-from-tag-manager");
    open_menu(cx, thread);
    until(cx, |cx| shows(cx, MenuItem::AutoTag.selector().to_owned()));
    assert!(!shows(cx, format!("quick-tag-{}", parser.id)));
    assert!(!shows(cx, "quick-tag-orange".to_owned()));
}
