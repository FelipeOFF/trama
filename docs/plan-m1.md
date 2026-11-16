# Trama — Plano do M1 (trama-core + trama-db)

Proposta para revisão. Nenhum código escrito.

## Base

- Código original, escrito a partir da especificação funcional em `~/Projects/delta/*.md` e da documentação pública (SQLite, rusqlite, serde, uuid). O `decompiled/` serve só como referência de comportamento: nada é transcrito e nenhuma estrutura é copiada. O app analisado é baseado no Zed; `gpui` (Apache-2.0) entra como dependência oficial no M6, e crates GPL do Zed ficam fora para manter `MIT OR Apache-2.0`.
- Nos documentos de `~/Projects/delta/`, "Trama" nomeia o app analisado (`com.jamal-industries.trama`), não este projeto.
- Schema próprio e mínimo. `deltadb-schema.sql` serve só de referência de conceito.
- Licença `MIT OR Apache-2.0`, edition 2024, `rust-version = "1.90"` (toolchain local: rustc 1.90.0).
- Git: `git init -b main` com commit raiz (licenças + README), e o M1 na branch `feat/trama_core_db`.

## Decisões

Humanas (2026-11-16), ver `docs/grill-record.md`:

1. Workspace é qualquer diretório; git e remote opcionais.
2. Hooks com o schema e os 33 nomes de evento do Claude Code; disparo parcial na fase 1; handlers `command` e `http`.
3. Config em `~/.trama/` e `<projeto>/.trama/` + leitura dos arquivos do Claude Code.
4. Hooks no novo M4b; o M1 só reserva `HookEvent` em `trama-core`.

Técnicas:

| Decisão | Motivo |
|---|---|
| `rusqlite` (feature `bundled`), não `sqlx` | App local de processo único: API síncrona basta, a SQLite embarcada não depende da versão do sistema, e sem runtime async nem `DATABASE_URL` no build. |
| IDs UUIDv7 | Gerados offline sem coordenação e ordenáveis por criação, como pede o local-first. |
| `Timestamp(i64)` em ms UTC | Evita `chrono`/`time` no M1; `std::time::SystemTime` basta. |
| Conteúdo de mensagem em JSON versionado | Um bloco novo (imagem, citação) não exige `ALTER TABLE`; a versão gravada alimenta a evolução de snapshot. |
| `mutation_version` por thread | Concorrência otimista: toda escrita declara a versão que leu, e o banco recusa se mudou. |

## Layout

```
trama/
├── Cargo.toml              # [workspace], resolver 3, [workspace.lints]
├── LICENSE-MIT
├── LICENSE-APACHE
├── README.md
├── docs/
└── crates/
    ├── trama-core/         # tipos e regras, sem I/O
    │   └── src/{lib,ids,time,workspace,thread,turn,message,runner,evolution,hooks}.rs
    └── trama-db/           # SQLite, migrations, repositório
        ├── src/{lib,db,error,migrate,workspaces,threads,turns,messages}.rs
        ├── migrations/0001_initial.sql
        └── tests/{migrations,workspace,thread_roundtrip,concurrency,evolution}.rs
```

## trama-core

```rust
// ids.rs — newtypes sobre Uuid v7, Display/FromStr/serde transparentes
pub struct WorkspaceId(Uuid);
pub struct ThreadId(Uuid);
pub struct TurnId(Uuid);
pub struct MessageId(Uuid);
pub struct RunnerId(Uuid);

// time.rs
pub struct Timestamp(i64); // ms desde a época Unix, UTC

// workspace.rs — usabilidade #1: abrir um diretório nunca exige remote
pub struct Workspace {
    pub id: WorkspaceId,
    pub root: PathBuf,           // canônico; único no banco
    pub name: String,            // padrão: nome do diretório
    pub vcs: Vcs,
    pub created_at: Timestamp,
    pub last_opened_at: Timestamp,
}
pub enum Vcs { None, Git }       // remotes viram dado no M2, nunca requisito

// thread.rs
pub struct Thread {
    pub id: ThreadId,
    pub workspace_id: WorkspaceId,
    pub parent: Option<ThreadId>, // fork; usado a partir do M2
    pub title: Option<String>,
    pub status: ThreadStatus,
    pub archived: bool,
    pub mutation_version: MutationVersion,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub last_prompted_at: Option<Timestamp>,
}
pub enum ThreadStatus { Idle, Running, Failed }
pub struct MutationVersion(u64); // +1 por mutação persistida da thread

// turn.rs
pub struct Turn {
    pub id: TurnId,
    pub thread_id: ThreadId,
    pub index: u32,              // 0, 1, 2… dentro da thread
    pub runner_id: RunnerId,
    pub model: ModelRef,
    pub state: TurnState,
    pub usage: Option<TokenUsage>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}
pub enum TurnState {
    Pending,
    Streaming,
    Completed { stop: StopReason },
    Cancelled,
    Failed { category: FailureCategory, message: String },
}
pub enum StopReason { EndTurn, MaxTokens, ToolUse, StopSequence, Refusal }
pub enum FailureCategory {
    RateLimited, Overloaded, Auth, InvalidRequest, PromptTooLong, Network, Internal,
}
pub struct ModelRef { pub provider_id: String, pub model_id: String }
pub struct TokenUsage { pub input: u64, pub output: u64, pub cache_read: u64, pub cache_write: u64 }

impl TurnState {
    pub fn is_terminal(&self) -> bool;
    pub fn transition(&self, next: TurnState) -> Result<TurnState, InvalidTransition>;
}

// message.rs
pub struct Message {
    pub id: MessageId,
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    pub seq: u32,                // ordem dentro do turno
    pub role: Role,
    pub content: Vec<ContentBlock>,
    pub created_at: Timestamp,
}
pub enum Role { System, User, Assistant }

#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text { text: String },
    Thinking { text: String, signature: Option<String> },
    ToolUse { id: String, name: String, input: serde_json::Value },
    ToolResult { tool_use_id: String, output: String, is_error: bool },
}

// runner.rs
pub struct Runner { pub id: RunnerId, pub kind: RunnerKind, pub name: String, pub created_at: Timestamp }
pub enum RunnerKind { Local }    // runner remoto fica fora da fase 1

// evolution.rs — snapshot_evolution: payload gravado com versão, evoluído ao ler
pub trait Evolving: Serialize + DeserializeOwned {
    const KIND: &'static str;    // ex.: "message_content"
    const CURRENT: u32;
    const STEPS: &'static [Step]; // um passo por versão, de 1 até CURRENT
}
pub struct Step {
    pub from: u32,
    pub apply: fn(serde_json::Value) -> Result<serde_json::Value, EvolutionError>,
}
pub struct Decoded<T> { pub value: T, pub evolved_from: Option<u32> } // Some → regravar
pub fn encode<T: Evolving>(value: &T) -> Result<(u32, String), EvolutionError>;
pub fn decode<T: Evolving>(stored: u32, json: &str) -> Result<Decoded<T>, EvolutionError>;
pub enum EvolutionError {
    TooNew { stored: u32, current: u32 },
    MissingStep { from: u32 },
    Malformed(String),
}

// hooks.rs — só os tipos; o motor entra no M4b
// Ordem e nomes iguais ao array de eventos do Claude Code 2.1.325.
pub enum HookEvent {
    PreToolUse, PostToolUse, PostToolUseFailure, PostToolBatch, Notification,
    UserPromptSubmit, UserPromptExpansion, SessionStart, SessionEnd, Stop, StopFailure,
    SubagentStart, SubagentStop, PreCompact, PostCompact, PreModelSwitch, PostModelSwitch,
    PermissionRequest, PermissionDenied, Setup, TeammateIdle, TaskCreated, TaskCompleted,
    Elicitation, ElicitationResult, ConfigChange, WorktreeCreate, WorktreeRemove,
    InstructionsLoaded, CwdChanged, FileChanged, DirectoryAdded, MessageDisplay,
}
impl HookEvent {
    pub const ALL: [HookEvent; 33];
    pub fn as_str(&self) -> &'static str; // nome idêntico ao do Claude Code
}
impl FromStr for HookEvent { /* nome desconhecido → erro tipado */ }
```

Transições válidas de `TurnState`: `Pending → Streaming | Cancelled | Failed` e `Streaming → Completed | Cancelled | Failed`. Os estados terminais não mudam.

## trama-db

```rust
pub struct Db { conn: rusqlite::Connection }

impl Db {
    pub fn open(path: &Path) -> Result<Db, DbError>; // WAL, foreign_keys, busy_timeout, migrate
    pub fn open_in_memory() -> Result<Db, DbError>;
    pub fn schema_version(&self) -> Result<u32, DbError>;

    // workspaces
    pub fn open_workspace(&mut self, dir: &Path) -> Result<Workspace, DbError>; // idempotente por root canônico; detecta `.git` (dir ou arquivo) sem chamar git
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, DbError>;

    // runners
    pub fn local_runner(&mut self) -> Result<Runner, DbError>; // cria na primeira chamada

    // threads
    pub fn create_thread(&mut self, ws: WorkspaceId, title: Option<&str>) -> Result<Thread, DbError>;
    pub fn get_thread(&self, id: ThreadId) -> Result<Option<Thread>, DbError>;
    pub fn list_threads(&self, ws: WorkspaceId, include_archived: bool) -> Result<Vec<Thread>, DbError>;
    pub fn rename_thread(&mut self, id: ThreadId, title: &str, expected: MutationVersion) -> Result<Thread, DbError>;
    pub fn set_archived(&mut self, id: ThreadId, archived: bool, expected: MutationVersion) -> Result<Thread, DbError>;

    // turnos e mensagens: uma transação IMMEDIATE por chamada, que incrementa mutation_version
    pub fn begin_turn(&mut self, thread: ThreadId, expected: MutationVersion, runner: RunnerId,
                      model: ModelRef, prompt: Vec<ContentBlock>) -> Result<(Turn, Message), DbError>;
    pub fn mark_streaming(&mut self, turn: TurnId, expected: MutationVersion) -> Result<Turn, DbError>;
    pub fn append_message(&mut self, turn: TurnId, role: Role, content: Vec<ContentBlock>,
                          expected: MutationVersion) -> Result<Message, DbError>;
    pub fn finish_turn(&mut self, turn: TurnId, outcome: TurnState, usage: Option<TokenUsage>,
                       expected: MutationVersion) -> Result<Turn, DbError>;
    pub fn load_transcript(&self, thread: ThreadId) -> Result<Transcript, DbError>;
}

pub struct Transcript { pub thread: Thread, pub turns: Vec<(Turn, Vec<Message>)> }

pub enum DbError {
    Sqlite(rusqlite::Error),
    SchemaTooNew { database: u32, binary: u32 },
    MigrationDrift { version: u32, expected: &'static str, found: String },
    NotFound(&'static str),
    Conflict { expected: MutationVersion, actual: MutationVersion },
    TurnAlreadyOpen(TurnId),
    Transition(InvalidTransition),
    Evolution(EvolutionError),
    InvalidWorkspace(PathBuf),
}
```

### Migrations

```rust
struct Migration { version: u32, name: &'static str, sql: &'static str }
const MIGRATIONS: &[Migration] = &[
    Migration { version: 1, name: "initial", sql: include_str!("../migrations/0001_initial.sql") },
];
```

Ao abrir: lê `PRAGMA user_version`. Maior que a última migration conhecida → `SchemaTooNew`, sem tocar no arquivo. Cada migration pendente roda numa transação que aplica o SQL, grava `schema_migrations(version, name, applied_at)` e sobe `user_version`. Uma migration já aplicada com outro nome → `MigrationDrift`.

### Schema 0001 (próprio do Trama)

```sql
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE schema_migrations (
    version    INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL,
    applied_at INTEGER NOT NULL
);

CREATE TABLE workspaces (
    id             BLOB    PRIMARY KEY CHECK (length(id) = 16),
    root_path      TEXT    NOT NULL UNIQUE,
    name           TEXT    NOT NULL,
    vcs            TEXT    NOT NULL CHECK (vcs IN ('none', 'git')),
    created_at     INTEGER NOT NULL,
    last_opened_at INTEGER NOT NULL
);

CREATE TABLE runners (
    id         BLOB    PRIMARY KEY CHECK (length(id) = 16),
    kind       TEXT    NOT NULL CHECK (kind IN ('local')),
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE threads (
    id               BLOB    PRIMARY KEY CHECK (length(id) = 16),
    workspace_id     BLOB    NOT NULL REFERENCES workspaces(id),
    parent_thread_id BLOB    REFERENCES threads(id),
    title            TEXT,
    status           TEXT    NOT NULL CHECK (status IN ('idle', 'running', 'failed')),
    archived         INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    mutation_version INTEGER NOT NULL DEFAULT 0 CHECK (mutation_version >= 0),
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    last_prompted_at INTEGER
);
CREATE INDEX threads_by_workspace ON threads (workspace_id, archived, updated_at DESC);

CREATE TABLE turns (
    id           BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id    BLOB    NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_index   INTEGER NOT NULL CHECK (turn_index >= 0),
    runner_id    BLOB    NOT NULL REFERENCES runners(id),
    provider_id  TEXT    NOT NULL,
    model_id     TEXT    NOT NULL,
    state        TEXT    NOT NULL CHECK (state IN ('pending', 'streaming', 'completed', 'cancelled', 'failed')),
    state_detail TEXT,    -- JSON: stop reason ou falha
    usage_json   TEXT,
    started_at   INTEGER NOT NULL,
    finished_at  INTEGER,
    UNIQUE (thread_id, turn_index)
);
CREATE UNIQUE INDEX turns_one_open_per_thread
    ON turns (thread_id) WHERE state IN ('pending', 'streaming');

CREATE TABLE messages (
    id              BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id       BLOB    NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    turn_id         BLOB    NOT NULL REFERENCES turns(id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL CHECK (seq >= 0),
    role            TEXT    NOT NULL CHECK (role IN ('system', 'user', 'assistant')),
    content_json    TEXT    NOT NULL,
    content_version INTEGER NOT NULL CHECK (content_version >= 1),
    created_at      INTEGER NOT NULL,
    UNIQUE (turn_id, seq)
);
```

### Invariantes garantidas pelo banco

| Invariante | Mecanismo |
|---|---|
| Um turno aberto por thread | índice único parcial `turns_one_open_per_thread` |
| Escrita sobre versão lida | `UPDATE threads SET mutation_version = mutation_version + 1 … WHERE id = ? AND mutation_version = ?`; 0 linhas → `Conflict`, rollback |
| Ordem estável | `UNIQUE (thread_id, turn_index)` e `UNIQUE (turn_id, seq)` |
| Um workspace por diretório | `root_path` canônico e `UNIQUE` |
| Ler-decidir-escrever atômico | `BEGIN IMMEDIATE` em toda mutação |

### Referência ao schema do app analisado (`tramadb-schema.sql`)

| Conceito no app analisado | No Trama |
|---|---|
| `app_workspaces`, `app_threads` (name, archived, created_at, last_prompted_at, status) | `workspaces`, `threads` no M1 |
| `app_meta`, `metadata` | `meta` no M1 |
| transcript dentro de histories/nós CoW | tabelas `turns` e `messages` no M1 (relacional) |
| `histories`, `history_timelines`, `history_actors`, `history_epochs` | M2 (trama-sync) |
| `snapshot_evolutions*` | conceito em `evolution.rs`; sem tabela no M1 |
| `app_model_usage_daily` | M5 |
| `nodes`, `roots`, `history_replication_*`, `history_checkpoint_*` | fora da fase 1 (sync com nuvem) |

## Testes (critério de pronto)

`trama-core`, unitários:

1. Cada transição válida de `TurnState` passa; cada inválida devolve `InvalidTransition`; terminal não muda.
2. `ContentBlock` faz round-trip em serde com `type` em snake_case.
3. `evolution`: tipo de teste com 3 versões evolui de v1 até v3; `TooNew` para versão futura; `MissingStep` para buraco na cadeia; `evolved_from` preenchido só quando evoluiu.
4. `HookEvent`: os 33 nomes fazem round-trip; nome desconhecido falha.

`trama-db`, integração (`tests/`):

1. Arquivo vazio → `user_version = 1`, todas as tabelas presentes.
2. Reabrir não reaplica nada.
3. Banco com `user_version = 99` → `SchemaTooNew`, arquivo intacto.
4. `open_workspace` em diretório temporário sem `.git` → `Vcs::None`; com `.git` → `Vcs::Git`; mesmo caminho duas vezes → mesmo id; diretório inexistente → `InvalidWorkspace`.
5. Ciclo completo em arquivo: criar thread, `begin_turn`, `mark_streaming`, `append_message`, `finish_turn`, fechar, reabrir, e `load_transcript` igual ao gravado.
6. Segundo `begin_turn` com um turno aberto → `TurnAlreadyOpen`; um INSERT cru também é barrado pelo índice.
7. `expected` desatualizado → `Conflict` e nada gravado.
8. Mensagem gravada com `content_version` antigo (fixture) é evoluída na leitura.

Comandos: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Dependências do M1

| Crate | Onde | Justificativa |
|---|---|---|
| `uuid` (v7, serde) | core | IDs gerados offline e ordenáveis por criação |
| `serde`, `serde_json` | core, db | conteúdo de mensagem e evolução de snapshot |
| `thiserror` | core, db | erros tipados sem boilerplate |
| `rusqlite` (bundled) | db | SQLite embarcada e síncrona |
| `tempfile` | db (dev) | banco e diretórios temporários nos testes |

## Marcos atualizados

| Marco | Escopo |
|---|---|
| M1 | trama-core + trama-db (este plano) |
| M2 | trama-sync: árvore de arquivos em CRDT, merge determinístico, tombstones, interop git; workspace sem git isolado por cópia CRDT |
| M3 | trama-llm: trait `Provider`, adapter Anthropic com SSE real, retry/backoff, cancel |
| M4 | trama-cli: `trama run` executando um turno real |
| M4b | trama-hooks + tools mínimas (read_file, edit_file, bash) + permissões; config `.trama/` + leitura do Claude Code |
| M5 | prompt cache + redaction |
| M6 | trama-ui (GPUI), opcional |

## Premissas

- `snapshot_evolution` = payload gravado com versão de schema e evoluído por passos puros ao ler, regravado depois (TRAMADB.md §5, item 5: "migração por evolução de snapshot, não por ALTER TABLE"). Confirmado pela pessoa em 2026-11-16: não é a timeline do CRDT e fica no M1.
- `mutation_version` é por thread, não global (a confirmar no grill).
- O transcript fica relacional no M1. Sincronizar threads entre dispositivos fica fora da fase 1 (a confirmar no grill).
- Destino: git local agora; repositório privado na conta GitHub da pessoa depois (confirmado em 2026-11-16).
