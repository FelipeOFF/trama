# Importar o histórico de threads do Delta para o Trama — viabilidade

Data: 2026-11-28. Pesquisa só de leitura. Nada foi executado do Delta, e o `data.sqlite` real não foi aberto.

## Fontes e convenções

- **Bundle instalado:** `/Applications/Delta.app`, CLI **0.29.1** (commit `83ebc7b4…`). Inspecionado com `ls`, `otool -L` e `strings` sobre `Contents/MacOS/delta` e `delta-app`.
- **Dumps de strings:** ficaram no scratchpad da sessão, `delta-cli-strings.txt` e `delta-app-strings.txt`. Abaixo, `cli:"…"` e `app:"…"` citam essas strings.
- **Defasagem do corpus:** o decompilado e os docs de `~/Projects/delta/` são da **0.26.1**, com o nome trocado por `trama` (`tramadb`, `trama_app`, `history_trama_*`). No binário atual os nomes são `deltadb`, `delta_app` e `history_delta_values` (`app:"ALTER TABLE history_delta_values ADD COLUMN value_len"`). Todo detalhe interno tem essa defasagem de 3 versões.
- **Certeza:** [F] é fato visto em string ou código. [I] é inferência.

---

## 1. CLI de exportação

**Onde fica o CLI e como ele roda**
- O binário vem no bundle: `Contents/MacOS/delta` (21,7 MB). Hoje ele não está no PATH (`command -v delta` não achou nada).
- "Install CLI…" cria um link em `/usr/local/bin/delta` (`app:"Installed delta at … check that /usr/local/bin is on your PATH"`). [F]
- O CLI é um cliente IPC do app. Se o app estiver aberto, ele fala com o app. Se não estiver, sobe um `delta-app` privado e headless (`cli:"delta: starting delta-app to serve CLI request"`; `m4-reference-runtime.md` §1: `--no-window --private-ipc --stdin-lease`). [F]
- Com o app aberto em outro banco, o comando falha (`app:"Delta has … open, not …; switch databases in Delta and retry"`). [F]
- `--database-dir <DIR>` ou `DELTA_CLI_DATABASE_DIR` escolhem o diretório de dados. [F]
- **Login:** o diretório de dados é por conta (`delta/<user_…>/`), e `auth status` diz se a conta "can use this data directory". Existem os erros `AuthenticationRequired`, `NoActiveDatabase` e `WrongAccount`. Ler threads locais provavelmente exige a conta logada no app, ao menos com credencial salva. [I, média]
- **Tamanho:** as respostas têm teto (`app:"the CLI result exceeds the …-byte result limit"`, `IpcCommandError::ResultTooLarge{maximum_bytes}`). O valor numérico não aparece nas strings. [F]

**Subcomandos de leitura (flags tiradas das strings do clap)**

| Comando | O que imprime | Flags |
|---|---|---|
| `thread list [--subagents] [--cursor N]` | threads persistidas com o metadado de busca em cache: `thread_id`, `title`, `search_summary`, `url`, `visibility`, `worktrees`… | `--json` |
| `thread search --local -n all [QUERY]` | sem palavras, lista todas as threads do workspace, das mais novas para as mais antigas; `body:` busca no transcript | `--local`, `-n all`, `--subagents`, `--similar-to` |
| `thread tree [THREAD] [--cursor]` | a árvore (pai, subthreads, forks) sem carregar os descendentes | |
| `thread show THREAD… --format F` | "selected thread transcript fields as JSON" | `--format full\|summarize\|messages\|highlights\|comments`; `--messages FIRST-LAST` (de 1 a 20 mensagens, só com `messages`); `--current` (só `highlights` no terminal) |
| `thread request THREAD` | "model request messages as JSON": o request que o modelo vê | `--stub PATH` ("Read the thread from this stub file instead") [I: o `--stub` é do `request` ou do `data`] |
| `thread data THREAD` | "replicated data tree as JSON": o `ThreadData` inteiro | — |
| `thread inspect THREAD` | estado de sync local, sem sincronizar | — |
| `thread watch THREAD` | JSONL só de leitura | `--participate NAME` (exige `--source`/`--external-id`) |
| `db stats/node/root/attribute --database FILE` | decodifica nós e roots "using the registered schemas" | só com `--debug` na ajuda |

**O que cada formato do `show` traz** (texto da tool `delta_thread` nas strings do app) [F]
- **Timestamps:** "`show` includes user and assistant message timestamps in UTC."
- **`full`:** "exact visible content, tool blocks, comments, or participant names". Lista os comentários depois do transcript.
- **`messages`:** "visible transcript content, stored tool-call inputs, status, and model-facing outputs, and the comments a user message sent in its `comments` field".
  - Os números das mensagens são posições, não ids duráveis.
  - "The stored output for a tool may be only one bounded page". A saída completa fica só no cache local (`out_…`).
- **`summarize`:** o resumo em cache.
- **`comments`:** cadeias de comentários com autor, alvo e se foram enviados.

**`watch`:** o vocabulário de eventos aparece em `app:"ready item.append text remove turn_id producer.turn users child child.remove comment comment.remove … turn_sequence min max"`. O contrato de saída tem versão min 8 e max 12 (`contract.txt`, 0.26.1). Itens, turnos, filhos e comentários saem como eventos incrementais. [F para os nomes, I para a forma]

**Thinking e anexos no export**
- O `show` não diz se traz o thinking. O `ThreadData` guarda `thought_signature`, `reasoning_details` e `thinking_settings_by_model` (strings do app). O lugar mais provável para achar o thinking é `thread data` ou `thread request`. [I]
- **Imagens:** ficam em `image_blobs` no `ThreadData`. **Anexos de texto:** `attachment://<uuid>`. Não há flag de export para eles. [F para os campos]
- **Subagentes:** são threads próprias (`list --subagents`, `show child-id`). **Forks:** `thread tree`. [F]

---

## 2. Ler direto do `data.sqlite`

**Caminho até o transcript** (`tramadb-schema.sql`, `TRAMADB.md`, `tramadb-stats.json`)
1. `app_threads(id, workspace_id, history_id, thread_data_version, name, archived, created_at, last_prompted_at, join_id, local_content_state, local_content_evict_after, stub BLOB, state BLOB)`.
2. `histories(history_key, history_uuid = history_id, run_format, head_version, epoch_count, …)`.
3. `history_timelines(history_key, timeline_actor, timeline_timestamp, version, fork_metadata, remote_origin, ancestors…)`. Uma thread pode ter vários timelines (forks e rewinds); é preciso escolher o da cabeça.
4. As operações ficam em `history_delta_nodes` e `history_delta_values`. Os values vêm em packs (`history_delta_value_packs`) **comprimidos com lz4** (`app:"lz4 decompression failed"`, crate `lz4_flex`), com `schema_version` por value.
5. O estado materializado fica em `nodes(type, data, chunk_count)` + `node_overflow_chunks` + `roots`. Os tipos são `Rope.BTreeNode`, `BufferFragment.*`, `MapInner/Registers/Maps.CowHashMapNode` etc.
6. Os nós são estruturas CoW (B-tree e HAMT) serializadas em **MessagePack** (`rmp`/`rmpv`) dentro de um envelope `Versioned` com `versioned_schema` por tipo.
7. **Forma do transcript:** é um rope de texto. As mensagens e os segmentos são *ranges* sobre ele (`title_range`, `meta_range`, `result_range`, `assistant_message_boundaries`). O texto vem por fragmentos endereçados por `(fragment_id, insertion_id, offset)`.
   - O `ThreadData` tem dezenas de campos numerados: `acp`=68, `external_records`=80, `controller`=83, e ainda `redactions`, `comment_set`, `image_blobs`, `token_usage`, `attached_subagents` etc.

**Existe código que monta o transcript?** Sim, no decompilado [F]:
- `thread::item_projector::ItemProjector` projeta os itens, inclusive os gravados (`reindex_recorded`).
- `thread::request_messages` (`AgentMessage::from_thread_messages`, `CollectedBlock`, `ContentBlock`) monta o request.
- `thread::external::projection::project_update` converte `ExternalRecord` em `MessageSegment`.
- `deltadb::client::map::*` e `Versioned::decode_versioned_bytes` decodificam.

Mas é pseudocódigo C de uma pilha inteira de banco CRDT. Não é uma função "dump transcript".

**Dependência de versão**
- O banco tem `schema_version` 71 em `metadata` (0.26.1). Na 0.29.1 o número é desconhecido.
- Cada value tem `schema_version` próprio. `run_format` (coluna nova em `histories`) muda a codificação das runs.
- Os snapshots evoluem sob demanda (`snapshot_evolution_*`). A própria referência recusa banco mais novo (`app:"Client database is from a newer build than this one"`, `"recorded stream schema version … is newer than supported version"`).
- O contrato 8–12 é a saída do CLI, não o formato do banco.

**Conteúdo pode não estar no disco**
- `local_content_state` e `local_content_evict_after` indicam que o conteúdo local pode ser despejado ("A thread that is not local is downloaded first"). [F]
- O banco local pode não ter o transcript de threads antigas.

**Risco: alto.**
- Seria preciso reimplementar MessagePack versionado + CoW HAMT/B-tree + rope por fragmentos + escolha de timeline + lz4 + overflow chunks, para um formato sem contrato que mudou 3 vezes desde o corpus.
- O WAL ativo exige trabalhar numa cópia consistente (`.backup` com o app fechado).
- Estimativa: 80–160 h, e o resultado quebra a cada versão.

---

## 3. Servidor

- **A conta tem um catálogo de threads replicado** (`delta_app::account_thread_catalog::AccountThreadCatalogData`, `app:"synchronizing the account thread catalog"`). [F]
- `thread sync [THREAD_IDS|stdin]` sincroniza "selected local or **account** threads". [F]
- Um seletor com share ID ou URL baixa a thread quando ela não é local ("Any of them downloads a shared thread you can access when it is not already local"). [F]
- **Threads privadas:** sobem por replicação (`upload_intent`, `has_local_work`; "the thread stays private until it is shared"). Com login, threads de outra máquina ou despejadas voltam por `sync`. [I, média]
- Os endpoints vistos são de replicação, não de export: history WebSocket, `GetHistoryRecords`, `ListHistoryRecords` e packs de arquivo.
- **Export pela web ou pelo servidor:** não achei. Não há string de "export thread" nem "download transcript"; as 19 ocorrências de "Export" são de libs. Existe um cliente web (`web_url`, `delta.dev/join/…`), mas sem export visível. [F para a ausência nas strings]

---

## 4. Formato de entrada documentado: schema-1 e Conductor

**`thread append`**
- Lê JSONL do stdin e devolve um recibo por registro. Flags: `--source`, `--external-id`, `--producer-name NAME` e `--acknowledge` (`server|local`, `m4-reference-runtime.md`). [F]
- O parse fica em `crates/thread/src/external/records.rs`.
- **Campos do envelope**, achados pelas strings `generatedTitle summary intents schemaVersion turnSequence update turnSummary threadSummary sourceVersion`, por `local_370 = "sequence"` no visitor `RecordingEnvelope::parse::Fields` e pelos comprimentos das constantes 13/8/12/6/7:

```jsonc
// registro de atualização (RecordingEnvelope::parse::Fields, 5 campos)
{"schemaVersion": 1, "sequence": 1, "turnSequence": 1,
 "update": { "sessionUpdate": "agent_message_chunk", "...": "ACP v2" }
 /* + 1 campo de 7 letras não identificado */}
// registro de resumo (SummaryFields, 3 campos)
{"schemaVersion": 1, "turnSummary" | "threadSummary":
   {"generatedTitle": "...", "summary": "...", "keywords": [], "intents": []}}
```

- **Erros:** `"unsupported recording schema N"`, `"sequence must be between 1 and …"`, `"expected sequence N, received M"`, `"unsupported ACP update …"`.
- **Numeração:** a sequência é contínua por `(destination, source, session)` em `app_recorded_streams.next_sequence`.
- **O `update` é um `SessionUpdate` do ACP v2** (24 variantes): `user_message(_chunk)`, `agent_message(_chunk)`, `agent_thought(_chunk)`, `tool_call_update`, `tool_call_content_chunk`, `terminal_update`, `terminal_output_chunk`, `plan_update`, `plan_removed`, `notice`, `compaction_update`, `compaction_summary_chunk`, `session_info_update`, `usage_update`, `available_commands_update`, `config_option_update`, `state_update`, `replay_complete`, `subagent_update`, `session_message(_chunk)`.
- **Certeza:** alta para `schemaVersion`, `sequence`, `update` e o resumo. Média para `turnSequence`. O 5º campo é desconhecido.

**`thread import conductor [--dry-run]`**
- Lê o `conductor.db` (`com.conductor.app`) com SQL fixo:
  - `sessions(id, title, agent_type, workspace_id, is_hidden, created_at)` + `workspaces` + `repos(remote_url, root_path)`;
  - `session_messages(id, role, COALESCE(content, full_message), sent_at)`;
  - `attachments(original_name, path, is_draft)`, só imagens png/jpeg/gif/webp.
- O conteúdo é mensagem do Claude SDK (`sdk_message`, `tool_use_id`, `subtype`, `result`) ou ACP (`sessionUpdate`, `toolCallId`). Ele vira `user_message`/`agent_message`/`agent_thought`/`tool_call_update` gravados.
- A importação é incremental ("adds only messages that are new since the last import"). Imprime uma linha JSON por chat e uma de totais. As threads ganham a tag "Conductor". [F]
- Serve de precedente: a própria referência importa histórico alheio gravando um stream ACP numa thread.

---

## 5. Mapeamento para o Trama

O Trama já tem um modelo de conteúdo externo calcado no ACP (`trama-core/src/external`: `ExternalEvent` → `apply` → `ExternalBlock::{Message, ToolCall, Terminal, Plan, Notice, Compaction, Subagent, SessionMessage, Session}`). Por isso o caminho mais barato é converter tudo para eventos ACP e reaproveitar o `apply`.

| Delta | Trama | Observação |
|---|---|---|
| thread (`app_threads.id`, `name`, `archived`, `created_at`, `last_prompted_at`) | `threads` (`title`, `archived`, `created_at`, `last_prompted_at`) | `checkout_id NOT NULL`: precisa de um workspace e checkout de destino |
| projeto / worktree (repositório remoto ou caminho) | `workspaces`/`checkouts`; projetos extras em `thread_attachments` | casar pelo remote ou pelo caminho; sem casamento, cair num workspace "sem projeto" (`0037_no_project_workspaces`) |
| mensagem da pessoa (texto, imagem, anexo de texto) | `Message{role: User}` + `ContentBlock::Text` / `Image` (asset) / `Attachment` | timestamp UTC do `show` → `created_at`; imagens exigem os bytes de `image_blobs` |
| resposta do agente nativo | `Message{role: Assistant}` + `Text` | — |
| thinking | `ContentBlock::Thinking(Reasoning::Anthropic{thinking, signature})` ou `Plain` | a assinatura só serve se o import for reaproveitar o contexto no mesmo provider; senão, `Plain` |
| tool call nativa (input, status, saída) | `ToolUse{id, name, input}` + `ToolResult{tool_use_id, content, is_error}` | a saída pode ser só a 1ª página (`out_…` só no cache local) |
| turno ACP ou gravado (Claude Code, Conductor) | `ContentBlock::External(...)` via `external::apply` | mapeamento quase 1:1 |
| modelo por turno | `Turn.model` (`provider_id`, `model_id`) | `ModelRef` exige o provider; inferir pelo nome quando faltar |
| tokens por turno (`token_usage`) | `turns.input/output/cache_*_tokens` | — |
| uso diário (`app_model_usage_daily`) | `request_usage` / `usage_daily` por `Purpose` | **não importar**: o Delta só tem o agregado diário, sem request. `usage_state.tracking_since` diz desde quando o Trama registra, e inventar linhas com `Purpose::Conversation` quebra esse contrato. Title, compaction etc. não têm registro por request na referência |
| subthread ou fork | `thread_forks{kind: plain\|review\|land}` | o ponto do fork (anchor) não tem coluna; o fork no Trama copia o transcript até a mensagem |
| subagente (`attached_subagents`, `app_acp_subagent_bindings`) | `thread_children{session_id}` → `ChildKind::Subagent` | `session_id` = id do subagente ou da sessão ACP |
| tags (`tag_filter`, `OwnerTag`, auto-tag) | `tags` + `thread_tags` | as 8 cores do Trama são as da referência |
| título gerado, resumo, keywords, intents | `threads.title` + `thread_metadata` (`summary`, `keywords_json`, `intents_json`) | `ThreadSearchSummaryDocument` ≈ `ThreadMetadata` |
| pin / bookmark | `thread_marks` | — |
| highlights | `thread_highlights{message_id, excerpt, start, note}` | uma nota por highlight; o Delta guarda notas de vários participantes |
| compaction | `thread_compactions` / `ExternalBlock::Compaction` | o soft compaction não tem equivalente direto |

**Sem equivalente no Trama**
- comentários (`comment_set`, `comment_deliveries`, `TurnComments`, comentários não enviados);
- colaboradores, atores, co-autores, share, visibility e `join_id`;
- versões de worktree por segmento, diffs, `land_results`, `merge_attempts` e `blame` por tool call;
- notas de código (`delta note`);
- timelines alternativos e reverts: só a cabeça entra;
- `redactions`: o segredo fica fora do transcript, e o import mantém o stub `[REDACTED]`;
- drafts e `agent_addressed_draft`;
- custo de sessão ACP, permissões e elicitations;
- Cloud Runner e plano persistente fora do turno.

---

## 6. Recomendação

**Caminho:** export pelo CLI oficial, contra uma **cópia** do diretório de dados, mais um importador no Trama que converte para eventos ACP e reusa o `external::apply`.

1. **Preparar o export (o Felipe roda; não é tarefa de agente sem autorização).**
   - Fechar o Delta e copiar o diretório da conta.
   - Opcional, para trazer o que foi despejado: com login, rodar `delta thread sync` sobre `thread list --json` antes da cópia.
   - Rodar o CLI com `--database-dir <cópia>`.
2. **Exportar cada thread** de `thread search --local -n all --json` + `thread list --subagents`:
   - `thread data <id> --json`: a fonte de verdade, com thinking, imagens e metadados.
   - `thread show <id> --format messages --messages 1-20, 21-40…`: a projeção estável, para conferir e para números e horários.
   - `thread show --format comments`, `thread tree`, `thread request`, este último para o thinking e o formato do provider.
   - Gravar tudo bruto num diretório.
3. **Spike de 3–4 h** sobre a saída real: confirmar onde o thinking e as imagens aparecem e o teto de bytes do IPC.
4. **Importador `trama import delta <dir>`**, idempotente pela chave `(delta_thread_id)`:
   - cria thread, turnos e mensagens;
   - liga forks e filhos;
   - cria tags, metadata, marks e highlights;
   - registra o que ficou de fora num relatório.

**Prós**
- O decoder é o da própria referência, de modo que CRDT, rope, timelines e lz4 ficam com o Delta.
- Funciona entre versões enquanto o CLI mantiver o `--json`.
- Pega threads de conta via `sync`.

**Contras**
- O `data` é JSON interno, sem contrato.
- `messages` vem limitado a 20 por chamada, e a saída de tool pode vir truncada.
- Exige rodar o Delta, logado.
- Cada chamada sobe um app headless (lento com centenas de threads).
- O teto de resultado do IPC pode cortar threads grandes no `data`.

**Estimativa**

| Fase | Horas |
|---|---|
| spike | 4 |
| script de export | 4–6 |
| mapeador e importador com TDD | 14–20 |
| forks, filhos, tags e metadata | 4–6 |
| idempotência, relatório e testes de ponta a ponta | 4–6 |
| **Total** | **30–42 h** |

A leitura direta do banco fica descartada (80–160 h, risco alto).
