# Trama — Plano do M1 (trama-core + trama-db)

Desenho de implementação do M1. As decisões vêm de `docs/grill/m1-grill-with-docs.md` (ids `D01`–`D28`); o vocabulário, de `CONTEXT.md`; os porquês difíceis de reverter, de `docs/adr/`.

## Base

- Código original sob `MIT OR Apache-2.0`, edition 2024, `rust-version = "1.90"`. O decompilado do app de referência é só referência de comportamento (D01, ADR 0001).
- Git: `main` só com docs; o M1 vai na branch `feat/trama_core_db`, com PR draft em `FelipeOFF/trama` (D25).

## Layout

```
trama/
├── Cargo.toml              # [workspace], resolver 3, [workspace.lints]
├── LICENSE-MIT, LICENSE-APACHE, README.md
└── crates/
    ├── trama-core/         # tipos e regras, sem I/O
    │   └── src/{lib,ids,time,workspace,thread,turn,message,queue,runner,evolution,hooks}.rs
    └── trama-db/           # SQLite, migrations, marcador, repositório
        ├── src/{lib,db,error,migrate,marker,workspaces,threads,turns,queue,messages}.rs
        ├── migrations/0001_initial.sql
        └── tests/*.rs
```

## trama-core

```rust
// ids.rs — UUID v4 (D20); BLOB de 16 bytes; texto hifenizado minúsculo
pub struct WorkspaceId(Uuid); pub struct CheckoutId(Uuid); pub struct ThreadId(Uuid);
pub struct TurnId(Uuid); pub struct MessageId(Uuid); pub struct QueuedId(Uuid); pub struct RunnerId(Uuid);

// time.rs — ms UTC; relógio trocável nos testes (D20)
pub struct Timestamp(i64);
pub trait Clock { fn now(&self) -> Timestamp; }
pub struct SystemClock; // e um FixedClock/StepClock só para testes

// workspace.rs (D02–D06, D28)
pub struct Workspace { id, name: String, created_at, last_opened_at }
pub struct Checkout {
    id, workspace_id,
    root: PathBuf,                // caminho atual, absoluto; atualizado quando o checkout move
    vcs: Vcs,                     // None | Git
    git_common_dir: Option<PathBuf>,
    identity: Identity,           // Marker | PathFallback (sem permissão de escrita)
    created_at, last_opened_at,
}
pub enum Availability { Available, Unavailable } // caminho registrado sumiu (D05)

// thread.rs (D10, D11, D18)
pub struct Thread {
    id, workspace_id, checkout_id,
    title: Option<String>, archived: bool,
    mutation_version: MutationVersion,
    created_at, updated_at, last_prompted_at: Option<Timestamp>, // nunca volta
}
pub enum ThreadStatus { Idle, Running, Failed } // derivado, nunca gravado
impl ThreadStatus { pub fn derive(open: bool, last: Option<&TurnState>) -> Self; }

// turn.rs (D12–D14, D17, D27)
pub struct Turn { id, thread_id, index: u32, runner_id, model: ModelRef,
                  state: TurnState, usage: Option<TokenUsage>, started_at, finished_at }
pub enum TurnState {
    Pending, Streaming,
    Waiting { resume_at: Timestamp },
    Completed { stop: StopReason },
    Cancelled,
    Failed { category: FailureCategory, message: String, resume_at: Option<Timestamp> },
}
pub enum StopReason { EndTurn, MaxTokens, ToolUse, StopSequence, Refusal }
pub enum FailureCategory { RateLimited, Overloaded, Auth, InvalidRequest, PromptTooLong, Network, Internal }
pub struct ModelRef { provider_id: String, model_id: String }
pub struct TokenUsage { input: u64, output: u64, cache_read: u64, cache_write: u64 }
impl TurnState { pub fn is_open(&self) -> bool; pub fn transition(&self, next) -> Result<_, InvalidTransition>; }

// message.rs (D22)
pub struct Message { id, thread_id, turn_id, seq: u32, role: Role, content: Vec<ContentBlock>, created_at }
pub enum Role { System, User, Assistant }
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock { Text{..}, Thinking{..}, ToolUse{..}, ToolResult{..} }

// queue.rs (D15, D16)
pub struct QueuedMessage { id, thread_id, seq: u32, content: Vec<ContentBlock>, created_at }

// runner.rs (D21)
pub struct Runner { id, kind: RunnerKind /* Local */, name, created_at }

// evolution.rs (D19)
pub trait Evolving: Serialize + DeserializeOwned { const KIND: &'static str; const CURRENT: u32; const STEPS: &'static [Step]; }
pub fn encode<T: Evolving>(v: &T) -> Result<(u32, String), EvolutionError>;
pub fn decode<T: Evolving>(stored: u32, json: &str) -> Result<Decoded<T>, EvolutionError>; // Decoded.evolved_from → regravar
pub enum EvolutionError { TooNew { stored, current }, MissingStep { from }, Malformed(String) }

// hooks.rs (D23) — os 33 nomes, na ordem do array do Claude Code 2.1.325
pub enum HookEvent { PreToolUse, PostToolUse, /* … */ MessageDisplay }
impl HookEvent { pub const ALL: [HookEvent; 33]; pub fn as_str(&self) -> &'static str; }
impl FromStr for HookEvent { /* nome desconhecido → erro tipado */ }
```

Transições do turno (D12): `Pending → Streaming | Waiting | Cancelled | Failed`; `Streaming → Waiting | Completed | Cancelled | Failed`; `Waiting → Streaming | Cancelled | Failed`. `Completed`, `Cancelled` e `Failed` são finais.

## trama-db

### Abertura de diretório (D02–D05, ADR 0003)

`Db::open_dir(dir) -> Result<(Workspace, Checkout), DbError>`:

1. Canoniza `dir`; diretório inexistente → `InvalidDirectory`.
2. Lê `.trama/checkout.local.json` (ids do workspace e do checkout). Se existe:
   - id conhecido e o caminho registrado é outro **que ainda existe com o mesmo marcador** → é cópia: segue como diretório novo (passo 3) e reescreve o marcador;
   - senão, é o mesmo checkout: atualiza `root` (mudou se foi movido) e `last_opened_at`.
3. Sem marcador válido: detecta git sem chamar o binário (`.git` diretório ou arquivo `gitdir:` + `commondir`). Com git common dir conhecido → checkout novo no workspace existente; senão → workspace novo (nome = pasta) com um checkout.
4. Grava o marcador e `.trama/.gitignore` com `checkout.local.json`. Sem permissão de escrita → `Identity::PathFallback`, identidade pelo caminho canônico, e um aviso no retorno.

`Db::checkout_availability(id)` diz se o caminho registrado ainda existe; prompt numa thread de checkout indisponível → `CheckoutUnavailable`. Caminhos de arquivo que o Trama guardar depois serão relativos a `Checkout::root`.

### API

```rust
impl Db {
    pub fn open(path: &Path, clock: impl Clock) -> Result<Db, DbError>; // WAL, foreign_keys, migrate (D07, D08)
    pub fn open_dir(&mut self, dir: &Path) -> Result<Opened, DbError>;
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, DbError>;            // último aberto primeiro (D28)
    pub fn rename_workspace(&mut self, id, name: &str) -> Result<Workspace, DbError>;
    pub fn local_runner(&mut self) -> Result<Runner, DbError>;                   // cria na primeira vez (D21)

    pub fn create_thread(&mut self, checkout: CheckoutId, title: Option<&str>) -> Result<Thread, DbError>;
    pub fn list_threads(&self, ws: WorkspaceId, include_archived: bool) -> Result<Vec<ThreadView>, DbError>; // mais recente primeiro; ThreadView traz o status derivado
    pub fn rename_thread(&mut self, id, title, expected: MutationVersion) -> Result<Thread, DbError>;
    pub fn set_archived(&mut self, id, archived: bool, expected) -> Result<Thread, DbError>;

    // prompt: sem turno aberto abre turno; com turno aberto vai para a fila (D15)
    pub fn submit_prompt(&mut self, thread, content, model, expected) -> Result<Submitted, DbError>; // Submitted::Turn | Submitted::Queued
    pub fn send_now(&mut self, thread, content, model, expected) -> Result<(Turn, Message), DbError>; // D16
    pub fn remove_queued(&mut self, id: QueuedId, expected) -> Result<(), DbError>;
    pub fn deliver_queue(&mut self, turn, expected) -> Result<Vec<Message>, DbError>; // pausa do turno
    pub fn mark_streaming(&mut self, turn, expected) -> Result<Turn, DbError>;
    pub fn mark_waiting(&mut self, turn, resume_at: Timestamp, expected) -> Result<Turn, DbError>; // D17
    pub fn append_message(&mut self, turn, role, content, expected) -> Result<Message, DbError>;
    pub fn finish_turn(&mut self, turn, outcome: TurnState, usage, expected) -> Result<Finished, DbError>; // Finished traz o turno seguinte se a fila tinha mensagens
    pub fn load_transcript(&self, thread) -> Result<Transcript, DbError>;
}
```

Toda mutação: `BEGIN IMMEDIATE`, confere `mutation_version` com `UPDATE … WHERE mutation_version = ?` (0 linhas → `Conflict`, rollback), grava e sobe a versão (D07, D18). Thread arquivada recusa prompt (`ThreadArchived`). Exceção (D29): regravar um payload evoluído na leitura não sobe a versão; a regravação usa update condicional na versão do conteúdo. Numa thread arquivada ou com checkout indisponível, o fim do turno não abre turno novo e a fila fica guardada (D30).

### Schema 0001

| Tabela | Colunas principais |
|---|---|
| `meta` | `key`, `value` |
| `schema_migrations` | `version`, `name`, `applied_at` |
| `workspaces` | `id`, `name`, `created_at`, `last_opened_at` |
| `checkouts` | `id`, `workspace_id`, `root_path` (único), `vcs`, `git_common_dir`, `identity`, `created_at`, `last_opened_at` |
| `runners` | `id`, `kind`, `name`, `created_at` |
| `threads` | `id`, `workspace_id`, `checkout_id`, `title`, `archived`, `mutation_version`, `created_at`, `updated_at`, `last_prompted_at` |
| `turns` | `id`, `thread_id`, `turn_index`, `runner_id`, `provider_id`, `model_id`, `state` (6 valores), `state_detail` (JSON), `resume_at`, `usage_json`, `started_at`, `finished_at` |
| `messages` | `id`, `thread_id`, `turn_id`, `seq`, `role`, `content_json`, `content_version`, `created_at` |
| `queued_messages` | `id`, `thread_id`, `seq`, `content_json`, `content_version`, `created_at` |

Índices: `UNIQUE (thread_id, turn_index)`, `UNIQUE (turn_id, seq)`, `UNIQUE (thread_id, seq)` na fila, e o índice único parcial `turns (thread_id) WHERE state IN ('pending','streaming','waiting')` (D13). Migrations por `PRAGMA user_version`; versão maior que a última conhecida → `SchemaTooNew`, sem tocar no arquivo (D08).

## Testes

trama-core (unitários): todas as transições do turno, inclusive `waiting`; status derivado; round-trip dos blocos de conteúdo; evolução v1→v3, `TooNew`, `MissingStep`; os 33 `HookEvent`.

trama-db (integração, diretórios e bancos temporários):

1. Migrations: banco vazio, reabertura sem reaplicar, `SchemaTooNew` com arquivo intacto.
2. Abertura: diretório sem git; repositório git; dois worktrees do mesmo repositório no mesmo workspace; pasta movida mantém workspace e atualiza o caminho; cópia com original presente ganha ids novos; diretório sem escrita cai no caminho; checkout indisponível recusa prompt.
3. Thread: criar, listar (ordem e arquivadas), renomear, arquivar recusa prompt, status derivado.
4. Turno: ciclo completo com reabertura do banco e transcript igual; segundo turno aberto barrado também por INSERT direto; `waiting` e volta a `streaming`; `failed` com `rate_limited` e horário.
5. Fila: prompt com turno aberto vai para a fila; entrega na pausa vira mensagem `user` no turno; retirar antes da entrega; fim de turno com fila abre o próximo turno com as mensagens juntas; enviar agora cancela, mantém parciais e leva fila + mensagem nova.
6. Concorrência: `expected` desatualizado → `Conflict`, nada gravado.
7. Evolução: mensagem gravada em formato antigo é lida evoluída e regravada.

Comandos: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.

## Dependências

| Crate | Onde | Justificativa |
|---|---|---|
| `uuid` (v4, serde) | core | ids aleatórios como no app de referência |
| `serde`, `serde_json` | core, db | conteúdo de mensagem, marcador e evolução |
| `thiserror` | core, db | erros tipados |
| `rusqlite` (bundled) | db | SQLite embarcada e síncrona |
| `tempfile` | db (dev) | bancos e diretórios temporários |
