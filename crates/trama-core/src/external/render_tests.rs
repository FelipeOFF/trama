use serde_json::json;

use super::*;
use crate::ContentBlock;
use crate::external::{
    Diff, DiffChange, ExternalBlock, ExternalContent, ExternalMessage, ExternalSession,
    ExternalTerminal, ExternalToolCall, MessageKind, Notice, NoticeSeverity, Plan, PlanEntry,
    PlanPriority, PlanStatus, TerminalExit, ToolCallLocation, ToolCallSection, ToolCallStatus,
    ToolKind,
};

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

fn message(kind: MessageKind, message_id: &str, content: Vec<ExternalContent>) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind,
        message_id: message_id.to_owned(),
        content,
    }))
}

fn external(block: ExternalBlock) -> ContentBlock {
    ContentBlock::External(block)
}

/// O texto que o provider lê de `blocks`, que precisa ser um bloco só.
fn read(blocks: &[ContentBlock]) -> String {
    match &*as_text(blocks) {
        [ContentBlock::Text { text }] => text.clone(),
        other => panic!("esperava um bloco de texto, veio {other:?}"),
    }
}

#[test]
fn a_turn_reads_as_the_agent_messages_and_each_tool_call_with_input_output_and_diff() {
    let card = ExternalToolCall {
        title: Some("Editando src/main.rs".to_owned()),
        kind: ToolKind::Edit,
        status: ToolCallStatus::Completed,
        locations: vec![ToolCallLocation {
            path: "/repo/src/main.rs".to_owned(),
            line: Some(3),
        }],
        raw_input: Some(json!({ "file_path": "/repo/src/main.rs" })),
        raw_output: Some(json!({ "ok": true })),
        sections: vec![
            ToolCallSection::Content(text("Editei o main.")),
            ToolCallSection::Diff(Diff {
                changes: vec![DiffChange::Modify {
                    path: "/repo/src/main.rs".to_owned(),
                }],
                patch: Some(
                    "diff --git a/repo/src/main.rs b/repo/src/main.rs\n-old\n+new\n".to_owned(),
                ),
            }),
        ],
        ..ExternalToolCall::new("toolu_1")
    };
    let blocks = [
        message(MessageKind::User, "u1", vec![text("edite o main")]),
        message(MessageKind::Thought, "m1", vec![text("Vou ler o main.")]),
        message(MessageKind::Agent, "m1", vec![text("Vou editar o main.")]),
        external(ExternalBlock::ToolCall(card)),
        message(MessageKind::Agent, "m2", vec![text("Pronto.")]),
    ];

    assert_eq!(
        read(&blocks),
        "Vou editar o main.

Chamada de ferramenta: Editando src/main.rs (concluída)
Arquivos: /repo/src/main.rs:3
Entrada:
```json
{
  \"file_path\": \"/repo/src/main.rs\"
}
```
Saída:
```
Editei o main.
```
Alterações:
```diff
diff --git a/repo/src/main.rs b/repo/src/main.rs
-old
+new
```

Pronto."
    );
}

#[test]
fn the_output_of_a_tool_call_terminal_reads_as_the_screen_shows_it() {
    let card = ExternalToolCall {
        title: Some("Rodando os testes".to_owned()),
        kind: ToolKind::Execute,
        status: ToolCallStatus::Failed,
        raw_input: Some(json!({ "command": "cargo test" })),
        sections: vec![ToolCallSection::Terminal {
            terminal_id: "term_1".into(),
        }],
        ..ExternalToolCall::new("toolu_2")
    };
    let terminal = ExternalTerminal {
            command: Some("cargo test".to_owned()),
            output: b"\x1b[32mCompiling\x1b[0m 1/2\rCompiling 2/2\r\ntest x ... \x1b[31mFAILED\x1b[0m\n\x1b]0;cargo\x07"
                .to_vec(),
            exit_status: Some(TerminalExit {
                exit_code: Some(101),
                signal: None,
            }),
            ..ExternalTerminal::new("term_1")
        };
    let blocks = [
        external(ExternalBlock::ToolCall(card)),
        external(ExternalBlock::Terminal(terminal)),
    ];

    assert_eq!(
        read(&blocks),
        "Chamada de ferramenta: Rodando os testes (falhou)
Entrada:
```json
{
  \"command\": \"cargo test\"
}
```
Saída:
```
$ cargo test
Compiling 2/2
test x ... FAILED
(saiu com 101)
```"
    );
}

#[test]
fn content_without_text_raw_output_and_a_diff_without_patch_read_as_short_descriptions() {
    let read_file = read_file_fixture();
    let search = ExternalToolCall {
        raw_output: Some(json!({ "matches": 2 })),
        sections: vec![ToolCallSection::Subagent {
            session_id: "sess_child".into(),
        }],
        ..ExternalToolCall::new("toolu_4")
    };
    let blocks = [
        message(
            MessageKind::Agent,
            "m1",
            vec![
                ExternalContent::Image {
                    mime_type: "image/png".to_owned(),
                    data: "iVBORw0KGgo=".to_owned(),
                    uri: None,
                },
                ExternalContent::Audio {
                    mime_type: "audio/wav".to_owned(),
                    data: "UklGRg==".to_owned(),
                },
                ExternalContent::ResourceLink {
                    uri: "file:///repo/src/main.rs".to_owned(),
                    name: "main.rs".to_owned(),
                    title: None,
                    description: None,
                    mime_type: None,
                    size: None,
                },
                ExternalContent::TextResource {
                    uri: "file:///repo/README.md".to_owned(),
                    mime_type: Some("text/markdown".to_owned()),
                    text: "Rode:\n```\ncargo test\n```\n".to_owned(),
                },
                ExternalContent::BlobResource {
                    uri: "file:///repo/logo.bin".to_owned(),
                    mime_type: None,
                    blob: "AAEC".to_owned(),
                },
            ],
        ),
        external(ExternalBlock::ToolCall(read_file)),
        external(ExternalBlock::ToolCall(search)),
    ];

    assert_eq!(
        read(&blocks),
        "[imagem image/png]

[áudio audio/wav]

[main.rs](file:///repo/src/main.rs)

file:///repo/README.md:
````
Rode:
```
cargo test
```
````

[recurso file:///repo/logo.bin]

Chamada de ferramenta: Read (em andamento)
Saída:
```
fn main() {}
```
Alterações:
```
adicionado /repo/a.rs
apagado /repo/b.rs
modificado /repo/c.rs
movido /repo/d.rs para /repo/e.rs
copiado /repo/f.rs para /repo/g.rs
```

Chamada de ferramenta: toolu_4 (pendente)
Saída:
```
subagente sess_child
```"
    );
}

#[test]
fn the_plan_reads_as_a_checklist() {
    let entry = |content: &str, status| PlanEntry {
        content: content.to_owned(),
        priority: PlanPriority::Medium,
        status,
    };
    let blocks = [external(ExternalBlock::Plan(Plan {
        plan_id: "p1".to_owned(),
        content: crate::external::PlanContent::Items {
            entries: vec![
                entry("Ler o main", PlanStatus::Completed),
                entry("Editar o main", PlanStatus::InProgress),
                entry("Rodar os testes", PlanStatus::Pending),
                entry("Publicar", PlanStatus::Cancelled),
            ],
        },
    }))];

    assert_eq!(
        read(&blocks),
        "Plano:
- [x] Ler o main
- [ ] Editar o main (em andamento)
- [ ] Rodar os testes
- [ ] Publicar (cancelado)"
    );
}

#[test]
fn empty_messages_and_both_forms_of_empty_plans_do_not_reach_the_provider() {
    use crate::external::PlanContent;

    for empty in [
        message(MessageKind::Agent, "empty", Vec::new()),
        external(ExternalBlock::Plan(Plan {
            plan_id: "items".to_owned(),
            content: PlanContent::Items {
                entries: Vec::new(),
            },
        })),
        external(ExternalBlock::Plan(Plan {
            plan_id: "markdown".to_owned(),
            content: PlanContent::Markdown {
                markdown: String::new(),
                path: Some("plan.md".into()),
            },
        })),
    ] {
        assert_eq!(&*as_text(std::slice::from_ref(&empty)), &[]);
        assert_eq!(
            read(&[
                message(MessageKind::Agent, "before", vec![text("Antes.")]),
                empty,
                message(MessageKind::Agent, "after", vec![text("Depois.")]),
            ]),
            "Antes.\n\nDepois."
        );
    }
}

#[test]
fn each_run_of_external_content_becomes_one_text_block_and_a_run_without_text_goes_away() {
    let notice = Notice {
        severity: NoticeSeverity::Warning,
        title: "Contexto quase cheio".to_owned(),
        description: None,
    };
    let blocks = [
        ContentBlock::Text {
            text: "leia o main".to_owned(),
        },
        message(MessageKind::Agent, "m1", vec![text("Li o main.")]),
        external(ExternalBlock::Notice(notice)),
        message(MessageKind::Agent, "m2", vec![text("Está certo.")]),
        ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "ok".to_owned(),
            is_error: false,
        },
        message(MessageKind::Thought, "m3", vec![text("Acabou.")]),
        external(ExternalBlock::Session(ExternalSession::default())),
    ];

    assert_eq!(
        *as_text(&blocks),
        [
            ContentBlock::Text {
                text: "leia o main".to_owned(),
            },
            ContentBlock::Text {
                text: "Li o main.\n\nEstá certo.".to_owned(),
            },
            ContentBlock::ToolResult {
                tool_use_id: "toolu_1".to_owned(),
                content: "ok".to_owned(),
                is_error: false,
            },
        ]
    );
}

#[test]
fn blocks_without_external_content_pass_untouched() {
    let blocks = [ContentBlock::Text {
        text: "leia o main".to_owned(),
    }];

    assert!(matches!(as_text(&blocks), std::borrow::Cow::Borrowed(_)));
}

fn read_file_fixture() -> ExternalToolCall {
    ExternalToolCall {
        name: Some("Read".to_owned()),
        status: ToolCallStatus::InProgress,
        raw_output: Some(json!("fn main() {}")),
        sections: vec![ToolCallSection::Diff(Diff {
            changes: vec![
                DiffChange::Add {
                    path: "/repo/a.rs".to_owned(),
                },
                DiffChange::Delete {
                    path: "/repo/b.rs".to_owned(),
                },
                DiffChange::Modify {
                    path: "/repo/c.rs".to_owned(),
                },
                DiffChange::Move {
                    old_path: "/repo/d.rs".to_owned(),
                    path: "/repo/e.rs".to_owned(),
                },
                DiffChange::Copy {
                    old_path: "/repo/f.rs".to_owned(),
                    path: "/repo/g.rs".to_owned(),
                },
            ],
            patch: None,
        })],
        ..ExternalToolCall::new("toolu_3")
    }
}
