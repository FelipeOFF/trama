# Seams do Trama para o runtime do M4

Base: `main` em `a881947` (2026-11-18). Só leitura; caminhos relativos a `~/Projects/trama/crates/`.
Decisões citadas: D* (M1), E* (M2), F*/G* (M3), em `docs/grill/`.

## 1. trama-db (síncrono, rusqlite)

`Db` (`trama-db/src/db.rs`) é `Send` e não é `Sync` (a `rusqlite::Connection` não é `Sync`). Toda
mutação roda em `BEGIN IMMEDIATE` e devolve a entidade, nunca a `MutationVersion` nova.

### Abertura e migrations

| Item | Arquivo | O que faz |
|---|---|---|
| `Db::open(path: &Path, clock: impl Clock + 'static)` | `db.rs` | Abre ou cria o arquivo, liga WAL e `foreign_keys`, roda as migrations pendentes e grava a identidade do banco. |
| `Db::info()` → `DatabaseInfo { id, created_at, schema_version }` | `db.rs` | Identidade e versão do schema. |
| `Db::settings()` → `ConnectionSettings` | `db.rs` | Pragmas em vigor. |
| `MIGRATIONS`, `SCHEMA_VERSION` (= 8), `Migration` | `migrate.rs` | Lista ordenada `0001_base` … `0008_failure_categories` em `trama-db/migrations/`. A versão fica em `PRAGMA user_version`, e cada migration aplicada deixa uma linha em `schema_migrations`. |
| `DbError::SchemaTooNew { found, supported }` | `error.rs` | Banco mais novo que o binário é recusado antes de qualquer escrita (D08). |

**Caminho padrão do banco: não existe.** `Db::open` recebe o caminho, e nada no código nem nos docs
decide qual é. O único caminho de usuário decidido é `~/.trama/` (`trama_llm::credentials::user_dir()`,
com o `credentials.enc`; a D23 cita `~/.trama/` para os hooks). O M4 decide o arquivo (por exemplo
`~/.trama/trama.db`) e quem o resolve (o CLI ou um helper novo).

### Workspace, checkout e marcador `.trama/`

| Item | Arquivo | O que faz |
|---|---|---|
| `Db::workspace_availability(dir)` → `WorkspaceAvailability::{Open, OpenEnclosing, Create, Unavailable(WorkspaceUnavailable)}` | `workspaces.rs` | Diz o que "abrir ou criar workspace" vai fazer em `dir`, sem gravar nada. |
| `Db::open_workspace(dir)` → `Opened { workspace, checkout, repositories, warnings }` | `workspaces.rs` | A ação única (E31): cria o diretório se falta, grava o marcador, registra o workspace e o checkout e procura os repositórios. `OpenWarning::MarkerNotWritten` quando não deu para gravar o marcador (identidade pelo caminho, D04). |
| `Db::search_repositories(ws)` → `RepositorySearch` | `workspaces.rs` | Faz a busca de repositórios de novo, com a adoção da E39 e da E40. |
| `Db::list_workspaces()`, `workspace(id)`, `rename_workspace(id, name)` | `workspaces.rs` | Listar, ler e renomear. |
| `Db::checkouts(ws)` → `Vec<Checkout>`; `Db::checkout_availability(id)` → `Availability` | `workspaces.rs` | Checkouts do workspace e se o caminho ainda existe. Não há `Db::checkout(id)` público. |
| `Db::repositories(ws)` → `Vec<ListedRepository>` | `repositories.rs` | Repositórios com a disponibilidade de cada um. |
| `Db::thread_scope(thread)` → `ThreadScope { root, repositories }` | `repositories.rs` | Raiz do checkout da thread e os repositórios que ela enxerga (E22). É o jeito público de ter o `cwd` da thread. |
| marcador (módulo privado) | `marker.rs` | Grava `.trama/checkout.local.json` (v2, `kind` `workspace` ou `checkout`, ids do workspace e do checkout) e `.trama/.gitignore`. Não tem API pública: só `open_workspace` mexe nele. |

Ordem do reconhecimento (D04 e E34): marcador, depois git common dir, depois workspace novo. O
`trama run` no cwd pode chamar `open_workspace(cwd)` e usar `Opened.checkout`.

### Thread

| Item | Arquivo | O que faz |
|---|---|---|
| `Db::create_thread(checkout, title)` → `Thread` | `threads.rs` | Cria a thread no workspace do checkout, com `mutation_version` 0. |
| `Db::thread(id)`, `list_threads(ws, include_archived)` | `threads.rs` | Ler uma thread e listar as do workspace, da mais recente para a mais antiga. |
| `Db::rename_thread(id, title, expected)`, `set_archived(id, bool, expected)` | `threads.rs` | Renomear, arquivar e desarquivar (D10). |
| `Db::thread_status(thread)` → `ThreadStatus` | `turns.rs` | `Idle`, `Running` ou `Failed`, derivado do último turno (D11). |

### Turno

| Item | Arquivo | O que faz |
|---|---|---|
| `Db::submit_prompt(thread, content: Vec<ContentBlock>, model: ModelRef, expected)` → `Submitted::{Started { turn, message }, Queued(QueuedMessage)}` | `turns.rs` | Sem turno aberto, abre um turno `pending` com a mensagem `user`, com a fila guardada antes (D30). Com turno aberto, põe o prompt na fila. Recusa thread arquivada e checkout indisponível. |
| `Db::advance_turn(turn, next: TurnState, usage: Option<TokenUsage>, expected)` → `Turn` | `turns.rs` | Confere a transição (D12) e grava estado, `stop_reason`, categoria, mensagem, `resume_at` e `finished_at`. Com `usage = None`, mantém o uso gravado. **Num estado final com fila, abre sozinho o próximo turno `pending` com o mesmo modelo** (D15, D30). |
| `Db::hit_usage_limit(turn, resume_at, auto_resume, message, expected)` | `limits.rs` | Chama `TurnState::after_usage_limit`: vai para `waiting { resume_at }`, ou para `failed rate_limited`, com ou sem horário (D17, F04). Grava `usage = None`. |
| `Db::resume_turn(turn, expected)` | `limits.rs` | Leva `waiting` a `streaming`; `DbError::NotWaiting` se o turno não estava em `waiting`. |
| `Db::turns_ready_to_resume()` → `Vec<Turn>` | `limits.rs` | Turnos em `waiting` cujo horário já passou, para retomar ao abrir o app. |
| `Db::send_now(thread, content, model, expected)` → `(Turn, Vec<Message>)` | `queue.rs` | Cancela o turno aberto, mantendo as mensagens dele, e abre um turno novo com a fila mais a mensagem (D16). |
| `Db::turn(id)`, `Db::local_runner()` | `turns.rs` | Ler um turno; criar o runner local ou devolver o que já existe. |

O modelo (`ModelRef { provider_id, model_id }`) é gravado quando o turno abre e não muda depois.
`started_at` é o instante do `pending`, não o do `streaming`. O schema tem `failure_category` e
`failure_message`, mas não guarda o status HTTP nem o texto `API Error: …` da F09.

### Mensagem

| Item | Arquivo | O que faz |
|---|---|---|
| `Db::append_message(turn, role, content, expected)` → `Message` | `turns.rs` | Insere uma mensagem no fim de um turno **aberto**, com `seq` seguido. `DbError::TurnClosed` se o turno já terminou. |
| `Db::load_transcript(thread)` → `Transcript { thread, turns: Vec<TurnRecord { turn, messages }> }` | `turns.rs` | Turnos e mensagens em ordem. Evolui e regrava o conteúdo antigo sem subir a versão (D29). |

O conteúdo vai em `content_json` versionado (`MessageContent` v4, que aceita `External`), por
`content::encode` e `content::decode` (privados).

### Fila

| Item | Arquivo | O que faz |
|---|---|---|
| (implícito) `submit_prompt` com turno aberto | `turns.rs` → `queue::enqueue` | Enfileira. |
| `Db::queue(thread)` → `Vec<QueuedMessage>` | `queue.rs` | Lê a fila em ordem. |
| `Db::deliver_queue(turn, expected)` → `Vec<Message>` | `queue.rs` | Na pausa do turno aberto, cada item vira uma mensagem `user` e sai da fila. **Com a fila vazia, não grava nada nem sobe a versão.** |
| `Db::remove_queued(id, expected)` | `queue.rs` | Retira um item antes de ele ser lido. |

### `mutation_version` e runner

- `MutationVersion` (`trama-core/src/thread.rs`): `INITIAL`, `new`, `get`, `next`.
- `claim_version` (`threads.rs`, privado) faz `UPDATE … WHERE mutation_version = ?` e sobe +1 por
  transação. Se a versão não bate, devolve `DbError::Conflict { thread, expected, actual }` e nada
  é gravado (D18).
- Toda escrita de thread, turno, mensagem ou fila recebe `expected`, e nenhuma devolve a versão
  nova. O runtime soma `next()` sozinho, lembrando que `deliver_queue` vazio não sobe, ou lê
  `db.thread(id)?.mutation_version` de novo.
- Runner: `Runner { id, kind: RunnerKind::Local, name, created_at }` (`trama-core/src/runner.rs`).
  `submit_prompt` e `send_now` gravam o runner local no turno, e não há outro tipo (D21).

### O que falta para gravar um turno em streaming

- **Não há atualização incremental de mensagem.** Só existe `INSERT` (`insert_messages`). Não há
  `update_message`, `replace_blocks` nem delete. O único `UPDATE messages` é a regravação de
  evolução (`content::rewrite`, privada). Hoje só dá para gravar a resposta inteira no fim, com
  `StreamEnd.content` ou `TurnEnd.content`, ou criar a API.
- **Fechar o turno não é atômico.** `append_message` exige turno aberto, então a ordem é
  `append_message(assistant)` e depois `advance_turn(final)`, em duas transações. Se o processo
  cair no meio, fica uma mensagem num turno que não terminou.
- **Não há API pública do turno aberto da thread** (`open_turn_id` é privado). Depois de
  `advance_turn` abrir o próximo turno pela fila, o runtime só o acha por `load_transcript` ou
  `thread_status`.
- **Não há recuperação de turno órfão.** Um turno que ficou `pending` ou `streaming` depois de um
  crash não tem listagem (`turns_ready_to_resume` só olha `waiting`).
- **Não há tabela da sessão ACP** (`session_id`, `cwd`, cursor), nem das decisões de permissão,
  nem de thread mãe e filha para os subagentes (G10). `threads` não tem `parent_id`.
- **O uso ao entrar em `waiting` se perde.** `hit_usage_limit` grava `usage = None`, e só o
  `advance_turn` seguinte grava o uso.

## 2. trama-llm (assíncrono, tokio)

### Provider, escolha de provider e modelo

| Item | Arquivo | O que faz |
|---|---|---|
| `trait Provider: Send + Sync { fn models(&self) -> ModelsFuture; fn stream(&self, Request, CancellationToken) -> EventStream; }` | `provider.rs` | `stream` não falha na chamada: tudo chega no `End`. Precisa de runtime tokio, porque faz `tokio::spawn`. |
| `Anthropic::new(key)`, `from_credentials(Arc<Credentials>)`, `with_base_url`, `with_retry`, `with_workspace`, `count_tokens(&Request)` | `anthropic/mod.rs` | Messages API por SSE. `count_tokens` tem timeout de 20 s (F12). |
| `OpenAi::new`, `from_credentials`, `without_websocket`, `with_env` | `openai/mod.rs` | Responses por WebSocket, com SSE de reserva. `TRAMA_DISABLE_OPENAI_WEBSOCKET` desliga o WebSocket (F23). |
| `ChatGptLogin::new(creds).provider()`, `GrokLogin::new(creds).provider()`, `Copilot::from_credentials` | `chatgpt.rs`, `grok/mod.rs`, `copilot/mod.rs` | Providers de assinatura (F18). |
| `Gemini`, `OpenRouter`, `OpenCode::{zen, go, from_credentials(Plan, creds)}` | `gemini/`, `openrouter.rs`, `opencode/` | Os outros providers da F17. |
| `CustomProvider::new(id, url, CustomApi)`, `from_preset(id, Preset)`, `with_credentials`, `with_api_key` | `custom.rs` | Endpoint próprio. `Preset::env_var()` dá a variável da chave. |
| `Model { id, display_name, context_window, max_output_tokens, thinking: ThinkingMode, efforts, default_effort, can_disable_thinking, betas, api }` | `catalog.rs` | Item do catálogo que `models()` devolve. `Model::thinking_with(effort)` e `thinking_off()` montam o `Thinking`. |

**Não há registry nem factory.** Nada transforma `ModelRef.provider_id` (texto) num `Provider`.
`credentials::ProviderId` tem os slots (`"anthropic"`, `"openai"`, …), mas `slot()` é privado e não
há `FromStr`. **Também não há modelo padrão:** o catálogo vem da listagem de cada provider (F24), e
o único id fixo está no teste real (`"claude-opus-5-5"` em `trama-llm/tests/anthropic_real.rs`).

### Request

`Request` (`provider.rs`): `model`, `system: Option<String>`, `messages: Vec<trama_core::Message>`,
`tools: Vec<ToolDefinition { name, description, input_schema }>`, `tool_choice: ToolChoice::{Auto, None}`,
`max_output_tokens: u32` (obrigatório, sem padrão), `thinking: Thinking::{Unrequested, Disabled,
Budget { tokens }, Adaptive { effort }}`, `thread: Option<ThreadId>` (reaproveita o WebSocket e entra
nos headers) e `intent: Intent::{Conversation, Summary, CommitMessage}` (decide o `x-initiator` do
Copilot, F33). `Request::new(model, messages, max)` e `estimated_input_tokens()` (bytes / 4).
Com `Budget` de 4096, `max_output_tokens` precisa passar de 4096 (F28).

### Do bloco do core ao request

`ApiRequest::from(Request)` (`api_request.rs`, privado) passa cada mensagem por
`trama_core::external::as_text`: cada sequência de blocos `External` vira um `Text`, e uma
sequência sem texto some. Depois, cada adapter serializa `Text`, `Thinking(Reasoning)`, `ToolUse` e
`ToolResult` no formato dele. Mensagens `Role::System` viram system no Anthropic, só com o texto
(`anthropic/mod.rs` `body`), e cada um dos outros adapters trata do seu jeito. O runtime achata
`Transcript.turns[*].messages` em `Vec<Message>`, e as mensagens já são do tipo que o `Request`
recebe.

### Stream e fim

- `EventStream` (`stream.rs`): `next().await` e `futures_core::Stream`. O último item é sempre
  `End`, e descartar o stream fecha a conexão.
- `StreamEvent` (`event.rs`): `MessageStart { id }`, `Text { index, text }`,
  `Thinking { index, text }`, `ThinkingDone { index, reasoning }`, `ToolUseStart { index, id, name }`,
  `ToolUseInput { index, input }` (parcial, só para mostrar), `ToolUseDone { index, id, name, input }`,
  `Usage(TokenUsage)` (acumulado, substitui o anterior), `Retrying { attempt, wait, failure }` e
  `End(StreamEnd)`.
- `StreamEnd { outcome, content: Vec<ContentBlock>, usage: Option<TokenUsage> }`. O `content` já
  vem montado (`content::Partial`) e, depois de um retry, só traz a tentativa nova. O `usage` soma
  o das tentativas descartadas (F32).
- `Outcome::{Completed { stop: StopReason }, Cancelled, Failed(Failure)}`.
- `Failure { category: FailureCategory, status: Option<u16>, message, retry_after, resume_at:
  Option<Timestamp> }` e `Failure::api_error()` (`API Error: …`, F09). Com `RateLimited` e
  `resume_at`, o runtime chama `Db::hit_usage_limit` (F04, D17).

### Cancelamento e retry

- `CancellationToken`, reexportado de `tokio_util`. Quando ele dispara, até durante a espera do
  retry, o stream termina `Cancelled`, com o parcial e o uso, sem abort ao provider (F07). A saída
  de cancelamento das tool calls pendentes é do M4 (`m3a-spec`, Out of Scope).
- `RetryPolicy` (`retry.rs`): `default()` (F03) e `never()`, aplicada por `with_retry` em cada
  provider. `Retrying` manda descartar o parcial mostrado. O aviso só aparece com `wait` de 3 s ou
  mais (F03, F21).

### Credenciais

| Item | Arquivo | O que faz |
|---|---|---|
| `credentials::Credentials::for_user()` | `credentials/mod.rs` | `~/.trama/credentials.enc`, cifrado com a chave do `Keychain` (só no macOS), mais as variáveis do processo e o `auth.json` do OpenCode. Abre o arquivo só na hora de usar. |
| `Credentials::new(dir, keys: impl KeySource)`, `with_env(lookup)`, `with_opencode_auth_files` | idem | Montagem injetável. |
| `resolve(&ProviderId)` → `Option<Resolved { credential, source: Source::{Environment, Stored, OpenCodeCli} }>`; `get`, `set`, `remove` | idem | A ordem é variável de ambiente, depois o arquivo guardado, depois o OpenCode (F19). |
| `ProviderId::env_vars()` | idem | `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`, `OPENCODE_GO_API_KEY`, `GH_COPILOT_TOKEN`/`GITHUB_COPILOT_TOKEN`. Custom pelo preset. |

Para ler a chave da variável de ambiente, há dois caminhos. Com
`Anthropic::from_credentials(Arc::new(Credentials::for_user()?))`, a variável passa na frente, e
sem chave o stream termina `Failed(Authentication)` (`request_credential.rs`). Com
`Anthropic::new(std::env::var("ANTHROPIC_API_KEY")?)`, nada do disco é lido. Num sistema que não é
macOS, o `Keychain` falha, mas a variável de ambiente continua valendo.

## 3. trama-acp (assíncrono)

| Item | Arquivo | O que faz |
|---|---|---|
| `install::Installer::new(root)` com `.install()`, `.current()`, `.update()` e `.prune()` → `Installation` | `install/mod.rs` | Registry, binário com SHA-256 ou npm (G05). **A raiz padrão não está decidida.** |
| `Installation::from_env()` (`TRAMA_CLAUDE_ACP_EXECUTABLE`), `Installation::start()` → `Agent` | `install/mod.rs` | Sobe o agente instalado. |
| `AgentCommand::{new, from_env, arg, env, envs}`, `Agent::start(cmd)`, `Agent::start_with(cmd, Deadlines)` | `command.rs`, `agent.rs` | Sobe o processo e negocia o v2. `ANTHROPIC_API_KEY` sempre fica de fora do ambiente (G06). |
| `login_shell_environment(&user_shell())` | `shell.rs` | O ambiente do login shell, para o `AgentCommand`. |
| `Agent::new_session(thread, checkout)` e `Agent::open_session(&SessionSetup)` → `Session` | `agent.rs` | `session/new` no checkout, com a config (G10). `SessionSetup::new(thread, checkout)` com `.workspace()`, `.home()` e `.config(id, ConfigSetting)`. |
| `Agent::resume_session(&setup, &SessionBinding)` | `agent.rs` | `session/resume`. Se a sessão sumiu ou o cwd mudou, abre uma sessão nova sem cursor (G07). |
| `Agent::session_options(checkout)`, `delete_session`, `auth_status`, `auth_updates`, `terminal_login(method)`, `restart_after_login`, `login`, `logout` | `agent.rs`, `auth.rs` | Modelos antes da sessão e login (G11). |
| `Session::prompt(impl Into<Prompt>, CancellationToken)` → `Result<TurnStream, PromptRefusal>` | `session.rs` | Manda o `session/prompt`. `Prompt::new(text).in_turn(turn_id, &transcript)` põe antes o handoff do que a sessão ainda não viu (`prompt::handoff`). **O prompt é só texto:** o runtime converte os `ContentBlock` da pessoa em `String`. |
| `Session::binding()` → `SessionBinding { session_id, cwd, cursor: Option<TurnId> }` | `setup.rs`, `session.rs` | **O que o runtime guarda.** O cursor avança quando o agente aceita um prompt `in_turn`. |
| `Session::{id, config_options, config_rejections, set_config, events, cancel_terminal, cancel_tool_call, cancel_subagent}` | `session.rs` | Config, eventos fora do turno e paradas pontuais. |

**Eventos do turno** (`turn.rs`): `TurnEvent::External(ExternalEvent)`,
`Child { session_id, event }` (subagente, para a thread filha), `Permission(PermissionRequest)`,
`Elicitation(ElicitationRequest)`, `ElicitationComplete { elicitation_id }`, `Withdrawn(RequestId)` e
`End(TurnEnd { outcome, content })`. `content` já traz os `ExternalEvent` aplicados (blocos
`External`). Fora de um turno, `Session::events()` → `SessionEvents`, com
`SessionEvent::{External, Child, Permission, Elicitation, ElicitationComplete, Withdrawn}` e
`replies()` (`session_events.rs`).

**Permissão e elicitation** (`requests.rs`): `PermissionRequest { id, session_id, title,
description, subject: Option<PermissionSubject::{ToolCall, Command}>, options:
Vec<PermissionOption { option_id, name, kind }> }`. `ElicitationRequest { id, session_id, tool_call_id,
message, mode: ElicitationMode::{Form { schema }, Url { .. }} }`. A resposta sai por
`TurnStream::replies()` → `Replies::permission(&id, PermissionAnswer::{Selected(option_id),
Dismissed})` e `Replies::elicitation(&id, ElicitationAnswer::{Accept(Option<Map>), Decline, Cancel})`.
Não há política automática (G12). Os pedidos pendentes são interrompidos no fim do turno.

**Cancelamento e fim:** o `CancellationToken` manda `session/cancel`, depois `session/close`, e
reinicia o agente se ele não fechar no prazo (G08). `Outcome::{Completed { stop }, Cancelled,
Failed(Failure { category, message })}`, com o mapeamento da G15. O `Failure` do ACP **não traz**
`resume_at` nem `TokenUsage`, e o limite de uso não leva a `waiting` (G08). O uso do ACP só chega
como `ExternalEvent::Usage { used, size, cost }`, que é contexto e não tokens do turno.

**O que o runtime guarda:** `SessionBinding` (`session_id`, `cwd`, `cursor`) por thread, os blocos
`External` da mensagem do turno, e as permissões e respostas se quiser registrá-las (G02, `m3b-spec`
Out of Scope). Nada disso tem tabela no `trama-db`.

## 4. trama-core (sem I/O)

| Item | Arquivo | O que faz |
|---|---|---|
| `Runner`, `RunnerKind::Local` | `runner.rs` | Só os dados do runner (D21). Não há lógica de execução. |
| `QueuedMessage { id, thread_id, seq, content, created_at }` | `queue.rs` | Um item da fila. |
| `HookEvent` (33), `UnknownHookEvent`, `StopFailureError::{for_failure, as_str}`, `TurnEndHook::{for_state, event}` | `hooks.rs` | Nomes dos hooks e a regra de qual hook o fim do turno dispara (F09, F10). O motor é do M4b. |
| `TurnState::{Pending, Streaming, Waiting { resume_at }, Completed { stop }, Cancelled, Failed { category, message, resume_at }}`, com `is_open`, `is_final`, `check_transition` e `after_usage_limit` | `turn.rs` | Máquina de estados (D12, D17). |
| `Turn`, `ModelRef`, `TokenUsage { input, output, cache_read, cache_write }`, `StopReason` (5), `FailureCategory` (16) | `turn.rs` | Os registros e os motivos (D14, D27, F08). |
| `Message { id, thread_id, turn_id, seq, role, content, created_at }`, `Role`, `ContentBlock::{Text, Thinking(Reasoning), ToolUse, ToolResult, External(ExternalBlock)}`, `Reasoning::{Plain, Anthropic, AnthropicRedacted, Responses, Gemini}`, `MessageContent` (v4) | `message.rs` | O transcript em blocos (D22). |
| `Thread`, `ThreadStatus::derive`, `MutationVersion` | `thread.rs` | Thread e versão. |
| `Clock`, `SystemClock`, `Timestamp::{from_millis, as_millis}` | `time.rs` | O relógio que o `Db::open` recebe. |
| `external::apply(&mut Vec<ContentBlock>, ExternalEvent)` | `external/event.rs` | Aplica uma atualização do agente aos blocos do turno: junta pedaços de mensagem por `message_id`, faz patch dos cards de tool call, terminais, plano, compactação, subagente e estado da sessão. O `trama-acp` já chama essa função e entrega o `TurnEnd.content` pronto. |
| `external::as_text(&[ContentBlock])` → `Cow<[ContentBlock]>` | `external/render.rs` | Converte cada sequência de blocos `External` num `Text` para o provider ler. Inclui mensagens do agente, cards de tool, com input, output, terminal e diff, e o plano. Deixa de fora pensamento, mensagens da pessoa, avisos e estado. |
| `ExternalEvent`, `ExternalBlock`, `SessionId`, `TerminalId`, `ToolCallId` e os tipos dos cards | `external/mod.rs`, `external/id.rs` | O formato do conteúdo externo (G03). |

## 5. trama-sync

O runtime entra por `trama-db`: `Db::sync_checkout(checkout)` → `Synced { timeline, warnings:
Vec<SyncWarning> }` (`trama-db/src/sync.rs`). A função importa o disco para a linha do tempo montada
e depois exporta. No primeiro sync, cria a árvore e monta a linha do tempo principal. Também
sincroniza os checkouts dos repositórios internos (E26). `SyncWarning` pode ser `NotWritable`,
`RepositoryNotWritable`, `Postponed` ou `RepositorySkipped`. Depois de um turno ACP, que grava direto
no checkout (G04), o runtime chama essa função. O watcher é do runtime (E06). Outras APIs:
`Db::mounted_timeline`, `checkout_trees`, `fork_timeline`, `mount_availability` e `mount_timeline`,
`merge_availability` e `merge_timeline`, e `tree_from_git_revision`. O crate `trama-sync`
(`lib.rs`: `Tree`, `import`, `export`, `check_writable`, `Pack`) não conhece o banco e o runtime não
precisa usá-lo direto.

## 6. Ferramentas (tools)

Para turnos de provider não existe nada além do contrato:

- Há o `ToolDefinition` e o `ToolChoice` do request, o `StreamEvent::ToolUse*` e o
  `ContentBlock::ToolUse`/`ToolResult`, e o `StopReason::ToolUse`. O `tool_use.rs` só monta e
  repara o JSON do input (F14).
- Não há tool definida, executor, sandbox, política de permissão nem loop de tool use. O `jg`
  confirmou: a única permissão do repositório é a do ACP, que o próprio agente pede.
- Quando o modelo para com `tool_use`, alguém precisa rodar a tool, gravar um `ToolResult` como
  `user`, entregar a fila na pausa (`deliver_queue`) e mandar o request seguinte. Tudo isso é do M4.

## 7. Pontes async/sync existentes

- Entre `trama-db` e o código async, nenhuma (F15 deixou para o M4). O `Db` é `Send` e não é
  `Sync`: o M4 precisa de uma thread dona do `Db` com um canal, ou de `Mutex<Db>` com
  `spawn_blocking`.
- `trama-llm`: `tokio::task::spawn_blocking` em `credentials/mod.rs` (`optional_api_key`),
  `login/mod.rs`, `login/session.rs` e `copilot/login.rs`, para ler e gravar o arquivo de
  credenciais, que é síncrono.
- `trama-acp`: `spawn_blocking` em `install/binary.rs` (`unpack`).
- Os dois crates async exigem runtime tokio e fazem `tokio::spawn`. O `rt-multi-thread` só aparece
  em dev-dependencies (do `trama-acp`).

## 8. Lacunas que o M4 precisa preencher

1. Caminho padrão do banco e quem o resolve (talvez `~/.trama/trama.db`).
2. Ponte entre o `Db` e o tokio: dono único em thread própria, ou `Mutex` com `spawn_blocking`.
3. Registry de providers: de `ModelRef.provider_id` para `Box<dyn Provider>`, com credenciais.
4. Modelo padrão, `max_output_tokens` padrão (com thinking, acima de 4096) e system prompt.
5. Gravação do turno em streaming: API de update de mensagem, ou gravar só no fim.
6. Fechamento atômico do turno (mensagem final mais estado) e a contagem da `mutation_version`.
7. API pública do turno aberto da thread e recuperação de turno órfão depois de crash.
8. Ligar o `Outcome`: `RateLimited` com `resume_at` vai a `hit_usage_limit`, e os outros a `advance_turn`.
9. Agendador da retomada automática (D17) e a setting `auto_resume`.
10. Loop de tools: definições, executor, permissão, `ToolResult` e saída de cancelamento (F07).
11. Entrega da fila nas pausas (`deliver_queue`) e o turno seguinte aberto pela fila.
12. Persistência ACP: `SessionBinding` por thread, thread filha por subagente e decisões de permissão.
13. Resposta a permissão e elicitation no CLI, sem política automática (G12, G13).
14. Raiz da instalação do Claude Agent e `sync_checkout` depois do turno ACP (G04).
15. Uso de tokens do turno ACP (o fim não traz) e o registro do modelo quando ele muda por config.

## 9. Dependências do workspace para um CLI

`[workspace.dependencies]` em `Cargo.toml`:

- **Não há** `clap`, `anyhow`, `tracing-subscriber`, `dirs` nem `ctrlc`/`signal-hook`. O
  `anyhow` aparece no `Cargo.lock`, mas só como dependência transitiva.
- Servem ao CLI: `tokio` (sem features no workspace, cada crate liga as suas; o CLI vai precisar de
  `rt-multi-thread` ou `rt`, `macros` e `signal`), `tokio-util` (`CancellationToken`),
  `futures-core` e `futures-util`, `serde` e `serde_json`, `thiserror`, `tracing` (sem subscriber),
  `uuid` e `tempfile` (para testes).
- O CLI vai passar pelos lints do workspace, rodados com `-D warnings`: `print_stdout`,
  `print_stderr` e `exit` estão em `warn`, junto com `unwrap_used`, `expect_used` e
  `missing_debug_implementations`. Escrever na saída pede `std::io::Write` ou um `#[allow]` com
  motivo, e o código de saída sai de `ExitCode` devolvido pelo `main`, não de `process::exit`.
- O único binário que existe hoje é o `trama-acp-fake-agent` (`trama-acp/tests/support/fake_agent.rs`).
  Não há crate de app nem `main.rs`.
