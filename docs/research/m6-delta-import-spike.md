# Spike do #179: importar threads do Delta

Data: 2026-12-01. Delta 0.29.1. O spike rodou com autorização do Felipe, sobre uma cópia dos dados dele.

## Como rodou

- **Delta fechado:** o app estava fechado durante todo o spike.
- **Cópia:** clones APFS (`cp -c`), sem gastar disco, de dois conjuntos:
  - os arquivos da raiz (`current-user`, `system_id`, `settings.json`, `installation_record.json`);
  - a pasta da conta (`data.sqlite`, `-wal`, `-shm`, `settings.json`).
  - O `acp/` (452 MB) e as worktrees ficaram de fora.
- **Comando:** `delta --database-dir <cópia> …`, dentro do `sandbox-exec` com o perfil abaixo.

```
(version 1)
(allow default)
(deny file-write* (subpath "<raiz real do Delta>"))
(allow file-write* (subpath "<raiz real do Delta>/installation-locks"))
(deny network-outbound (remote ip))
```

- **O lock de instalação:** o `delta-app` headless precisa abrir um arquivo em `installation-locks/` da raiz real. Sem essa liberação, ele sai com "Operation not permitted".
- **O original não mudou:** `stat` antes e depois, com o mesmo tamanho e o mesmo mtime no `data.sqlite`, no `-wal` e no `-shm`.
- **Login:** não precisa. O `auth status` falha sem rede, e a leitura local funciona mesmo assim.
- **Tempo:** a primeira chamada sobe o `delta-app` headless (`--database-dir <cópia> --no-window --stdin-lease`). As seguintes reaproveitam o app e levam cerca de 0,5 s cada. As 19 threads, com 9 chamadas por thread, saíram em menos de 2 minutos.

## O que há

| | Quantidade |
|---|---|
| Threads no `thread list` | 19, sendo 1 arquivada |
| Com conteúdo | 14 |
| Vazias (`buffer` vazio, sem mensagens) | 4 |
| Quebrada | 1 |
| Agente | 16 no motor do Delta, 2 no `claude-acp` |
| Modelo | 11 `kimi-for-coding` (provider custom), 3 `inkling-2-mini-abliterated` (LM Studio), 3 `gpt-5.6-sol` (`zed.dev`), 1 `gpt-6.1-sol` (`openai-subscribed`) |
| Com imagens | 3 (4 PNGs, 1,5 MB) |
| Com `parent` (subthread ou fork) | 10 |
| Com comentários | 1 (15 comentários) |

A thread quebrada é recusada pelo próprio Delta, em `data`, `tree` e `show`, com o erro "history … holds no deltas for timeline …": o conteúdo dela não está no disco.

## Projeções do CLI

| Comando | Resultado | Uso no importador |
|---|---|---|
| `thread list --json` | `id`, `name`, `archived`, `join_id`, `created_at_utc`, `index`, `generated_title`, `summary`, `keywords`, `intents` | inventário |
| `thread list --subagents` | falha: "subagent discovery requires DELTA_CURRENT_THREAD_ID" | não usar |
| `thread tree <id> --json` | `root_id` e, por thread, `parent_id`, `kind` (`plain` e outros), `archived` e `agent_spawned` | forks e subagentes |
| `thread data <id> --json` | o `ThreadData` inteiro, com as âncoras já resolvidas em `$resolved_offset` sobre o `buffer` | **fonte de verdade** |
| `thread request <id> --json` | as mensagens que vão ao modelo (até 1,4 MB) | conferência |
| `thread show --format full` | `buffer`, `messages` (número, papel, bytes e `created_at_utc`), `transcript_sections`, `comments` e `participant_names` | horários e comentários |
| `thread show --format messages` | responde "0 messages" em 17 das 18 threads, mesmo nas que têm mensagens | não usar |
| `thread show --format highlights` | exige `--current` | não dá para usar de fora; o `data.highlights` existe, vazio nestas threads |
| `thread show --format comments` | funciona | comentários |

**Teto do IPC:** o maior `data` (11,8 MB) passou inteiro. O teto é maior que isso. O valor exato não foi achado.

## Formato do `thread data`

**Campos de topo que interessam:**
- `buffer`: o transcript inteiro, como texto.
- `messages`: a lista de segmentos, em que cada `key` é uma âncora com `$resolved_offset` no `buffer`.
- `assistant_message_boundaries`.
- `token_usage`, com input, output e cache.
- `model`, com `provider` e `model`.
- `thinking_enabled`, `thinking_effort` e `thinking_settings_by_model`.
- `search_summary`, com título gerado, resumo, keywords e intents.
- `turn_summaries`.
- `parent`, com `thread_id`, `inherited_transcript_end`, `kind` e `agent_spawned`.
- `image_blobs`.
- `comment_set` e `comment_deliveries`.
- `highlights` e `user_message_bookmarks`.
- `attached_subagents` e `completed_subagent_responses`.
- `harness_selection` (`Delta` ou `Acp{agent_id}`).
- `external_records` e `redactions`.

**Variantes de `messages[].value`, contadas nas 18 threads:**

| Variante | Quantidade | Campos |
|---|---|---|
| `ToolUse` | 514 | `id`, `name`, `input` (JSON em texto), `output` (texto inteiro; o maior teve 64 KB; 20 têm marca de corte ou `out_…`), `status` (`Succeeded`, `Failed` ou `Canceled`), `thought_signature`, `state` (`ExternalToolCallStateStub` no ACP) |
| `Thinking` | 247 | faixa no `buffer` (`content_end`, `range_end`, `title_end`), `signature` e `legacy_signature` |
| `AssistantTurn` | 79 | `created_at`, `completed_at`, `agent_actor_id`, `identity`, `agent_plans`, `request_context` |
| `User` | 58 | `author_name`, `created_at`, `enclosure`, `routed_submission` |
| `AgentMessage` | 11 | mensagens entre agentes (`kind`: `Completion` ou `Direct`), com `sender_thread_id` e `sender_title` |
| `SessionMessage` | 8 | `direction` (`Sent` ou `Received`), `peer_thread_id` |
| `ExternalEdits` | 7 | — |
| `Notice` | 5 | — |
| `InteractiveShell` | 4 | — |
| `HarnessNotice` | 3 | — |
| `ComposerDraft` | 2 | — |
| `WorktreesUpdated` | 1 | — |

**Imagens:** o `image_blobs` traz só `delta-img://<uuid>` → `oid`. Os bytes ficam na tabela `local_history_blobs(history_key, oid, contents, pending_upload)` do `data.sqlite`, com o `oid` em hex, e são PNGs inteiros. A leitura tem de passar pelo WAL: o `immutable=1` ignora o WAL e não acha a tabela atualizada.

## Conclusões

1. **O caminho do CLI funciona:** `thread data` + `thread tree` + `thread show --format full|comments` trazem tudo, menos os bytes das imagens. Não é preciso decodificar o CRDT, porque o CLI já resolve as âncoras.
2. **Imagens:** precisam de uma leitura direta de uma tabela simples da cópia do banco, em modo somente leitura.
3. **Isolamento:** a cópia e o sandbox, como acima, garantem que o Delta não escreve nos dados do Felipe nem sincroniza com o servidor.
4. **Estimativa revista:** de 24 a 32 h, contra as 30 a 42 h do ticket, porque o mapeamento sai das âncoras resolvidas.
