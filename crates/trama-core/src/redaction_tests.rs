// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::{MIN_LENGTH, REDACTED, Redactions, Unnamed};
use crate::external::{
    ExternalBlock, ExternalContent, ExternalMessage, ExternalTerminal, ExternalToolCall,
    MessageKind,
};
use crate::{
    ChangedSetting, ContentBlock, HookEvent, HookNotice, HookNoticeKind, Reasoning, SettingsChange,
    SettingsChangeScope,
};

fn redactions(secrets: &[(&str, &str)]) -> Redactions {
    let redactions = Redactions::new();
    redactions.replace_vault(
        secrets
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    redactions
}

#[test]
fn a_file_comment_redacts_the_selected_part_of_a_secret_and_keeps_its_quote() {
    let redactions = redactions(&[("TOKEN", "fixture-secret-part")]);
    let text = "key=fixture-secret-part; call()";
    let select = |picked: &str| {
        let start = text.find(picked).unwrap();
        let (excerpt, quote) =
            crate::FileExcerpt::of_file("/work", "test.rs", text, start..start + picked.len());
        crate::CommentGroup {
            id: Some(crate::CommentId::new()),
            message: crate::MessageId::new(),
            offset: 0,
            before: String::new(),
            quote,
            after: String::new(),
            comments: vec![crate::CommentEntry::new("person", "Check this")],
            file: Some(excerpt),
        }
    };
    let groups = vec![select("secret-part"), select("call()")];
    let redacted = redactions.blocks(vec![ContentBlock::Comments(crate::Comments { groups })]);
    let [ContentBlock::Comments(comments)] = redacted.as_slice() else {
        panic!("expected a group of comments");
    };
    let model = comments.as_model_text();

    assert_eq!(comments.groups[0].quote, "[redacted:TOKEN]");
    assert!(model.contains("key=<quote>[redacted:TOKEN]</quote>; call()"));
    assert!(model.contains("key=[redacted:TOKEN]; <quote>call()</quote>"));
    assert!(!model.contains("secret-part"));
}

#[test]
fn an_open_stream_redacts_checkout_values_learned_after_it_started() {
    let root = Redactions::new();
    let first = root.scoped();
    let mut stream = first.stream();
    let mut output = stream.push("Before the other checkout: ");
    root.update_scoped_checkout_files([(
        "other/.env".into(),
        vec![("TEST_TOKEN".to_owned(), "fixture-other-value".to_owned())],
    )]);
    output.push_str(&stream.push("fixture-other-"));
    root.update_scoped_checkout_files([]);
    output.push_str(&stream.push("value"));
    output.push_str(&stream.finish());

    assert_eq!(output, "Before the other checkout: [redacted:TEST_TOKEN]");
    assert_eq!(first.text("fixture-other-value"), "[redacted:TEST_TOKEN]");
    assert_eq!(
        root.scoped().text("fixture-other-value"),
        "fixture-other-value"
    );
}

#[test]
fn each_value_becomes_the_name_of_its_secret_and_the_rest_of_the_text_stays() {
    let redactions = redactions(&[("GITHUB_TOKEN", "ghp_abc123xyz"), ("NPM", "npm_0987654321")]);

    let text = redactions.text("token ghp_abc123xyz, de novo ghp_abc123xyz e npm_0987654321.");

    assert_eq!(
        text,
        "token [redacted:GITHUB_TOKEN], de novo [redacted:GITHUB_TOKEN] e [redacted:NPM]."
    );
    assert_eq!(redactions.text("nada aqui"), "nada aqui");
}

#[test]
fn a_value_inside_another_gives_way_to_the_longer_one() {
    let redactions = redactions(&[("CURTO", "segredo-123"), ("LONGO", "segredo-1234567")]);

    assert_eq!(
        redactions.text("a segredo-1234567 b segredo-123 c"),
        "a [redacted:LONGO] b [redacted:CURTO] c"
    );
}

#[test]
fn overlapping_values_keep_the_one_that_starts_first() {
    let redactions = redactions(&[("A", "abcdefgh"), ("B", "efghijkl")]);

    assert_eq!(redactions.text("abcdefghijkl"), "[redacted:A]ijkl");
}

#[test]
fn a_short_value_is_not_redacted_and_the_set_reports_its_size() {
    let short = "x".repeat(MIN_LENGTH - 1);
    let enough = "y".repeat(MIN_LENGTH);
    let redactions = redactions(&[("DEBUG", "1"), ("SHORT", &short), ("TOKEN", &enough)]);
    redactions.add_vault("PORTA", "3000");

    assert_eq!(redactions.len(), 1);
    assert_eq!(
        redactions.text(&format!("1 {short} {enough} 3000")),
        format!("1 {short} [redacted:TOKEN] 3000")
    );
}

#[test]
fn replacing_drops_the_old_values_and_adding_keeps_them() {
    let redactions = redactions(&[("ANTIGO", "valor-antigo")]);
    assert!(!redactions.is_empty());

    redactions.replace_vault([("NOVO".to_owned(), "valor-do-novo".to_owned())]);
    redactions.add_vault("OP", "valor-do-1password");

    assert_eq!(
        redactions.text("valor-antigo valor-do-novo valor-do-1password"),
        "valor-antigo [redacted:NOVO] [redacted:OP]"
    );
    redactions.replace_vault([]);
    assert!(redactions.is_empty());
}

#[test]
fn the_clones_share_the_set_and_the_debug_hides_the_values() {
    let redactions = Redactions::new();
    let clone = redactions.clone();

    clone.add_vault("TOKEN", "segredo-compartilhado");

    assert_eq!(redactions.text("segredo-compartilhado"), "[redacted:TOKEN]");
    let shown = format!("{redactions:?}");
    assert!(!shown.contains("segredo-compartilhado"), "{shown}");
    assert!(shown.contains('1'), "{shown}");
}

#[test]
fn the_blocks_have_the_values_redacted_where_the_text_goes() {
    let redactions = redactions(&[("TOKEN", "tok-secreto-42")]);
    let external = ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: "msg-1".to_owned(),
        content: vec![ExternalContent::Text {
            text: "o agente viu tok-secreto-42".to_owned(),
        }],
    });

    let blocks = redactions.blocks(vec![
        ContentBlock::Text {
            text: "use tok-secreto-42".to_owned(),
        },
        ContentBlock::Thinking(Reasoning::Plain {
            thinking: "pensei em tok-secreto-42".to_owned(),
        }),
        ContentBlock::ToolUse {
            id: "call-1".to_owned(),
            name: "terminal".to_owned(),
            input: json!({ "command": "curl -H 'x: tok-secreto-42'", "lines": [1, "tok-secreto-42"] }),
        },
        ContentBlock::ToolResult {
            tool_use_id: "call-1".to_owned(),
            content: "resposta com tok-secreto-42".to_owned(),
            is_error: true,
        },
        ContentBlock::External(external),
    ]);

    let redacted_external = ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: "msg-1".to_owned(),
        content: vec![ExternalContent::Text {
            text: "o agente viu [redacted:TOKEN]".to_owned(),
        }],
    });
    assert_eq!(
        blocks,
        vec![
            ContentBlock::Text {
                text: "use [redacted:TOKEN]".to_owned(),
            },
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "pensei em [redacted:TOKEN]".to_owned(),
            }),
            ContentBlock::ToolUse {
                id: "call-1".to_owned(),
                name: "terminal".to_owned(),
                input: json!({
                    "command": "curl -H 'x: [redacted:TOKEN]'",
                    "lines": [1, "[redacted:TOKEN]"],
                }),
            },
            ContentBlock::ToolResult {
                tool_use_id: "call-1".to_owned(),
                content: "resposta com [redacted:TOKEN]".to_owned(),
                is_error: true,
            },
            ContentBlock::External(redacted_external),
        ]
    );
}

#[test]
fn a_terminal_has_the_values_redacted_in_its_output_bytes_and_not_in_the_base64() {
    let redactions = redactions(&[("GITHUB_TOKEN", "ghp-valor-do-terminal")]);
    let mut terminal = ExternalTerminal::new("term-1");
    terminal.command = Some("env".to_owned());
    terminal.output = b"GITHUB_TOKEN=ghp-valor-do-terminal\n".to_vec();

    let blocks = redactions.blocks(vec![ContentBlock::External(ExternalBlock::Terminal(
        terminal,
    ))]);

    let [ContentBlock::External(ExternalBlock::Terminal(redacted))] = blocks.as_slice() else {
        panic!("{blocks:?}");
    };
    assert_eq!(redacted.output, b"GITHUB_TOKEN=[redacted:GITHUB_TOKEN]\n");
    assert_eq!(redacted.command.as_deref(), Some("env"));
}

#[test]
fn an_external_block_whose_redacted_json_does_not_parse_back_goes_as_the_marker_only() {
    // O valor é a tag do status: o marcador nela não volta ao tipo.
    let redactions = redactions(&[("STATUS", "in_progress")]);
    let mut call = ExternalToolCall::new("call-1");
    call.status = crate::external::ToolCallStatus::InProgress;
    call.title = Some("rodando in_progress".to_owned());

    let blocks = redactions.blocks(vec![ContentBlock::External(ExternalBlock::ToolCall(call))]);

    assert_eq!(
        blocks,
        vec![ContentBlock::Text {
            text: REDACTED.to_owned()
        }]
    );
}

#[test]
fn signed_reasoning_and_blocks_without_the_values_stay_as_they_came() {
    let redactions = redactions(&[("TOKEN", "tok-secreto-42")]);
    let untouched = vec![
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "tok-secreto-42".to_owned(),
            signature: "assinatura".to_owned(),
        }),
        ContentBlock::External(ExternalBlock::Message(ExternalMessage {
            kind: MessageKind::User,
            message_id: "msg-2".to_owned(),
            content: vec![ExternalContent::Text {
                text: "nada secreto".to_owned(),
            }],
        })),
        ContentBlock::Text {
            text: "nada secreto".to_owned(),
        },
    ];

    assert_eq!(redactions.blocks(untouched.clone()), untouched);
    assert_eq!(Redactions::new().blocks(untouched.clone()), untouched);
}

#[test]
fn a_hook_notice_has_the_values_redacted_in_the_hook_the_subject_and_the_text() {
    let redactions = redactions(&[("TOKEN", "tok-secreto-42")]);
    let notice = HookNotice {
        event: HookEvent::PreToolUse,
        subject: Some("Bash tok-secreto-42".to_owned()),
        hook: "aviso.sh tok-secreto-42".to_owned(),
        kind: HookNoticeKind::Message,
        text: "o token é tok-secreto-42".to_owned(),
    };

    let blocks = redactions.blocks(vec![ContentBlock::Hook(notice.clone())]);

    let redacted = HookNotice {
        subject: Some("Bash [redacted:TOKEN]".to_owned()),
        hook: "aviso.sh [redacted:TOKEN]".to_owned(),
        text: "o token é [redacted:TOKEN]".to_owned(),
        ..notice
    };
    assert_eq!(blocks, [ContentBlock::Hook(redacted.clone())]);
    assert_eq!(redactions.hook_notice(notice), redacted);
    let silent = HookNotice {
        subject: None,
        ..redacted
    };
    assert_eq!(redactions.hook_notice(silent.clone()), silent);
}

#[test]
fn a_settings_change_has_the_values_redacted_in_each_new_value() {
    let redactions = redactions(&[("TOKEN", "tok-secreto-42")]);
    let change = SettingsChange {
        file: "/ws/.trama/settings.json".into(),
        scope: SettingsChangeScope::Workspace,
        keys: vec![
            ChangedSetting {
                key: "hooks.Stop".to_owned(),
                value: Some(json!([{ "hooks": [{ "command": "avisa tok-secreto-42" }] }])),
            },
            ChangedSetting {
                key: "mcp.servers.docs".to_owned(),
                value: None,
            },
        ],
        barred: false,
    };

    let blocks = redactions.blocks(vec![ContentBlock::Settings(change.clone())]);

    let mut redacted = change.clone();
    redacted.keys[0].value = Some(json!([{ "hooks": [{ "command": "avisa [redacted:TOKEN]" }] }]));
    assert_eq!(blocks, [ContentBlock::Settings(redacted.clone())]);
    assert_eq!(redactions.settings_change(change), redacted);
}

#[test]
fn an_unnamed_value_becomes_the_marker_and_a_short_one_stays() {
    let mut unnamed = Unnamed::default();
    assert!(unnamed.is_empty());
    unnamed.extend(["sk-ant-0123456789".to_owned(), "curto".to_owned()]);

    let text = unnamed.text("a chave sk-ant-0123456789 e o curto");

    assert_eq!(text, format!("a chave {REDACTED} e o curto"));
    assert_eq!(unnamed.len(), 1);
    assert_eq!(format!("{unnamed:?}"), "Unnamed { values: 1 }");
}

#[test]
fn where_two_unnamed_values_overlap_the_longer_one_goes_whole() {
    let mut unnamed = Unnamed::default();
    unnamed.extend(["abcdefgh".to_owned(), "abcdefghij".to_owned()]);

    assert_eq!(unnamed.text("x abcdefghij y"), format!("x {REDACTED} y"));
    assert_eq!(unnamed.text("nada aqui"), "nada aqui");
}

#[test]
fn a_json_value_has_each_text_redacted_and_keeps_the_field_names() {
    let redactions = redactions(&[("GITHUB_TOKEN", "ghp_abc123xyz")]);

    let value = redactions.value(json!({
        "ghp_abc123xyz": ["token ghp_abc123xyz", 3, { "dentro": "ghp_abc123xyz" }],
    }));

    assert_eq!(
        value,
        json!({
            "ghp_abc123xyz": ["token [redacted:GITHUB_TOKEN]", 3, { "dentro": "[redacted:GITHUB_TOKEN]" }],
        })
    );
}

#[test]
fn a_name_known_without_its_value_says_where_it_comes_from_and_redacts_nothing() {
    use super::{Origin, Source};

    let redactions = Redactions::new();
    redactions.replace_names(Source::Vault, ["DEPLOY_KEY".to_owned()]);

    assert_eq!(
        redactions.origin("DEPLOY_KEY"),
        Some(Origin::Named {
            source: Source::Vault,
            file: None,
        })
    );
    assert_eq!(redactions.origin("OTHER_KEY"), None);
    assert_eq!(
        redactions.text("DEPLOY_KEY fica no texto"),
        "DEPLOY_KEY fica no texto"
    );
    assert!(redactions.is_empty());

    redactions.replace_names(Source::Vault, Vec::new());
    assert_eq!(redactions.origin("DEPLOY_KEY"), None);
}

#[test]
fn a_known_value_says_its_origin_before_a_name_without_value() {
    use super::{Origin, Source};

    let redactions = Redactions::new();
    redactions.replace_names(Source::Vault, ["API_TOKEN".to_owned()]);
    redactions.replace_source(
        Source::Process,
        [("API_TOKEN".to_owned(), "valor-do-processo".to_owned())],
    );

    assert_eq!(
        redactions.origin("API_TOKEN"),
        Some(Origin::Named {
            source: Source::Process,
            file: None,
        })
    );
}

#[test]
fn a_name_with_a_space_or_a_bracket_becomes_a_label_that_restores_its_value() {
    let redactions = Redactions::new();
    redactions.replace_source(
        super::Source::Checkout,
        [("API KEY".to_owned(), "s3cr3t-valor-1".to_owned())],
    );
    let text = "\"API KEY\" = \"s3cr3t-valor-1\"";

    let reading = redactions.reading(text);

    assert_eq!(
        redactions.text(text),
        "\"API KEY\" = \"[redacted:API_KEY]\""
    );
    assert_eq!(
        reading
            .restorer()
            .restore("x = \"[redacted:API_KEY]\"")
            .unwrap(),
        "x = \"s3cr3t-valor-1\""
    );
}

#[test]
fn a_comment_on_a_file_has_the_values_redacted_in_the_lines_it_carries() {
    let redactions = redactions(&[("TOKEN", "tok-secreto-42")]);
    let text = "let key = \"tok-secreto-42\";\n";
    let (excerpt, quote) = crate::FileExcerpt::of_file("/work", "keys.rs", text, 0..text.len() - 1);
    let group = crate::CommentGroup {
        id: None,
        message: crate::MessageId::new(),
        offset: 0,
        before: String::new(),
        quote,
        after: String::new(),
        comments: vec![crate::CommentEntry::new("Felipe", "Move it?")],
        file: Some(excerpt),
    };

    let blocks = redactions.blocks(vec![ContentBlock::Comments(crate::Comments {
        groups: vec![group],
    })]);

    let ContentBlock::Comments(comments) = &blocks[0] else {
        panic!("the block stays a comments block");
    };
    let group = &comments.groups[0];
    assert_eq!(group.quote, "let key = \"[redacted:TOKEN]\";");
    let excerpt = group.file.as_ref().unwrap();
    assert_eq!(excerpt.lines[0].text, "let key = \"[redacted:TOKEN]\";");
    assert!(!comments.as_model_text().contains("tok-secreto-42"));
}
