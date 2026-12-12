//! The composer's prefixes (#147, #173, L40) in the GPUI test context, as the reference's: `@`
//! (and ctrl-space) opens the mention picker with its categories, typing filters the checkout's
//! files and folders, the threads, the thread's terminals and the skills, and the chosen mention
//! reaches the agent as a reference; `/` lists the commands and the
//! skills and runs the chosen one; and `?` at the start of the draft is typed, the draft going to
//! the agent, as in the reference without its chat mode.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use gpui::{Entity, Modifiers, VisualTestContext};
use trama_app::composer_settings::send_keys;
use trama_app::terminal::InlineTerminal;
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, shows, until};

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// An empty thread of the project, open in the window.
fn opened<'a>(
    env: &Env,
    cx: &'a mut gpui::TestAppContext,
) -> (
    Entity<TramaWindow>,
    Entity<ThreadView>,
    ThreadId,
    &'a mut VisualTestContext,
) {
    env.workspace_checkout();
    let workspace = env.workspace();
    let runtime = env.runtime().clone();
    let thread = env
        .tokio
        .block_on(async move { runtime.create_thread(workspace).await })
        .unwrap()
        .id;
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{thread}")));
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).can_start_review())
    });
    (window, view, thread, cx)
}

fn draft(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::draft_text)
}

/// The labels of the picker's items, in order; none while it is closed.
fn items(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Option<Vec<String>> {
    view.read_with(cx, ThreadView::picker_labels)
}

fn lists(view: &Entity<ThreadView>, cx: &VisualTestContext, label: &str) -> bool {
    items(view, cx).is_some_and(|items| items.iter().any(|item| item == label))
}

/// Whether the fake provider got a turn request whose messages have the text.
fn asked(env: &Env, text: &str) -> bool {
    env.server.requests().iter().any(|request| {
        request.path.starts_with("/v1/messages")
            && request.json()["messages"].to_string().contains(text)
    })
}

#[gpui::test]
fn an_at_sign_lists_the_checkout_files_and_the_chosen_one_reaches_the_agent_as_a_reference(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    fs::create_dir(env.project().join("docs")).unwrap();
    fs::write(env.project().join("docs/guide final!.md"), "# Guide\n").unwrap();
    fs::write(env.project().join("notes.txt"), "notes\n").unwrap();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Read @gui");

    until(cx, |cx| lists(&view, cx, "docs/guide final!.md"));
    assert!(shows(cx, "mention-picker".to_owned()));
    assert!(!lists(&view, cx, "notes.txt"), "{:?}", items(&view, cx));
    cx.simulate_keystrokes("enter");

    assert_eq!(draft(&view, cx), "Read @file:<docs/guide%20final!.md> ");
    assert_eq!(items(&view, cx), None);
    env.server.reply(answer("Read it."));
    cx.simulate_keystrokes(send_keys());
    until(cx, |_| asked(&env, "worktree://"));
    assert!(
        asked(&env, "[docs/guide final!.md]("),
        "the mention became a link"
    );
}

#[gpui::test]
fn typing_unicode_and_moving_to_the_start_of_a_word_keeps_editing(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("é");
    cx.simulate_keystrokes("left");
    cx.simulate_input("um ");

    assert_eq!(draft(&view, cx), "um é");
    assert_eq!(items(&view, cx), None);
}

/// A skill the person can invoke, in her own skills folder.
fn skill(env: &Env, name: &str, description: &str, body: &str) {
    let dir = env.dir.path().join("home/.agents/skills").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n"),
    )
    .unwrap();
}

#[gpui::test]
fn ctrl_space_opens_the_mentions_at_the_caret(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    fs::write(env.project().join("notes.txt"), "notes\n").unwrap();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Look at");
    cx.simulate_keystrokes("ctrl-space");

    assert_eq!(draft(&view, cx), "Look at @");
    until(cx, |cx| lists(&view, cx, "Files & Directories"));
    assert!(lists(&view, cx, "Terminals"), "{:?}", items(&view, cx));
}

#[gpui::test]
fn the_mentions_list_the_skills_and_one_goes_to_the_start_of_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    skill(&env, "notes", "Writes release notes", "Write the notes.");
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Please @not");

    until(cx, |cx| lists(&view, cx, "/notes"));
    cx.simulate_keystrokes("tab");
    assert_eq!(draft(&view, cx), "/notes Please ");
}

#[gpui::test]
fn a_slash_lists_the_commands_and_the_skills_and_sends_the_chosen_skill(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    skill(
        &env,
        "notes",
        "Writes release notes",
        "Write the notes in RELEASE.md.",
    );
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/");
    until(cx, |cx| lists(&view, cx, "/notes"));
    assert_eq!(
        items(&view, cx).unwrap(),
        [
            "/fork",
            "/review",
            "/archive",
            "/compact",
            "/add-project",
            "/change-model",
            "/set-thinking-level",
            "/reset-fork-introduction",
            "/notes"
        ]
    );
    assert!(shows(cx, "mention-item-/review".to_owned()));

    cx.simulate_input("notes");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items == ["/notes"])
    });
    env.server.reply(answer("Written."));
    // The send keys take the skill and send the message (`MentionPickerConfirmAndSend`).
    cx.simulate_keystrokes(send_keys());

    until(cx, |_| asked(&env, "Write the notes in RELEASE.md."));
    assert_eq!(draft(&view, cx), "");
}

#[gpui::test]
fn a_slash_without_a_match_says_so_and_the_keys_stay_with_the_composer(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/zzz");

    until(cx, |cx| shows(cx, "mention-empty".to_owned()));
    cx.simulate_keystrokes("enter");
    assert_eq!(draft(&view, cx), "/zzz\n");
}

#[gpui::test]
fn reopening_the_picker_lists_a_skill_added_while_the_thread_was_open(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/new-skill");
    until(cx, |cx| shows(cx, "mention-empty".to_owned()));
    cx.simulate_keystrokes("enter");
    skill(&env, "new-skill", "Added while composing", "Body.");

    cx.simulate_input("/new-skill");
    until(cx, |cx| lists(&view, cx, "/new-skill"));
}

#[gpui::test]
fn the_archive_command_runs_when_chosen(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, thread, cx) = opened(&env, cx);

    cx.simulate_input("/arch");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items == ["/archive"])
    });
    cx.simulate_keystrokes("enter");

    assert_eq!(draft(&view, cx), "");
    until(cx, |cx| !shows(cx, format!("thread-{thread}")));
    let db = trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap();
    assert!(db.thread(thread).unwrap().archived);
}

#[gpui::test]
fn the_change_model_command_opens_the_model_selector(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/change-model");
    until(cx, |cx| lists(&view, cx, "/change-model"));
    cx.simulate_keystrokes("enter");

    until(cx, |cx| {
        view.read_with(cx, |view, _| view.model_menu_open())
    });
    assert_eq!(draft(&view, cx), "");
}

#[gpui::test]
fn the_add_project_command_opens_the_add_project_menu(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/add-project");
    until(cx, |cx| lists(&view, cx, "/add-project"));
    cx.simulate_keystrokes("enter");

    until(cx, |cx| {
        view.read_with(cx, |view, _| view.add_project_menu_open())
    });
    assert_eq!(draft(&view, cx), "");
}

#[gpui::test]
fn the_send_shortcut_does_not_execute_a_selected_command(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, thread, cx) = opened(&env, cx);
    cx.simulate_input("Explain /arch");
    until(cx, |cx| lists(&view, cx, "/archive"));

    env.server.reply(answer("The archive command."));
    cx.simulate_keystrokes(send_keys());

    until(cx, |_| asked(&env, "Explain /arch"));
    let db = trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap();
    assert!(!db.thread(thread).unwrap().archived);
}

#[gpui::test]
fn the_arrows_move_the_choice_and_escape_closes_the_picker(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    skill(&env, "alpha", "The first", "First.");
    skill(&env, "beta", "The second", "Second.");
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items.len() == 10)
    });
    cx.simulate_keystrokes("escape");
    assert_eq!(items(&view, cx), None);
    cx.simulate_input("x");
    assert_eq!(items(&view, cx), None, "the closed word stays closed");
    cx.simulate_keystrokes("enter");
    assert_eq!(draft(&view, cx), "/x\n");

    cx.simulate_input("/");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items.len() == 10)
    });
    // From /fork: down to /beta, then up to /alpha.
    cx.simulate_keystrokes("down down down down down down down down down up enter");
    assert_eq!(draft(&view, cx), "/alpha /x\n");
}

#[gpui::test]
fn moving_the_caret_sideways_dismisses_the_picker(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("/rev");
    until(cx, |cx| lists(&view, cx, "/review"));
    cx.simulate_keystrokes("left");
    cx.simulate_input("X");

    assert_eq!(draft(&view, cx), "/reXv");
    assert_eq!(items(&view, cx), None);
}

#[gpui::test]
fn keyboard_navigation_scrolls_the_selected_row_into_view(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    for index in 0..20 {
        fs::write(env.project().join(format!("file-{index}.md")), "file").unwrap();
    }
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("@file:file");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items.len() == 20)
    });

    // The card holds about 16 rows, as the reference's popover, and scrolls to the rest.
    let picker = bounds(cx, "mention-picker".to_owned());
    assert!(picker.size.height <= gpui::px(394.), "{picker:?}");
    let key = items(&view, cx).unwrap().pop().unwrap();
    let last = format!("mention-item-{key}");
    assert!(bounds(cx, last.clone()).top() > picker.bottom());
    cx.simulate_keystrokes("ctrl-p");
    let last = bounds(cx, last);
    assert!(last.top() >= picker.top());
    assert!(last.bottom() <= picker.bottom());
    cx.simulate_keystrokes("tab");
    assert_eq!(draft(&view, cx), format!("@file:<{key}> "));
}

#[gpui::test]
fn an_at_sign_alone_lists_the_categories_and_one_lists_only_its_items(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    fs::create_dir(env.project().join("docs")).unwrap();
    fs::write(env.project().join("docs/guide.md"), "# Guide\n").unwrap();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("See @");

    until(cx, |cx| {
        items(&view, cx)
            .is_some_and(|items| items == ["Trama", "Files & Directories", "Threads", "Terminals"])
    });
    let documentation = "mention-documentation".to_owned();
    let picker = bounds(cx, "mention-picker".to_owned());
    assert!(bounds(cx, documentation.clone()).left() >= picker.right());
    cx.simulate_keystrokes("down");
    assert!(!shows(cx, documentation));
    cx.simulate_keystrokes("enter");
    assert_eq!(draft(&view, cx), "See @file:");
    until(cx, |cx| lists(&view, cx, "docs/guide.md"));
    assert!(lists(&view, cx, "docs/"), "{:?}", items(&view, cx));
    assert!(!lists(&view, cx, "New Terminal"), "{:?}", items(&view, cx));
    cx.simulate_input("gui");
    until(cx, |cx| {
        items(&view, cx)
            .is_some_and(|items| items.first().map(String::as_str) == Some("docs/guide.md"))
    });
    cx.simulate_keystrokes("enter");
    assert_eq!(draft(&view, cx), "See @file:<docs/guide.md> ");

    cx.simulate_input("@terminal:zz");
    until(cx, |cx| shows(cx, "mention-empty".to_owned()));
    assert_eq!(items(&view, cx), Some(Vec::new()));
}

/// An answered thread with the prompt as its title.
fn titled(env: &Env, prompt: &str) -> ThreadId {
    let thread = env.answered(prompt);
    let runtime = env.runtime().clone();
    let title = prompt.to_owned();
    env.tokio
        .block_on(async move { runtime.rename_thread(thread, title).await })
        .unwrap();
    thread
}

#[gpui::test]
fn typing_after_the_at_sign_filters_the_folders_and_the_threads_together(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    fs::create_dir_all(env.project().join("tests/unit")).unwrap();
    fs::write(env.project().join("tests/unit/a.rs"), "").unwrap();
    env.server.reply(answer("Done."));
    let other = titled(&env, "Write the tests");
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("@tests");

    until(cx, |cx| {
        lists(&view, cx, "tests/") && lists(&view, cx, &format!("Write the tests:{other}"))
    });
    let folder = "mention-item-tests/".to_owned();
    assert!(shows(cx, folder));
}

#[gpui::test]
fn a_mentioned_thread_and_ask_about_using_trama_reach_the_agent_as_links(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("The build is green."));
    let other = titled(&env, "Check the build");
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Continue @thread:che");
    until(cx, |cx| {
        lists(&view, cx, &format!("Check the build:{other}"))
    });
    cx.simulate_keystrokes("enter");
    cx.simulate_input("@");
    until(cx, |cx| lists(&view, cx, "Trama"));
    cx.simulate_keystrokes("enter");

    assert_eq!(
        draft(&view, cx),
        format!(
            "Continue [Check the build](trama://thread/{other}) [Trama](trama://skill/trama-help) "
        )
    );
    env.server.reply(answer("Read them."));
    cx.simulate_keystrokes(send_keys());
    // The links go as they are, with nothing attached (L84, L85).
    until(cx, |_| asked(&env, "trama://skill/trama-help"));
    assert!(asked(&env, &format!("trama://thread/{other}")));
    assert!(!asked(&env, &format!("thread-{other}.md")));
    assert!(!asked(&env, "trama-documentation.md"));
}

#[gpui::test]
fn a_question_mark_at_the_start_is_typed_and_the_draft_goes_to_the_agent(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("?Why is the build red");
    assert_eq!(draft(&view, cx), "?Why is the build red");
    env.server.reply(answer("A test failed."));
    cx.simulate_keystrokes(send_keys());

    until(cx, |_| asked(&env, "?Why is the build red"));
}

/// A runtime whose interactive shell is `/bin/sh`.
fn with_shell() -> Env {
    Env::with(|options| {
        options
            .with_env_vars([("PATH", "/usr/bin:/bin")])
            .with_setting("terminal.shell", "/bin/sh")
    })
}

fn terminals(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Vec<Entity<InlineTerminal>> {
    view.read_with(cx, |view, cx| view.terminals().read(cx).all().to_vec())
}

#[gpui::test]
fn new_terminal_in_the_mentions_opens_a_shell(cx: &mut gpui::TestAppContext) {
    let env = with_shell();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Run @new");
    until(cx, |cx| lists(&view, cx, "New Terminal"));
    cx.simulate_keystrokes("enter");

    until(cx, |cx| terminals(&view, cx).len() == 1);
    assert_eq!(draft(&view, cx), "Run ");
}

/// The name the thread's own project goes by in "New Terminal".
fn project_name(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .place()
            .and_then(|place| place.project.clone())
            .unwrap()
    })
}

#[gpui::test]
fn the_terminals_category_opens_a_shell_in_the_project_chosen_under_new_terminal(
    cx: &mut gpui::TestAppContext,
) {
    let env = with_shell();
    let api = fs::canonicalize(env.dir.path()).unwrap().join("api");
    fs::create_dir_all(&api).unwrap();
    let (_window, view, thread, cx) = opened(&env, cx);
    let runtime = env.runtime().clone();
    let dir = api.clone();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.attach_project(thread, &dir, None).await }),
        )
        .unwrap()
        .unwrap();
    view.update(cx, ThreadView::open_terminal);
    until(cx, |cx| terminals(&view, cx).len() == 1);
    let existing = terminals(&view, cx).remove(0);
    let existing_id = existing.read_with(cx, |terminal, _| terminal.id());
    view.update_in(cx, ThreadView::focus_composer);
    let own = project_name(&view, cx);

    cx.simulate_input("@terminal:");

    until(cx, |cx| {
        items(&view, cx)
            .is_some_and(|items| items.len() == 3 && items[..2] == [own.clone(), "api".to_owned()])
    });
    assert!(shows(cx, "mention-section-New Terminal".to_owned()));
    assert!(shows(cx, "mention-section-Existing Terminals".to_owned()));
    let heading = bounds(cx, "mention-section-Existing Terminals".to_owned());
    let api_row = bounds(cx, "mention-item-api".to_owned());
    assert!(api_row.bottom() <= heading.top());
    assert!(items(&view, cx).unwrap()[2].starts_with("sh — "));

    cx.simulate_keystrokes("down enter");

    until(cx, |cx| terminals(&view, cx).len() == 2);
    assert_eq!(draft(&view, cx), "");
    let opened = terminals(&view, cx)
        .into_iter()
        .find(|terminal| terminal.read_with(cx, |terminal, _| terminal.id()) != existing_id)
        .unwrap();
    let dir = opened.read_with(cx, |terminal, _| terminal.info().dir.clone());
    assert_eq!(dir.canonicalize().unwrap(), api);
}

#[gpui::test]
fn the_project_of_the_thread_under_new_terminal_opens_a_shell_in_its_checkout(
    cx: &mut gpui::TestAppContext,
) {
    let env = with_shell();
    let (_window, view, _thread, cx) = opened(&env, cx);
    let own = project_name(&view, cx);

    cx.simulate_input("@terminal:");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| items == [own.clone()])
    });
    assert!(!shows(cx, "mention-section-Existing Terminals".to_owned()));
    let at = bounds(cx, format!("mention-item-{own}")).center();
    cx.simulate_click(at, Modifiers::none());

    until(cx, |cx| terminals(&view, cx).len() == 1);
    let terminal = terminals(&view, cx).remove(0);
    let dir = terminal.read_with(cx, |terminal, _| terminal.info().dir.clone());
    assert_eq!(
        dir.canonicalize().unwrap(),
        env.project().canonicalize().unwrap()
    );
}

#[gpui::test]
fn a_non_primary_member_of_a_virtual_workspace_can_open_its_own_shell(
    cx: &mut gpui::TestAppContext,
) {
    let env = with_shell();
    let api = env.dir.path().join("api");
    fs::create_dir(&api).unwrap();
    let runtime = env.runtime().clone();
    let project = env.project();
    let member = api.clone();
    let thread = env.tokio.block_on(async move {
        let workspace = runtime
            .create_virtual_workspace(
                "Services",
                &[("app".to_owned(), project), ("backend".to_owned(), member)],
            )
            .await
            .unwrap();
        runtime
            .create_thread(workspace.opened.workspace.id)
            .await
            .unwrap()
            .id
    });
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{thread}")));
    let view = open_thread(&window, thread, cx);
    view.update_in(cx, ThreadView::focus_composer);

    cx.simulate_input("@terminal:");

    until(cx, |cx| lists(&view, cx, "backend"));
    assert!(lists(&view, cx, "app"));
    let row = bounds(cx, "mention-item-backend".to_owned());
    cx.simulate_click(row.center(), Modifiers::none());

    until(cx, |cx| terminals(&view, cx).len() == 1);
    let terminal = terminals(&view, cx).remove(0);
    let dir = terminal.read_with(cx, |terminal, _| terminal.info().dir.clone());
    assert_eq!(dir.canonicalize().unwrap(), api.canonicalize().unwrap());
}

#[gpui::test]
fn a_terminal_in_the_mentions_reaches_the_agent_as_an_attachment_of_its_screen(
    cx: &mut gpui::TestAppContext,
) {
    let env = with_shell();
    let (_window, view, _thread, cx) = opened(&env, cx);
    view.update(cx, ThreadView::open_terminal);
    until(cx, |cx| terminals(&view, cx).len() == 1);
    let terminal = terminals(&view, cx).remove(0);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| shows(cx, format!("inline-terminal-{id}")));
    cx.simulate_input("echo sum=$((40+2))");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        terminal.read_with(cx, |terminal, _| terminal.screen_text().contains("sum=42"))
    });
    view.update(cx, ThreadView::open_terminal);
    until(cx, |cx| terminals(&view, cx).len() == 2);
    view.update_in(cx, ThreadView::focus_composer);

    cx.simulate_input("What failed? @sh");
    until(cx, |cx| {
        items(&view, cx).is_some_and(|items| {
            items
                .iter()
                .filter(|item| item.starts_with("sh — "))
                .count()
                == 2
        })
    });
    cx.simulate_keystrokes("enter");

    let text = draft(&view, cx);
    assert!(
        text.starts_with(&format!("What failed? \n[terminal-{id}.txt · ")),
        "{text}"
    );
    env.server.reply(answer("Nothing failed."));
    cx.simulate_keystrokes(send_keys());
    // The screen is kept as an attachment of the thread, which the agent reads by its URI (L46).
    let uri = format!("/terminal-{id}.txt");
    until(cx, |_| asked(&env, "attachment://") && asked(&env, &uri));
    assert!(!asked(&env, "sum=42"));
}

#[gpui::test]
fn a_click_on_the_fork_command_opens_a_fork_of_the_thread(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("/");
    until(cx, |cx| shows(cx, "mention-item-/fork".to_owned()));
    let at = bounds(cx, "mention-item-/fork".to_owned()).center();
    cx.simulate_click(at, Modifiers::none());

    assert_eq!(draft(&view, cx), "");
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).store().read(cx).fork_parent() == Some(thread))
        })
    });
}
