//! O Delta falso dos testes da importação (#191): as saídas do CLI montadas a partir dos retratos
//! de `docs/research/delta-shapes/`, um CLI em memória, um executável que as imprime e uma pasta
//! de dados com a forma da do Delta. Nada aqui lê o Delta real nem os dados da pessoa.
//!
//! O CLI do Trama inclui este arquivo pelo caminho, para o mesmo Delta falso.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};
use trama_runtime::delta_import::{CliOutput, DeltaCli, DeltaImportError};

/// O erro do Delta para a thread cujo conteúdo não está no disco, como o spike o viu.
pub const UNLOADABLE: &str = "Error: history 0f3a9c holds no deltas for timeline 7b2c41";
/// O erro de IPC da thread que o `show` não lê.
pub const IPC_FAILURE: &str = "Error: IPC connection reset by delta-app";

/// Uma âncora resolvida sobre o `buffer`, com a forma do `key` dos segmentos.
pub fn anchor(offset: u64, bias: &str) -> Value {
    json!({
        "$variant": "Local",
        "$value": {
            "buffer_id": {"$variant": "History", "$value": {"$variant": "Main", "$value": "b0"}},
            "fragment_id": {
                "insertion_id": {
                    "delta_id": {"timestamp": 7, "actor_id": {"$variant": "User", "$value": "a1"}},
                    "is_base": false
                },
                "offset": offset
            },
            "bias": {"$variant": bias}
        },
        "$resolved_offset": offset
    })
}

/// Um segmento de `messages[]` do `thread data`.
pub fn segment(offset: u64, variant: &str, value: Value) -> Value {
    json!({"key": anchor(offset, "Left"), "value": {"$variant": variant, "$value": value}})
}

pub fn user(offset: u64, created_at: i64) -> Value {
    segment(
        offset,
        "User",
        json!({
            "author_uuid": {"$variant": "User", "$value": "u1"},
            "author_name": "Pessoa",
            "llm_token_voucher": null,
            "owns_preceding_separator": false,
            "enclosure": {"storage_start": anchor(offset, "Left"), "content_end": anchor(offset + 5, "Right")},
            "submitted_assistant_turn": anchor(offset + 6, "Left"),
            "routed_submission": null,
            "created_at": created_at
        }),
    )
}

pub fn assistant_turn(offset: u64) -> Value {
    segment(
        offset,
        "AssistantTurn",
        json!({
            "agent_actor_id": {"$variant": "Actor", "$value": "ag1"},
            "automatic_request": null,
            "identity": null,
            "created_at": 1_764_000_000_000_i64,
            "request_context": null,
            "continuation_of": null,
            "unsettled_file_changes": null,
            "completed_at": 1_764_000_009_000_i64,
            "agent_notices": [],
            "agent_plans": [],
            "prompt_updates": null
        }),
    )
}

pub fn thinking(offset: u64) -> Value {
    segment(
        offset,
        "Thinking",
        json!({
            "content_end": anchor(offset + 20, "Right"),
            "range_end": anchor(offset + 21, "Right"),
            "legacy_signature": "",
            "status": {"$variant": "Complete"},
            "title_end": anchor(offset + 8, "Right"),
            "signature": "sig-1",
            "action_group_title_range": null
        }),
    )
}

pub fn tool_use(offset: u64, status: &str, state: Value) -> Value {
    segment(
        offset,
        "ToolUse",
        json!({
            "id": "call-1",
            "name": "read_file",
            "input": "{\"path\":\"src/main.rs\"}",
            "layout": null,
            "status": {"$variant": status},
            "thought_signature": null,
            "state": state,
            "executed_by": {"$variant": "Actor", "$value": "ag1"},
            "output": "fn main() {}",
            "invalid_json_diagnostic": null,
            "input_status": {"$variant": "Complete"}
        }),
    )
}

/// Uma âncora num fragmento próprio do CRDT, com a forma do `key` dos segmentos: o fragmento não
/// muda quando o texto antes dela muda, e o deslocamento resolvido muda.
pub fn placed(fragment: u64, offset: usize) -> Value {
    json!({
        "$variant": "Local",
        "$value": {
            "buffer_id": {"$variant": "History", "$value": {"$variant": "Main", "$value": "b0"}},
            "fragment_id": {
                "insertion_id": {
                    "delta_id": {"timestamp": fragment, "actor_id": {"$variant": "User", "$value": "a1"}},
                    "is_base": false
                },
                "offset": 0
            },
            "bias": {"$variant": "Left"}
        },
        "$resolved_offset": offset
    })
}

/// O transcript de uma thread montado como o Delta monta o `buffer` (spike do #192): os blocos
/// separados por `"\n\n"`, a mensagem da pessoa num `enclosure`, o thinking com o rótulo
/// `"Thinking\n"` antes do conteúdo e a tool só com o espaço que ela reserva.
#[derive(Debug, Default)]
pub struct Transcript {
    pub buffer: String,
    pub segments: Vec<Value>,
    fragments: u64,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uma âncora nova no fim do `buffer`.
    fn anchor(&mut self) -> Value {
        self.fragments += 1;
        placed(self.fragments, self.buffer.len())
    }

    fn segment(&mut self, key: Value, variant: &str, value: Value) -> &mut Self {
        self.segments
            .push(json!({"key": key, "value": {"$variant": variant, "$value": value}}));
        self
    }

    /// As faixas que uma tool ou um aviso reserva: só espaço.
    fn layout(&mut self) -> Value {
        let start = self.anchor();
        self.buffer.push_str("\n\n\n");
        let end = self.anchor();
        json!({"range": {"start": start, "end": end}, "meta_range": null, "result_range": null})
    }

    pub fn user(&mut self, text: &str, created_at: i64) -> &mut Self {
        let storage_start = self.anchor();
        self.buffer
            .push_str(if self.buffer.is_empty() { "\n" } else { "\n\n" });
        let key = self.anchor();
        self.buffer.push_str(text);
        let content_end = self.anchor();
        self.buffer.push('\n');
        self.segment(
            key,
            "User",
            json!({
                "author_uuid": {"$variant": "User", "$value": "u1"},
                "author_name": "Pessoa",
                "llm_token_voucher": null,
                "owns_preceding_separator": false,
                "enclosure": {"storage_start": storage_start, "content_end": content_end},
                "routed_submission": null,
                "created_at": created_at
            }),
        )
    }

    /// O começo de um turno do agente, que termina em `completed_at` quando há.
    pub fn turn(&mut self, created_at: i64, completed_at: Option<i64>, actor: &str) -> &mut Self {
        let key = self.anchor();
        self.segment(
            key,
            "AssistantTurn",
            json!({
                "agent_actor_id": {"$variant": "Actor", "$value": actor},
                "automatic_request": null,
                "identity": null,
                "created_at": created_at,
                "request_context": null,
                "continuation_of": null,
                "unsettled_file_changes": null,
                "completed_at": completed_at,
                "agent_notices": [],
                "agent_plans": [],
                "prompt_updates": null
            }),
        )
    }

    /// O texto do agente, que não tem segmento próprio.
    pub fn prose(&mut self, text: &str) -> &mut Self {
        self.buffer.push_str("\n\n");
        self.buffer.push_str(text);
        self
    }

    pub fn thinking(&mut self, text: &str) -> &mut Self {
        let key = self.anchor();
        self.buffer.push_str("\n\nThinking\n");
        let title_end = self.anchor();
        self.buffer.push_str(text);
        let content_end = self.anchor();
        self.buffer.push('\n');
        let range_end = self.anchor();
        self.segment(
            key,
            "Thinking",
            json!({
                "content_end": content_end,
                "range_end": range_end,
                "legacy_signature": "",
                "status": {"$variant": "Complete"},
                "title_end": title_end,
                "signature": null,
                "action_group_title_range": null
            }),
        )
    }

    pub fn tool(&mut self, id: &str, input: &str, output: &str, status: &str) -> &mut Self {
        let key = self.anchor();
        let layout = self.layout();
        self.segment(
            key,
            "ToolUse",
            json!({
                "id": id,
                "name": "read_file",
                "input": input,
                "layout": layout,
                "status": {"$variant": status},
                "thought_signature": null,
                "state": null,
                "executed_by": {"$variant": "Actor", "$value": "ag1"},
                "output": output,
                "invalid_json_diagnostic": null,
                "input_status": {"$variant": "Complete"}
            }),
        )
    }

    /// Uma tool call de um agente ACP, com o `state` (`ExternalToolCallStateStub`) do retrato
    /// `ToolUse` de `docs/research/delta-shapes/message-variants.json`: o título e o tipo que o
    /// agente deu, o status e as seções.
    pub fn acp_tool(&mut self, id: &str, title: &str, kind: &str, output: &str) -> &mut Self {
        let key = self.anchor();
        let layout = self.layout();
        self.segment(
            key,
            "ToolUse",
            json!({
                "id": id,
                "name": "Read",
                "input": "{\"file_path\":\"src/main.rs\"}",
                "layout": layout,
                "status": {"$variant": "Succeeded"},
                "thought_signature": null,
                "state": {
                    "$type": "ExternalToolCallStateStub",
                    "$value": {
                        "name": title,
                        "kind": {"$variant": kind},
                        "status": {"$variant": "Completed"},
                        "sections": [{"$variant": "Content", "$value": {"text": output}}],
                        "locations": [],
                        "terminals": [],
                        "outlives_turn": false,
                        "background": {"$variant": "Foreground"},
                        "stop_requested": false
                    }
                },
                "executed_by": {"$variant": "Actor", "$value": "ag-acp"},
                "output": output,
                "invalid_json_diagnostic": null,
                "input_status": {"$variant": "Complete"}
            }),
        )
    }

    /// Uma tool call com o nome dado, como a `spawn_subthread` com que a mãe abre um subagente.
    pub fn named_tool(&mut self, id: &str, name: &str, input: &str, output: &str) -> &mut Self {
        let key = self.anchor();
        let layout = self.layout();
        self.segment(
            key,
            "ToolUse",
            json!({
                "id": id,
                "name": name,
                "input": input,
                "layout": layout,
                "status": {"$variant": "Succeeded"},
                "thought_signature": null,
                "state": null,
                "executed_by": {"$variant": "Actor", "$value": "ag1"},
                "output": output,
                "invalid_json_diagnostic": null,
                "input_status": {"$variant": "Complete"}
            }),
        )
    }

    /// Uma mensagem entre agentes com o retrato `AgentMessage` de
    /// `docs/research/delta-shapes/message-variants.json`: o texto fica na faixa do segmento, e o
    /// `kind` traz o tipo e o status.
    pub fn agent_message(
        &mut self,
        kind: &Value,
        sender: &Value,
        title: &str,
        text: &str,
    ) -> &mut Self {
        let key = self.anchor();
        let start = self.anchor();
        self.buffer.push_str("\n\n");
        self.buffer.push_str(text);
        let end = self.anchor();
        self.segment(
            key,
            "AgentMessage",
            json!({
                "layout": {"range": {"start": start, "end": end}, "meta_range": null},
                "message_id": "m1",
                "compatibility_author": {"$variant": "Agent"},
                "kind": kind,
                "sender_title": title,
                "sender_thread_id": sender,
                "failure_reason": null,
                "sender_actor_id": {"$variant": "Actor", "$value": "ag9"},
                "recipient_user_id": "u1"
            }),
        )
    }

    /// O deslocamento do fim do `buffer`, como uma âncora resolvida.
    pub fn end_anchor(&mut self) -> Value {
        self.anchor()
    }

    /// Um segmento de uma variante que o import ainda não traz, com o texto dentro da faixa dele.
    pub fn unsupported(&mut self, variant: &str, text: &str) -> &mut Self {
        let key = self.anchor();
        let start = self.anchor();
        self.buffer.push_str("\n\n");
        self.buffer.push_str(text);
        let end = self.anchor();
        self.segment(
            key,
            variant,
            json!({"layout": {"range": {"start": start, "end": end}}}),
        )
    }

    /// O `thread data` deste transcript, com os campos de `extra` por cima.
    pub fn data(&self, extra: &Value) -> Value {
        thread_data(&self.buffer, &self.segments, extra)
    }
}

/// Os campos do `thread data` de uma thread do agente ACP `agent_id`: o `harness_selection` e o
/// ator com a identidade do agente, com o modelo da sessão dele quando há um.
pub fn acp_fields(agent_id: &str, model: Option<&str>) -> Value {
    json!({
        "harness_selection": {"$variant": "Acp", "$value": {"agent_id": agent_id}},
        "model": {"provider": "custom-kimi", "model": "kimi-for-coding"},
        "agent_actors": [{
            "key": {"$variant": "Actor", "$value": "ag-acp"},
            "value": {
                "model_id": null,
                "model": {"provider": "custom-kimi", "model": "kimi-for-coding"},
                "identity": {"$variant": "Acp", "$value": {
                    "agent_id": agent_id, "name": "Agente", "version": null,
                    "model": model, "icon_url": null
                }}
            }
        }]
    })
}

/// Um id de thread como o `thread list` do Delta o mostra (`<ThreadId as Display>::fmt`): o
/// `MessagePack` de `[history_id, [timestamp, actor]]` em base64, e a referência estruturada que o
/// `data` usa para a mesma thread.
pub fn delta_thread_id(history: u8, timestamp: u64) -> (String, Value) {
    use base64::Engine as _;
    let history_id = [history; 16];
    let mut bytes = vec![0x92, 0xc4, 0x10];
    bytes.extend(history_id);
    bytes.extend([0x92, 0xcf]);
    bytes.extend(timestamp.to_be_bytes());
    bytes.extend([0x92, 0x01, 0xc4, 0x10]);
    bytes.extend([0xa1; 16]);
    let hex = format!("{history:02x}").repeat(16);
    (
        base64::engine::general_purpose::STANDARD.encode(bytes),
        json!({
            "history_id": hex,
            "timeline_id": {"timestamp": timestamp, "actor_id": {"$variant": "Uuid", "$value": "a1".repeat(16)}}
        }),
    )
}

/// O `thread data` de uma thread com conteúdo, com os campos dos retratos que o import não lê.
pub fn thread_data(buffer: &str, messages: &[Value], extra: &Value) -> Value {
    let mut data = json!({
        "buffer": buffer,
        "messages": messages,
        "legacy_worktrees": [],
        "token_usage": {
            "input_tokens": 120, "output_tokens": 30,
            "cache_creation_input_tokens": 0, "cache_read_input_tokens": 10, "coverage": null
        },
        "name": "Thread",
        "model_id": null,
        "images": [],
        "thinking_enabled": true,
        "agent_actors": [],
        "error_message": null,
        "thinking_effort": null,
        "reasoning_details": [],
        "assistant_message_boundaries": [{"key": anchor(3, "Left"), "value": null}],
        "search_summary": null,
        "model": null,
        "thinking_settings_by_model": [],
        "segment_worktree_versions": [],
        "comment_set": {"buffer": "", "comments": [], "in_progress": []},
        "comment_deliveries": [],
        "redactions": [],
        "skills": [],
        "attached_subagents": {
            "timeline_entries": [], "pending_completion_merges": [], "pending_agent_message_ids": []
        },
        "welcome_tutorial_stage": null,
        "turn_summaries": []
    });
    if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
        data.extend(extra.clone());
    }
    data
}

/// O `thread show --format full` de uma thread.
pub fn show_full(id: &str, name: &str, messages: usize, comments: usize) -> Value {
    let messages: Vec<Value> = (0..messages)
        .map(|number| {
            json!({
                "number": number + 1,
                "role": if number % 2 == 0 { "user" } else { "assistant" },
                "start_byte": number * 10,
                "end_byte": number * 10 + 9,
                "created_at_utc": "2026-11-30T12:00:00.000Z"
            })
        })
        .collect();
    let comments: Vec<Value> = (0..comments)
        .map(|index| json!({"message": index + 1, "comments": "Pessoa: revise isto"}))
        .collect();
    json!([{
        "id": id,
        "name": name,
        "buffer": "texto",
        "transcript_sections": [{"start_byte": 0, "end_byte": 9, "label": "User"}],
        "messages": messages,
        "generated_title": null,
        "summary": null,
        "comments": comments,
        "participant_names": ["Pessoa"]
    }])
}

/// O `thread tree <id> --json` com as filhas dadas: `(id, kind, agent_spawned)`.
pub fn tree(root: &str, children: &[(&str, &str, bool)]) -> Value {
    let threads: Vec<Value> = children
        .iter()
        .map(|(id, kind, spawned)| {
            json!({
                "id": id, "parent_id": root, "name": format!("Filha {id}"), "kind": kind,
                "archived": false, "agent_spawned": spawned, "current": false
            })
        })
        .collect();
    json!({
        "root_id": root, "root_name": "Raiz", "current_id": null,
        "threads": threads, "next_cursor": null
    })
}

/// Uma thread do `thread list --json`.
pub fn listed(id: &str, name: &str, archived: bool) -> Value {
    json!({
        "id": id, "name": name, "archived": archived, "join_id": null,
        "created_at_utc": "2026-11-30T12:00:00Z", "index": 0,
        "generated_title": null, "summary": null, "keywords": [], "intents": []
    })
}

/// As respostas do CLI do Delta falso, pelo comando depois de `--database-dir <cópia>`.
///
/// São seis threads: `th-root`, no motor do Delta, com imagens e um
/// comentário, mãe de `th-child`, um subagente no `claude-acp`, e de `th-fork`, um fork arquivado;
/// `th-empty`, vazia; `th-broken`, que o Delta não carrega; e `th-odd`, cujo `show` falha.
pub fn responses() -> BTreeMap<String, CliOutput> {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let mut responses = BTreeMap::new();
    let mut put = |args: &str, output: CliOutput| {
        responses.insert(args.to_owned(), output);
    };
    put(
        "thread list --json",
        ok(json!([
            listed("th-root", "Raiz", false),
            listed("th-child", "", false),
            listed("th-fork", "Fork", true),
            listed("th-empty", "Vazia", false),
            listed("th-broken", "Quebrada", false),
            listed("th-odd", "Estranha", false)
        ])),
    );
    root_thread(&mut put);
    child_thread(&mut put);
    fork_thread(&mut put);
    put(
        "thread data th-empty --json",
        ok(thread_data("", &[], &json!({}))),
    );
    put(
        "thread data th-broken --json",
        CliOutput::Failure(UNLOADABLE.to_owned()),
    );
    put(
        "thread data th-odd --json",
        ok(thread_data("Oi", &[user(0, 1)], &json!({}))),
    );
    put(
        "thread show th-odd --format full",
        CliOutput::Failure(IPC_FAILURE.to_owned()),
    );
    responses
}

fn root_thread(put: &mut impl FnMut(&str, CliOutput)) {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let extra = json!({
        "model": {"provider": "custom-kimi", "model": "kimi-for-coding"},
        "image_blobs": [
            {"key": "delta-img://1", "value": "0a1b"},
            {"key": "delta-img://2", "value": "2c3d"}
        ],
        "a_field_from_a_newer_delta": {"anything": [1, 2, 3]},
        "parent": null
    });
    let messages = [
        user(0, 1_764_000_000_000),
        assistant_turn(6),
        thinking(7),
        tool_use(30, "Succeeded", Value::Null),
    ];
    put(
        "thread data th-root --json",
        ok(thread_data("Oi\nResposta e uma tool", &messages, &extra)),
    );
    put(
        "thread show th-root --format full",
        ok(show_full("th-root", "Raiz", 2, 1)),
    );
    put(
        "thread show th-root --format comments",
        // O Delta real imprime texto, não JSON.
        CliOutput::Success("Pessoa: revise isto\n".to_owned()),
    );
    put(
        "thread tree th-root --json",
        ok(tree(
            "th-root",
            &[("th-child", "plain", true), ("th-fork", "fork", false)],
        )),
    );
}

fn child_thread(put: &mut impl FnMut(&str, CliOutput)) {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let extra = json!({
        "agent_actors": [{
            "key": {"$variant": "Actor", "$value": "ag2"},
            "value": {
                "model_id": null,
                "model": null,
                "identity": {"$variant": "Acp", "$value": {
                    "agent_id": "claude-acp", "name": "Claude Agent",
                    "version": null, "model": null, "icon_url": null
                }}
            }
        }]
    });
    let state = json!({"$type": "ExternalToolCallStateStub", "$value": {"name": "Read"}});
    let messages = [
        user(0, 1_764_000_100_000),
        assistant_turn(6),
        tool_use(9, "Failed", state),
    ];
    put(
        "thread data th-child --json",
        ok(thread_data("Faça\nFeito", &messages, &extra)),
    );
    put(
        "thread show th-child --format full",
        ok(show_full("th-child", "", 2, 0)),
    );
    put("thread tree th-child --json", ok(tree("th-child", &[])));
}

fn fork_thread(put: &mut impl FnMut(&str, CliOutput)) {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let extra = json!({
        "harness_selection": "Delta",
        "parent": {
            "thread_id": "th-root",
            "inherited_transcript_end": 3,
            "kind": {"$variant": "Fork"},
            "agent_spawned": false
        }
    });
    put(
        "thread data th-fork --json",
        ok(thread_data("Oi", &[user(0, 1_764_000_200_000)], &extra)),
    );
    put(
        "thread show th-fork --format full",
        ok(show_full("th-fork", "Fork", 1, 0)),
    );
    put("thread tree th-fork --json", ok(tree("th-fork", &[])));
}

/// O CLI do Delta em memória, que responde pelas [`responses`] e guarda as chamadas.
pub struct FakeCli {
    pub responses: BTreeMap<String, CliOutput>,
    pub calls: RefCell<Vec<String>>,
}

impl FakeCli {
    pub const fn new(responses: BTreeMap<String, CliOutput>) -> Self {
        Self {
            responses,
            calls: RefCell::new(Vec::new()),
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl DeltaCli for FakeCli {
    fn run(&self, args: &[&str]) -> Result<CliOutput, DeltaImportError> {
        let command = args.join(" ");
        self.calls.borrow_mut().push(command.clone());
        Ok(self
            .responses
            .get(&command)
            .cloned()
            .unwrap_or_else(|| CliOutput::Failure(format!("comando inesperado: {command}"))))
    }
}

/// Uma pasta de dados com a forma da do Delta: os arquivos da raiz, a conta de `current-user`,
/// outra conta, o `acp/`, as worktrees e o `installation-locks/`.
pub fn data_root(dir: &Path) -> PathBuf {
    let root = dir.join("delta");
    let account = root.join("user_abc");
    for folder in [
        account.join("worktrees").join("w1"),
        root.join("user_other"),
        root.join("acp").join("claude"),
        root.join("installation-locks"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(root.join("current-user"), "user_abc\n").unwrap();
    fs::write(root.join("system_id"), "sys-1").unwrap();
    fs::write(root.join("settings.json"), "{}").unwrap();
    fs::write(root.join("installation_record.json"), "{\"v\":1}").unwrap();
    fs::write(account.join("data.sqlite"), "banco").unwrap();
    fs::write(account.join("data.sqlite-wal"), "wal").unwrap();
    fs::write(account.join("data.sqlite-shm"), "shm").unwrap();
    fs::write(account.join("settings.json"), "{\"conta\":true}").unwrap();
    fs::write(account.join("worktrees").join("w1").join("a.rs"), "x").unwrap();
    fs::write(root.join("user_other").join("data.sqlite"), "outro").unwrap();
    fs::write(root.join("acp").join("claude").join("log"), "acp").unwrap();
    root
}

/// O tamanho e o mtime de cada arquivo abaixo de `root`, fora o `installation-locks/`.
pub fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.ends_with("installation-locks") {
                continue;
            }
            let metadata = fs::metadata(&path).unwrap();
            if metadata.is_dir() {
                pending.push(path.clone());
            }
            files.insert(path, (metadata.len(), metadata.modified().unwrap()));
        }
    }
    files
}

/// O executável do Delta falso: imprime as [`responses`] pelo comando e tenta escrever na pasta
/// de dados real, para o teste ver o que o sandbox deixa.
pub struct FakeDelta {
    pub executable: PathBuf,
    /// Uma linha por chamada, com os argumentos.
    pub log: PathBuf,
    /// `escreveu` quando a escrita na raiz real passou; `lock` quando a do lock passou.
    pub probe: PathBuf,
}

impl FakeDelta {
    /// Grava o executável em `dir`, com as respostas dadas, protegendo `real_root`.
    pub fn new(dir: &Path, real_root: &Path, responses: &BTreeMap<String, CliOutput>) -> Self {
        let fixtures = dir.join("fixtures");
        fs::create_dir_all(&fixtures).unwrap();
        for (args, output) in responses {
            let name = args.replace(' ', "_");
            match output {
                CliOutput::Success(out) => fs::write(fixtures.join(format!("{name}.out")), out),
                CliOutput::Failure(err) => fs::write(fixtures.join(format!("{name}.err")), err),
            }
            .unwrap();
        }
        let log = dir.join("delta.log");
        let probe = dir.join("probe.log");
        let real = real_root.canonicalize().unwrap();
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{log}'
[ "$1" = "--database-dir" ] || {{ echo "sem --database-dir" >&2; exit 64; }}
copy="$2"
shift 2
[ -f "$copy/current-user" ] || {{ echo "a cópia não tem o current-user" >&2; exit 65; }}
[ -z "$DELTA_CURRENT_THREAD_ID" ] || {{ echo "thread do ambiente" >&2; exit 66; }}
if touch '{real}/escrito-pelo-delta' 2>/dev/null; then echo escreveu >> '{probe}'; fi
if touch '{real}/installation-locks/lock' 2>/dev/null; then echo lock >> '{probe}'; fi
name=$(printf '%s' "$*" | tr ' ' '_')
if [ -f '{fixtures}/'"$name"'.err' ]; then cat '{fixtures}/'"$name"'.err' >&2; exit 1; fi
if [ -f '{fixtures}/'"$name"'.out' ]; then cat '{fixtures}/'"$name"'.out'; exit 0; fi
echo "comando inesperado: $*" >&2
exit 2
"#,
            log = log.display(),
            probe = probe.display(),
            real = real.display(),
            fixtures = fixtures.display(),
        );
        let executable = dir.join("delta");
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            executable,
            log,
            probe,
        }
    }

    /// As chamadas, uma por linha, com os argumentos.
    pub fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// O que o executável conseguiu escrever na pasta de dados real.
    pub fn probes(&self) -> Vec<String> {
        fs::read_to_string(&self.probe)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}
