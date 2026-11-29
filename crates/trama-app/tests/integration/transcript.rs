//! How the transcript groups a thread: the person's messages, the prose, the thinking alone and
//! the groups of actions with their summary, and how it lays them out with their folds.

use std::collections::HashMap;

use trama_app::transcript::{
    Action, ActionKind, Block, Document, Entry, Piece, entries, pieces, summary,
};
use trama_core::external::{
    self, ExternalContent, ExternalEvent, MessageKind, Patch, ToolCallPatch, ToolKind,
};
use trama_core::{ContentBlock, Message, MessageId, Reasoning, Role, ThreadId, Timestamp, TurnId};

fn tool(id: &str, name: &str, title: &str) -> Piece {
    Piece::Tool {
        id: id.to_owned(),
        name: name.to_owned(),
        title: title.to_owned(),
    }
}

fn action(kind: ActionKind) -> Action {
    Action {
        id: "toolu".to_owned(),
        kind,
        tool: String::new(),
        title: String::new(),
        output: None,
        failed: false,
        duration_ms: None,
    }
}

#[test]
fn the_summary_counts_each_kind_in_the_order_it_came_and_ends_with_thought() {
    let actions = [
        action(ActionKind::Command),
        action(ActionKind::Read),
        action(ActionKind::Read),
        action(ActionKind::Read),
    ];

    assert_eq!(
        summary(&actions, true),
        "Ran a command, read 3 files, thought"
    );
    assert_eq!(summary(&actions[..1], false), "Ran a command");
    assert_eq!(
        summary(
            &[action(ActionKind::Command), action(ActionKind::Command)],
            true
        ),
        "Ran 2 commands, thought"
    );
    assert_eq!(
        summary(
            &[action(ActionKind::Edit), action(ActionKind::Search)],
            false
        ),
        "Edited a file, searched once"
    );
}

#[test]
fn tools_and_thinking_between_two_pieces_of_prose_make_one_group() {
    let turn = vec![
        Piece::User("How are we?".to_owned()),
        Piece::Thinking("Look first".to_owned()),
        Piece::Text("Let me check.".to_owned()),
        tool("t1", "terminal", "ls"),
        Piece::Thinking("And the plan".to_owned()),
        tool("t2", "terminal", "cat plan.md"),
        Piece::Output {
            id: "t1".to_owned(),
            content: "a\nb".to_owned(),
            failed: false,
            duration_ms: None,
        },
        Piece::Text("All good.".to_owned()),
    ];

    let found = entries(&[turn]);

    assert_eq!(found.len(), 5);
    assert_eq!(found[0], Entry::User("How are we?".to_owned()));
    assert_eq!(
        found[1],
        Entry::Thinking {
            key: "0:0".to_owned(),
            text: "Look first".to_owned(),
        }
    );
    assert_eq!(found[2], Entry::Prose("Let me check.".to_owned()));
    let Entry::Actions {
        key,
        summary,
        actions,
        thinking,
    } = &found[3]
    else {
        panic!("{found:?}");
    };
    assert_eq!(key, "0:1");
    assert_eq!(summary, "Ran 2 commands, thought");
    assert_eq!(actions[0].output.as_deref(), Some("a\nb"));
    assert_eq!(actions[1].output, None);
    assert_eq!(thinking, &["And the plan".to_owned()]);
    assert_eq!(found[4], Entry::Prose("All good.".to_owned()));
}

fn message(role: Role, content: Vec<ContentBlock>) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content,
        created_at: Timestamp::from_millis(0),
    }
}

#[test]
fn the_recorded_messages_leave_the_notices_for_the_agent_out() {
    let messages = [
        message(
            Role::User,
            vec![ContentBlock::Text {
                text: "<checkout-path>\n/tmp/p\n</checkout-path>".to_owned(),
            }],
        ),
        message(
            Role::User,
            vec![ContentBlock::Text {
                text: "<task>Keep this XML prompt.</task>".to_owned(),
            }],
        ),
        message(
            Role::Assistant,
            vec![
                ContentBlock::Thinking(Reasoning::Anthropic {
                    thinking: "Hmm".to_owned(),
                    signature: "s".to_owned(),
                }),
                ContentBlock::ToolUse {
                    id: "t1".to_owned(),
                    name: "read_file".to_owned(),
                    input: serde_json::json!({ "path": "a.rs" }),
                },
            ],
        ),
        message(
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: "t1".to_owned(),
                content: "fn a() {}".to_owned(),
                is_error: true,
            }],
        ),
    ];

    assert_eq!(
        pieces(&messages),
        vec![
            Piece::Prompt {
                text: "<task>Keep this XML prompt.</task>".to_owned(),
                message: messages[1].id,
            },
            Piece::Thinking("Hmm".to_owned()),
            tool("t1", "read_file", "a.rs"),
            Piece::Output {
                id: "t1".to_owned(),
                content: "fn a() {}".to_owned(),
                failed: true,
                duration_ms: None,
            },
        ]
    );
}

#[test]
fn external_agent_messages_and_tools_appear_once_in_the_recorded_turn() {
    let mut blocks = Vec::new();
    let chunk = |kind, id: &str, text: &str| ExternalEvent::MessageChunk {
        kind,
        message_id: id.to_owned(),
        content: ExternalContent::Text {
            text: text.to_owned(),
        },
    };
    external::apply(
        &mut blocks,
        chunk(MessageKind::User, "user", "Ignored echo"),
    );
    external::apply(
        &mut blocks,
        chunk(MessageKind::Thought, "thinking", "Let me check."),
    );
    let mut call = ToolCallPatch::new("call");
    call.kind = Patch::Set(ToolKind::Execute);
    call.title = Patch::Set("ls".to_owned());
    external::apply(&mut blocks, ExternalEvent::ToolCall(call));
    external::apply(&mut blocks, chunk(MessageKind::Agent, "reply", "All "));
    external::apply(&mut blocks, chunk(MessageKind::Agent, "reply", "good."));

    // The echo of the prompt is what a subagent's parent sent it (#169); the store shows it only
    // in a subagent's thread, where no prompt of the person is recorded.
    assert_eq!(
        pieces(&[message(Role::Assistant, blocks)]),
        [
            Piece::Delegated {
                text: "Ignored echo".to_owned(),
                recipient: None,
            },
            Piece::Thinking("Let me check.".to_owned()),
            tool("call", "terminal", "ls"),
            Piece::Text("All good.".to_owned()),
        ]
    );
}

#[test]
fn the_document_folds_every_group_but_one_that_ends_the_transcript() {
    let turns = vec![
        vec![
            Piece::User("Go".to_owned()),
            tool("t1", "read_file", "a.rs"),
            Piece::Text("Read it.".to_owned()),
        ],
        vec![
            Piece::User("Again".to_owned()),
            Piece::Thinking("Deep\nthought".to_owned()),
            tool("t2", "terminal", "cargo test"),
        ],
    ];
    let found = entries(&turns);

    let document = Document::new(&found, &HashMap::new(), &[], &[]);

    assert_eq!(
        document.text,
        "Go\n\nRead a file\n\nRead it.\n\nAgain\n\nRan a command, thought\nDeep\nthought\ncargo test"
    );
    let folds: Vec<_> = document
        .blocks
        .iter()
        .filter_map(|placed| match &placed.block {
            Block::Fold { key, open, .. } => Some((key.as_str(), *open)),
            _ => None,
        })
        .collect();
    assert_eq!(folds, [("0:0", false), ("1:0", true)]);
    assert_eq!(document.muted, vec![57..69]);
    let avatars = document
        .blocks
        .iter()
        .filter(|placed| placed.block == Block::Avatar)
        .count();
    assert_eq!(avatars, 2);

    let closed = Document::new(
        &found,
        &HashMap::from([("1:0".to_owned(), false)]),
        &[],
        &[],
    );
    assert!(closed.text.ends_with("Ran a command, thought"));
    let opened = Document::new(&found, &HashMap::from([("0:0".to_owned(), true)]), &[], &[]);
    assert!(
        opened
            .text
            .starts_with("Go\n\nRead a file\na.rs\n\nRead it.")
    );
}

#[test]
fn the_queue_closes_the_document_with_its_messages() {
    let found = entries(&[vec![Piece::User("Go".to_owned())]]);

    let document = Document::new(&found, &HashMap::new(), &[], &["Next\nstep".to_owned()]);

    assert_eq!(document.text, "Go\n\nQueued: Next step");
    let queue = document.blocks.last().unwrap();
    assert_eq!(queue.block, Block::Queue(vec!["Next\nstep".to_owned()]));
    assert_eq!(queue.line, 4..21);
    assert_eq!(queue.block.rows(), 2);
    assert_eq!(document.opaque(), vec![4..21]);
}

fn text_message(role: Role, text: &str) -> Message {
    message(
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

#[test]
fn only_the_prompts_that_open_a_turn_can_be_edited() {
    let messages = [
        text_message(Role::User, "First"),
        text_message(Role::User, "<checkout-path>\n/tmp/p\n</checkout-path>"),
        text_message(Role::Assistant, "Reply"),
        text_message(Role::User, "Read from the queue"),
    ];

    assert_eq!(
        pieces(&messages),
        vec![
            Piece::Prompt {
                text: "First".to_owned(),
                message: messages[0].id,
            },
            Piece::Text("Reply".to_owned()),
            Piece::User("Read from the queue".to_owned()),
        ]
    );
    assert_eq!(
        pieces(&messages[..1])[0].clone().fixed(),
        Piece::User("First".to_owned())
    );
}

#[test]
fn a_prompt_edited_in_place_moves_what_follows_it_in_the_document() {
    let first = MessageId::new();
    let second = MessageId::new();
    let found = entries(&[
        vec![
            Piece::Prompt {
                text: "Go".to_owned(),
                message: first,
            },
            Piece::Text("Done.".to_owned()),
        ],
        vec![
            Piece::Prompt {
                text: "Again".to_owned(),
                message: second,
            },
            tool("t1", "terminal", "ls"),
        ],
    ]);
    let document = Document::new(&found, &HashMap::new(), &[], &[]);
    assert_eq!(document.text, "Go\n\nDone.\n\nAgain\n\nRan a command\nls");
    assert_eq!(document.prompts[0].range, 0..2);
    assert_eq!(document.prompts[1].range, 11..16);
    assert_eq!(document.prompt_at(2).unwrap().message, first);
    assert_eq!(document.prompt_at(16).unwrap().message, second);
    assert!(document.prompt_at(5).is_none());

    let edited = document.with_prompt_text(&(0..2), "Go further");

    assert_eq!(
        edited.text,
        "Go further\n\nDone.\n\nAgain\n\nRan a command\nls"
    );
    assert_eq!(edited.markdown, vec![0..10, 12..17, 19..24]);
    assert_eq!(edited.prompts[0].range, 0..10);
    assert_eq!(edited.prompts[1].range, 19..24);
    let lines: Vec<_> = edited
        .blocks
        .iter()
        .map(|placed| placed.line.clone())
        .collect();
    assert_eq!(lines, vec![0..0, 19..19, 26..39, 40..42]);
}

#[test]
fn a_page_read_of_a_terminals_retained_output_says_which_page_of_how_many() {
    let output = |id: &str, content: &str| Piece::Output {
        id: id.to_owned(),
        content: content.to_owned(),
        failed: false,
        duration_ms: None,
    };
    let turn = vec![
        tool("toolu_1", "terminal", "cargo test"),
        output(
            "toolu_1",
            "ok\n\n[This output is too long for one result, so it was retained as `out_0a1b2c` \
             in 6 pages; this is page 6, the latest. Read the earlier pages with \
             read_tool_output.]",
        ),
        tool("toolu_2", "read_tool_output", "read_tool_output"),
        output("toolu_2", "first\n\n[Page 1 of 6 of `out_0a1b2c`.]"),
        tool("toolu_3", "read_tool_output", "read_tool_output"),
        output("toolu_3", "other\n\n[Page 2 of 3 of `out_ffffff`.]"),
    ];

    let Entry::Actions { actions, .. } = &entries(&[turn])[0] else {
        panic!("the calls make one group");
    };

    assert_eq!(actions[1].title, "terminal output — Page 1 of 6");
    assert_eq!(actions[2].title, "tool output — Page 2 of 3");
}
