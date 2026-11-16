# Pesquisa M1 — app de referência

Trechos literais dos documentos de engenharia reversa em `~/Projects/delta/`, coletados em 2026-11-16. Nesses documentos, "Trama" nomeia o app analisado, não este projeto. O código decompilado não entra aqui.

## 1. Camadas do banco local (TRAMADB.md:25-42)
- Fonte: `~/Projects/delta/TRAMADB.md`, sha256 `d0a19a4a3741270c72517c6fd10271d694277ec4010c33071bbdc7c518f8018e`

```text
## 3. Estrutura física (SQLite)

Duas camadas bem separadas (ver `tramadb-schema.sql`):

**Camada genérica (reusável por conceito, não por código):**
- `nodes` + `node_overflow_chunks` + `roots` — store content-addressed (blobs grandes vão para chunks; GC via `node_reclamation_queue`)
- `histories`, `history_timelines`, `history_actors`, `history_epochs`, `history_dependencies` — um "history" = documento versionado (thread, worktree); timelines = ramos de edição; epochs = cortes de sincronização
- `history_trama_nodes/values(_packs, _overflow_chunks)` — operações empacotadas (packs = analogia a packfiles)
- replicação: `history_replication_outbox_entries/states`, `sealed_packs`, `archive_packs`, `history_timeline_unpushed_trama_ids`, `history_recently_incorporated_tramas`, `history_replica_states`, `history_connection_states`
- checkpoints (upload em páginas): `history_checkpoint_{encoding_plans, encoding_plan_items, encoded_objects, encoded_roots, encoded_worktree_files, object_pages, uploaded_location_pages, accepted_catalogs, satisfied_versions, satisfied_trama_ids, publications}`
- `snapshot_evolutions*` — migração evolutiva de snapshots antigos (operações, pins, cut versions)
- `storage_byte_spools` — staging de bytes grandes

**Camada de aplicação (o app Trama):**
- `app_threads`, `app_workspaces`, `app_worktrees`/`app_worktree_mounts`/`app_thread_mount_owners`
- `app_repositories` + `app_repository_commits/tips/correspondences` + `app_local_repository_*` — índice Git com generation numbers
- `app_acp_session_bindings/subagent_bindings/deleted_threads` — sessões ACP
- `app_model_usage_daily/state`, `app_recorded_streams`, `app_meta`
```

## 2. Receita de reimplementação (TRAMADB.md:68-75)
- Fonte: `~/Projects/delta/TRAMADB.md`, sha256 `d0a19a4a3741270c72517c6fd10271d694277ec4010c33071bbdc7c518f8018e`

```text
**Reimplementar o design — receita documentada aqui:**

1. Store content-addressed de nós imutáveis em SQLite (`nodes`, chunks para blobs grandes, reclamação por fila).
2. Estruturas persistentes CoW (B-trees e hash-maps) serializadas com MessagePack; texto em rope com fragmentos endereçáveis por `(fragment_id, insertion_id, intervalo)` para merge.
3. Histórico por documento: timelines com `actor/timestamp`, tramas empacotados em packs, epochs como barreiras de sync, fork explícito com `fork_metadata/remote_origin`.
4. Replicação: outbox local → packs selados → upload paginado com checkpoint (catálogo de objetos/roots) → incorporação com `recently_incorporated` para dedup; reconexão com `connection_states`.
5. Migração de dados por *evolução de snapshot* (regravar nós sob demanda), não por ALTER TABLE em dados vivos.
6. Se precisa de Git (blame/merge-base/worktrees), indexe commits com generation numbers (`commit_generation` no `metadata`).
```

## 3. Tabelas de aplicação (tramadb-schema.sql)
- Fonte: `~/Projects/delta/tramadb-schema.sql`, sha256 `667eb4358952e29ba92172badc5ddb833f39be44640c0b91425aca78f4585a0b`

```sql
CREATE TABLE app_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE app_threads (
            id TEXT PRIMARY KEY,
            workspace_id BLOB NOT NULL,
            history_id BLOB NOT NULL,
            thread_data_version INTEGER,
            name TEXT,
            archived INTEGER NOT NULL DEFAULT 0,
            thread_index INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER,
            last_prompted_at INTEGER,
            pinned_position INTEGER,
            status TEXT,
            has_draft INTEGER NOT NULL DEFAULT 0,
            join_id TEXT,
            primary_repository_id BLOB,
            local_content_state INTEGER NOT NULL DEFAULT 0,
            local_content_evict_after INTEGER,
            stub BLOB NOT NULL,
            state BLOB NOT NULL
        );

-- table: app_unreferenced_history_reclamations
CREATE TABLE app_unreferenced_history_reclamations (
            history_id BLOB PRIMARY KEY,
            reclaimed_at INTEGER NOT NULL
        );

-- table: app_workspaces
CREATE TABLE app_workspaces (
            id BLOB PRIMARY KEY,
            state BLOB NOT NULL
        );
```

## 4. Ciclo de vida das threads (CAPABILITIES.md:7-16)
- Fonte: `~/Projects/delta/CAPABILITIES.md`, sha256 `ade8eeff17f2653d21b19d14d97849ca51a934430aabf4c9c9ccf60c436ac389`

```text
## 1. Threads (objeto central)

Ciclo de vida completo (CLI `trama thread …`, ver `cli-help-full.txt`):

- **Criar/regravar**: `create` (ou reusar thread ligada a um producer), `append` (JSONL schema-1 no stdin, com receipt por registro — é o contrato que integrações de agentes externas usam), `contract` → versões de gravação **min 8, max 12** (`contract.txt`).
- **Inspecionar**: `list` (com cache de busca), `show` (campos do transcript como JSON), `search` (metadados), `query` (**resposta a pergunta em linguagem natural sobre as threads persistidas**), `tree` (árvore sem carregar descendentes), `status`, `inspect` (sync state), `data` (árvore replicada), `request` (mensagens de request do modelo), `find-relevant`, `watch` (subscrição JSONL read-only).
- **Controle de turnos**: `stop` (termina o turn atual, quem quer que o esteja rodando), `send` (uma thread manda mensagem para o agente de outra thread), `capture` (atribui edições em disco a uma tool call enquanto roda).
- **Colaboração**: `share`/`unshare`/`invite` (email), `fork` (com worktrees; `--revert-to-anchor`, `--at-version`, `--at-anchor` para rewind em ponto do transcript), `sync`, `merge` (worktrees de uma thread em outra), `mount` (mantém worktrees montados enquanto conectado), `archive`/`unarchive`, `discard` (preview/discard de mudanças de thread rejeitada), `delete` (dados locais + Cloud Runner da thread).
- **Importar**: `import` de chats do Conductor; gravação por agentes de terceiros (ACP).
- Modelo de dados: threads têm `history_id`, timelines, visibility (`default_thread_visibility: private`), tags, bookmark, índice (`thread_index`), workspaces e worktrees associados (tabelas `app_*`).
```

## 5. Modelo e erros de provider usados pelo turno (LLM-INTEGRATION.md:29,67,72)
- Fonte: `~/Projects/delta/LLM-INTEGRATION.md`, sha256 `5f030ca7b4bcf48ca9495a45a0774168d203e3a4f67846114e3f8bd31ca9623a`

```text
Tipos observados: `Request`, `StreamingRequest`, `Response`, `Message`/`Role`, `MessageTrama`, `ContentTrama`, `Event` (SSE), `Model`, `ModelCapabilities`, `SupportedCapability`, `ApiError`, `RateLimitInfo` + `parse_retry_after`, `parse_prompt_too_long`, `count_input_tokens`.
Erros tipados de provider: `ProviderRejection`, `ApiReadResponseError`, `DeserializeResponse`, `StreamEndedUnexpectedly`, `UnsupportedAuthorizationServer`, `NotOauthProtected`, `SessionRequired`, `BearerTokenRejected`, `DataRetentionConsentRequired`, `retry_after`, `model_name` — com `ProviderErrorCategory` para classificação.
- **Preferências por modelo**: `settings.json → model_preferences` (identificação `provider_id + model_id`: *"The provider's stable identifier (e.g. "anthropic"). The model's identifier within its provider"*), `model_access_organizations` (acesso a modelos provisionado por org), picker com `favorites`/`hidden_models`.
```

## 6. Eventos de hook do Claude Code 2.1.325
- Fonte: array de nomes de evento no binário instalado do Claude Code 2.1.325 (33 nomes).

```json
["PreToolUse","PostToolUse","PostToolUseFailure","PostToolBatch","Notification","UserPromptSubmit","UserPromptExpansion","SessionStart","SessionEnd","Stop","StopFailure","SubagentStart","SubagentStop","PreCompact","PostCompact","PreModelSwitch","PostModelSwitch","PermissionRequest","PermissionDenied","Setup","TeammateIdle","TaskCreated","TaskCompleted","Elicitation","ElicitationResult","ConfigChange","WorktreeCreate","WorktreeRemove","InstructionsLoaded","CwdChanged","FileChanged","DirectoryAdded","MessageDisplay"]
```
