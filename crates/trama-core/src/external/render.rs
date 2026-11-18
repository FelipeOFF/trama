//! O conteúdo externo em texto, para um provider ler a thread.

use std::borrow::Cow;

use serde_json::Value;

use super::{
    DiffChange, ExternalBlock, ExternalContent, ExternalTerminal, ExternalToolCall, MessageKind,
    Plan, PlanStatus, TerminalExit, ToolCallSection, ToolCallStatus,
};
use crate::ContentBlock;

/// Os blocos como um provider os lê: cada sequência de blocos externos vira um bloco de texto, e os
/// outros passam como estão. Uma sequência que não rende texto some.
///
/// Rendem texto as mensagens do agente, os cards de tool call, com a entrada, a saída (inclusive a
/// dos terminais que o card mostra) e o diff, e o plano. Ficam de fora o pensamento, as mensagens
/// da pessoa, que o transcript do Trama já tem, os avisos e o estado da sessão.
pub fn as_text(blocks: &[ContentBlock]) -> Cow<'_, [ContentBlock]> {
    if !blocks
        .iter()
        .any(|block| matches!(block, ContentBlock::External(_)))
    {
        return Cow::Borrowed(blocks);
    }
    let terminals: Vec<&ExternalTerminal> = blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::External(ExternalBlock::Terminal(terminal)) => Some(terminal),
            _ => None,
        })
        .collect();
    let mut readable = Vec::new();
    let mut run = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::External(external) => run.extend(render(external, &terminals)),
            other => {
                close_run(&mut run, &mut readable);
                readable.push(other.clone());
            }
        }
    }
    close_run(&mut run, &mut readable);
    Cow::Owned(readable)
}

/// Junta os textos da sequência num bloco só.
fn close_run(run: &mut Vec<String>, readable: &mut Vec<ContentBlock>) {
    if !run.is_empty() {
        readable.push(ContentBlock::Text {
            text: run.join("\n\n"),
        });
        run.clear();
    }
}

/// O texto de um bloco externo, se ele rende algum.
fn render(block: &ExternalBlock, terminals: &[&ExternalTerminal]) -> Option<String> {
    match block {
        ExternalBlock::Message(message) => match message.kind {
            MessageKind::Agent if !message.content.is_empty() => Some(content(&message.content)),
            MessageKind::Agent | MessageKind::User | MessageKind::Thought => None,
        },
        ExternalBlock::ToolCall(card) => Some(tool_call(card, terminals)),
        ExternalBlock::Plan(plan) if !plan.content.is_empty() => Some(plan_text(plan)),
        ExternalBlock::Plan(_)
        | ExternalBlock::Terminal(_)
        | ExternalBlock::Notice(_)
        | ExternalBlock::Compaction(_)
        | ExternalBlock::Subagent(_)
        | ExternalBlock::SessionMessage(_)
        | ExternalBlock::Session(_) => None,
    }
}

fn content(parts: &[ExternalContent]) -> String {
    let parts: Vec<String> = parts.iter().map(part).collect();
    parts.join("\n\n")
}

fn part(part: &ExternalContent) -> String {
    match part {
        ExternalContent::Text { text } => text.clone(),
        ExternalContent::Image { mime_type, .. } => format!("[imagem {mime_type}]"),
        ExternalContent::Audio { mime_type, .. } => format!("[áudio {mime_type}]"),
        ExternalContent::ResourceLink { uri, name, .. } => format!("[{name}]({uri})"),
        ExternalContent::TextResource { uri, text, .. } => format!("{uri}:\n{}", fenced("", text)),
        ExternalContent::BlobResource { uri, .. } => format!("[recurso {uri}]"),
    }
}

fn tool_call(card: &ExternalToolCall, terminals: &[&ExternalTerminal]) -> String {
    let label = card
        .title
        .as_deref()
        .or(card.name.as_deref())
        .unwrap_or(card.tool_call_id.as_str());
    let mut lines = vec![format!(
        "Chamada de ferramenta: {label} ({})",
        status(card.status)
    )];
    if !card.locations.is_empty() {
        let locations: Vec<String> = card
            .locations
            .iter()
            .map(|location| match location.line {
                Some(line) => format!("{}:{line}", location.path),
                None => location.path.clone(),
            })
            .collect();
        lines.push(format!("Arquivos: {}", locations.join(", ")));
    }
    if let Some(input) = &card.raw_input {
        lines.push("Entrada:".to_owned());
        lines.push(fenced("json", &pretty(input)));
    }
    let mut output = Vec::new();
    let mut diffs = Vec::new();
    for section in &card.sections {
        match section {
            ToolCallSection::Content(content) => output.push(part(content)),
            ToolCallSection::Terminal { terminal_id } => output.extend(
                terminals
                    .iter()
                    .find(|terminal| terminal.terminal_id == *terminal_id)
                    .map(|terminal| terminal_text(terminal)),
            ),
            ToolCallSection::Subagent { session_id } => {
                output.push(format!("subagente {session_id}"));
            }
            ToolCallSection::Diff(diff) => diffs.push(match &diff.patch {
                Some(patch) => fenced("diff", patch),
                None => fenced("", &changes(&diff.changes)),
            }),
        }
    }
    if !output.is_empty() {
        lines.push("Saída:".to_owned());
        lines.push(fenced("", &output.join("\n\n")));
    } else if let Some(raw) = &card.raw_output {
        lines.push("Saída:".to_owned());
        lines.push(match raw {
            Value::String(text) => fenced("", text),
            other => fenced("json", &pretty(other)),
        });
    }
    for diff in diffs {
        lines.push("Alterações:".to_owned());
        lines.push(diff);
    }
    lines.join("\n")
}

fn status(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pendente",
        ToolCallStatus::InProgress => "em andamento",
        ToolCallStatus::Paused => "pausada",
        ToolCallStatus::Completed => "concluída",
        ToolCallStatus::Failed => "falhou",
        ToolCallStatus::Cancelled => "cancelada",
    }
}

fn changes(changes: &[DiffChange]) -> String {
    let lines: Vec<String> = changes
        .iter()
        .map(|change| match change {
            DiffChange::Add { path } => format!("adicionado {path}"),
            DiffChange::Delete { path } => format!("apagado {path}"),
            DiffChange::Modify { path } => format!("modificado {path}"),
            DiffChange::Move { old_path, path } => format!("movido {old_path} para {path}"),
            DiffChange::Copy { old_path, path } => format!("copiado {old_path} para {path}"),
        })
        .collect();
    lines.join("\n")
}

/// O terminal como a tela mostra: o comando, a saída sem sequências de controle e como terminou.
fn terminal_text(terminal: &ExternalTerminal) -> String {
    let mut lines = Vec::new();
    if let Some(command) = &terminal.command {
        lines.push(format!("$ {command}"));
    }
    let screen = screen(&terminal.output);
    let screen = screen.trim_end_matches('\n');
    if !screen.is_empty() {
        lines.push(screen.to_owned());
    }
    match &terminal.exit_status {
        Some(TerminalExit {
            exit_code: Some(code),
            ..
        }) => lines.push(format!("(saiu com {code})")),
        Some(TerminalExit {
            signal: Some(signal),
            ..
        }) => lines.push(format!("(morto por {signal})")),
        Some(_) => lines.push("(terminou)".to_owned()),
        None => {}
    }
    lines.join("\n")
}

/// A saída como texto: sem as sequências de escape e, em cada linha, só o que ficou depois do
/// último retorno de carro, como numa barra de progresso.
fn screen(output: &[u8]) -> String {
    let text = without_escapes(&String::from_utf8_lossy(output)).replace("\r\n", "\n");
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| {
            line.rsplit('\r')
                .find(|piece| !piece.is_empty())
                .unwrap_or("")
        })
        .collect();
    lines.join("\n")
}

/// O texto sem as sequências de escape ANSI: CSI (cores, cursor), OSC (título) e as de dois
/// caracteres.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char != '\x1b' {
            plain.push(char);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for char in chars.by_ref() {
                    if ('@'..='~').contains(&char) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(char) = chars.next() {
                    if char == '\x07' {
                        break;
                    }
                    if char == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    plain
}

fn plan_text(plan: &Plan) -> String {
    let mut lines = vec!["Plano:".to_owned()];
    let entries = match &plan.content {
        super::PlanContent::Markdown { markdown, .. } => return format!("Plano:\n{markdown}"),
        super::PlanContent::Items { entries } => entries,
    };
    for entry in entries {
        let (mark, note) = match entry.status {
            PlanStatus::Completed => ("x", ""),
            PlanStatus::Pending => (" ", ""),
            PlanStatus::InProgress => (" ", " (em andamento)"),
            PlanStatus::Cancelled => (" ", " (cancelado)"),
        };
        lines.push(format!("- [{mark}] {}{note}", entry.content));
    }
    lines.join("\n")
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// O texto num bloco de código, com uma cerca maior que qualquer sequência de crases dentro dele.
fn fenced(info: &str, text: &str) -> String {
    let text = text.trim_end_matches('\n');
    let longest = text
        .split(|char| char != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{info}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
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
        let read_file = ExternalToolCall {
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
        };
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
}
