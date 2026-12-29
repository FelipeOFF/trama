//! O motor do Trama: executa os turnos das threads (H01).
//!
//! Um [`Runtime`] abre o banco de uma [`Instance`] e é o dono único dele: a conexão fica numa
//! thread própria, e o código async fala com ela por mensagens. O runtime resolve o workspace de
//! um diretório, abre threads ou manda o prompt a uma que já existe e executa os turnos delas
//! contra o provider, gravando o parcial da resposta enquanto ela chega (H20) e o fim do turno
//! numa transação só. O prompt de sistema é montado no início de cada turno, com as instruções
//! pessoais e as do projeto relidas do disco (H16, H30). O runtime também lista as threads de um
//! workspace e lê o transcript delas.
//!
//! O [`auth::Auth`] cuida das credenciais e dos logins da instância sem abrir o banco: as chaves
//! de API, os logins por assinatura e o Claude Agent. A chave de cifra das credenciais fica no
//! keychain, ou no [`KeyFile`] que [`KEY_FILE_VAR`] aponta. O [`secrets::Secrets`] cuida do cofre
//! de segredos com nome, cifrado com a mesma chave, e o runtime redige os valores dele no
//! conteúdo da thread que grava.
//!
//! O turno de provider anda em rodadas (H04, H28): o modelo pede as tools nativas, que rodam
//! assim que o input de cada uma fecha, e recebe os resultados no request seguinte, até parar
//! sem pedir tool. Um limite de uso com horário de volta deixa o turno em `waiting` até o horário,
//! e ele retoma sozinho nele, salvo com a retomada automática desligada nas settings (H07, D17).
//! Cancelar o turno dá a cada tool que roda a saída de cancelamento (H22). Perto do limite de
//! contexto do modelo, a thread é compactada (H18): pela compactação nativa na Anthropic e na
//! `OpenAI`, por um resumo nos outros providers. Com `compaction.method` em `jev` nas settings, o
//! Jev, o fast-jev-compaction portado no `trama-jev`, compacta em qualquer provider, tirando as
//! tool calls antigas que não importam mais, e o método da referência só vale quando ele não
//! compacta (H25). O marcador da compactação fica no turno, e o transcript guardado não muda (H27).
//!
//! O runtime reserva no banco cada turno que executa e renova a reserva enquanto ele anda (H10);
//! um turno aberto com a reserva vencida, como o de um processo que morreu, é encerrado por quem o
//! encontra ([`Runtime::close_expired_turn`]).
//!
//! O prompt mandado a uma thread com turno aberto entra na fila dela ([`Sent::Queued`]), e quem
//! executa o turno a lê no começo dele e entre rodadas (H08, H21). O que sobra na fila no fim do
//! turno abre o próximo, que o mesmo runtime executa até a thread ficar sem turno aberto (D15); o
//! turno da fila de um processo que parou é assumido por quem encerra o turno vencido dele.
//! [`Runtime::send_now`] cancela o turno aberto e abre um com a fila e o prompt (D16).
//!
//! Cada turno em execução tem um [`TurnHandle`]: os [`TurnEvent`]s chegam por ele enquanto o
//! turno anda, e o [`TurnOutcome`] sai dele no fim. O CLI e a UI são clientes desta API.
//!
//! A cada envio, inclusive o que só entra na fila e o enviar agora, um pedido em paralelo com o
//! turno gera o título da thread e o [`ThreadMetadata`] dela (H19), no modelo do envio ou, num
//! provider sem pedido auxiliar, no modelo padrão. [`Runtime::wait_titles`] espera os pedidos em
//! andamento; uma falha deles não muda o turno. A thread de um agente externo, o Claude Agent ou
//! um declarado nas settings, fica com o título que o agente manda, e o turno de uma thread filha
//! não é um envio.
//!
//! O turno roda em qualquer provider da M3a (H02), no modelo que o [`Prompt`] pede, no da thread,
//! no das [`Settings`] do workspace ou no padrão do catálogo do primeiro provider com credencial
//! (H17, H51), com o limite de saída e o thinking que o catálogo do provider dá ao modelo.
//!
//! Os arquivos de settings são conferidos ao ser lidos contra o [`SettingsSchema`], o mesmo
//! `settings.schema.json` publicado para a pessoa e para o agente (H44), e
//! [`Runtime::check_settings`] confere os arquivos e as settings mescladas sem rodar turno. No
//! turno de provider, o modelo lê e muda as settings pela tool `trama_settings` (H45), que confere
//! cada mudança do mesmo jeito antes de gravar o arquivo.
//!
//! O prompt de sistema do turno de provider lista as skills das pastas pessoais e do projeto de
//! [`SKILL_DIRECTORIES_SETTING`], com nome, descrição e origem, dentro de
//! [`SKILL_LISTING_BUDGET_SETTING`] da janela do modelo, e o modelo carrega uma pela tool `skill`,
//! que grava a invocação na thread (I10, I22 e I53 do grill do M4b). [`Runtime::skills`] mostra o
//! catálogo que um turno num diretório veria, com o que está errado nos `SKILL.md`.
//!
//! Uma mudança nos arquivos de settings vale na hora no processo, venha ela da `trama_settings`,
//! das tools de edição, do terminal ou da pessoa (H53): cada rodada do turno de provider relê as
//! settings, e o turno de agente que a fila abre sobe de novo o agente declarado cuja declaração
//! mudou. Um arquivo que muda para uma versão que não vale deixa o processo com a última versão
//! válida dele, e o turno avisa em [`TurnEvent::SettingsRejected`]; uma edição do modelo que deixa
//! as settings com problemas os recebe no resultado da tool.
//!
//! O Claude Agent é um provider próprio, [`CLAUDE_AGENT`], cujo modelo é a config option de
//! modelo da sessão: o agente externo roda o turno inteiro pelo ACP. As settings declaram outros
//! agentes ACP em [`AGENTS_SETTING`] (`agents.<id>`), com o comando, os argumentos e o ambiente
//! extra de cada um, e `<id>/<modelo>` roda o turno neles, no ACP v2 ou no v1 (H35); o Trama não
//! os instala. Um processo de cada agente por runtime atende as threads, cada uma com a sua
//! sessão, retomada nos turnos seguintes; no ACP v1, cada reabertura abre uma sessão nova com o
//! transcript que ela não viu. O conteúdo externo
//! chega em [`TurnEvent::External`], e os pedidos do agente, em [`TurnEvent::Permission`] e
//! [`TurnEvent::Elicitation`], com o jeito de respondê-los; sem resposta, vão como `cancelled`.
//! Cada subagente do agente trabalha numa thread filha, ligada à thread mãe (H11): o trabalho dele
//! chega em [`TurnEvent::Child`] e fica gravado no transcript da filha, e
//! [`Runtime::thread_tree`] mostra a árvore de threads mãe e filhas.
//!
//! No turno de provider, os servidores MCP de [`MCP_SETTING`] (`mcp.servers`), stdio ou por
//! Streamable HTTP, e, com as fontes do Claude Code ligadas, os do `~/.claude.json`, do `.mcp.json`
//! e dos plugins habilitados conectam em paralelo quando o runtime começa a thread, sem segurar o
//! primeiro request, e o modelo acha as tools deles por `search_mcp_tools` e as chama por
//! `invoke_mcp_tool` (I26, I27). [`Runtime::mcp_servers`] mostra os que valem num diretório, com a
//! fonte de cada um. Os processos morrem
//! com o runtime, e as imagens dos resultados ficam em [`Instance::thread_files`]. A mesma busca
//! acha `list_mcp_resources` e `read_mcp_resource`, com que o modelo lê os resources dos
//! servidores (I45). Um `@servidor:protocolo://caminho` no prompt, em qualquer thread, anexa o
//! resource lido do servidor antes de o prompt ser gravado, e um resource que não pôde ser lido
//! recusa o prompt com [`RuntimeError::ResourceRefused`] (I39). Um `/servidor:prompt args` no
//! começo do prompt invoca o prompt MCP desse servidor, com os argumentos nos campos dele, e um
//! que não expande recusa o prompt com [`RuntimeError::McpPromptRefused`] (I36). Uma pergunta de
//! um servidor no meio de uma chamada passa pelos hooks `Elicitation` e `ElicitationResult` e chega
//! a quem lê o turno em [`TurnEvent::McpElicitation`]; sem resposta, vai como `decline` (I37). Nos
//! hooks, uma chamada a
//! `invoke_mcp_tool` aparece como `mcp__<servidor>__<tool>`, e o matcher casa também os outros
//! nomes de um servidor deduplicado; um hook `mcp_tool` chama a tool de um servidor da thread, e
//! fora de uma rodada, como no `UserPromptSubmit`, os servidores começam a conectar para ele
//! (I03, I26, I35).
//!
//! A thread é a sessão dos hooks: o `session_id` é o id dela, e o `transcript_path` aponta para
//! [`Instance::transcript`], um JSONL no formato do Claude Code que o processo que executa a thread
//! acrescenta com as mensagens gravadas (I08, I20). No turno de provider, o `SessionStart`
//! dispara quando o processo começa a executar a thread e depois de cada compactação, e o
//! contexto dos hooks entra no request seguinte (I40). [`Runtime::close`] fecha o runtime com o
//! `SessionEnd` de cada thread que ele executou, e [`Runtime::delete_thread`] apaga a thread com o
//! JSONL e os arquivos dela.
//!
//! O crate é assíncrono, sobre tokio: o runtime precisa ser aberto e usado dentro de um runtime
//! tokio.
//!
//! O `@` do prompt também cita ambientes e arquivos (J04, J30, J32). O nome exato de um ambiente
//! cadastrado, ou o `@localmachine`, vira o link `trama://env/<nome>`; um caminho exato do checkout,
//! ou o final de caminho de um arquivo só, vira o link `worktree://<id>/<caminho>`, que o modelo
//! recebe sem o conteúdo e o agente ACP recebe também como `resource_link`; `@env:` e `@file:`
//! forçam o tipo. Um `@x` ambíguo recusa o prompt com [`RuntimeError::AmbiguousReference`], e um
//! forçado sem correspondência, com [`RuntimeError::UnknownEnvironmentReference`] ou
//! [`RuntimeError::UnmatchedFileReference`]. O índice dos caminhos de cada checkout fica em memória
//! no processo, respeita o `.gitignore` e é montado em segundo plano, sem segurar um prompt que não
//! cita arquivo. [`Runtime::resolve_references`] resolve um prompt sem enviá-lo, e
//! [`Runtime::search_files`] é a busca fuzzy do seletor do `@`.

mod acp_turn;
mod agent_overlay;
mod agent_requests;
mod agent_sign_in;
mod agent_terminals;
mod agent_title;
mod agents;
mod assets;
mod attached_projects;
mod attachments;
pub mod auth;
mod auxiliary;
mod bridge;
mod cache_break;
mod checkout_path;
mod checkout_threads;
mod children;
mod claude_agent;
mod claude_overlay;
mod clone_project;
mod comments;
mod compaction;
mod config_change;
mod credentials;
pub mod delta_import;
mod disk_state;
mod draft;
pub mod environments;
mod error;
mod external_edits;
mod external_redaction;
mod file_index;
mod file_pane_states;
mod fork;
mod gemini;
mod git;
mod highlights;
mod hook_mcp;
mod hook_model;
mod hook_secrets;
mod hooks;
mod imported_model;
mod inbox;
mod instance;
mod instance_events;
mod instruction_hooks;
mod instructions;
pub mod ipc;
mod isolation;
mod known_agents;
mod land;
mod language_extensions;
mod lease;
mod line_authors;
mod local_servers;
mod login_shell;
mod machine;
mod machine_sampler;
mod mcp;
mod mcp_elicitation;
mod mcp_prompt;
mod mcp_servers;
mod mention_links;
mod model;
mod model_catalog;
mod model_switch;
mod nested;
mod open_requests;
mod options;
mod owner;
mod palette_ask;
mod plugins;
mod pricing;
mod projection;
mod prompt_submit;
mod provider_keys;
mod provider_turn;
mod providers;
mod recorder;
mod redaction;
mod references;
mod reload;
mod repeat_guard;
mod reply;
mod round;
mod runtime;
pub mod secrets;
mod session;
mod settings;
mod settings_check;
mod skill_command;
mod skills;
mod state_block;
mod stop_hook;
mod stream_redaction;
mod subagent_control;
mod subagent_models;
mod subagent_profiles;
mod subagent_queue;
mod subagents;
mod system_prompt;
mod terminals;
mod thread_diff;
mod thread_diff_stats;
mod trama_exclude;
pub use thread_diff::{
    DiffError, FileDiff, FileStatus, LineCounts, LineOp, NoDefaultBranch, ProjectDiff, Side,
    ThreadDiff, file_diff,
};
pub use thread_diff_stats::{BranchStats, BranchStatsPass, BranchStatsRead};
pub use trama_core::DiffBase;
pub use trama_exclude::IGNORE_TRAMA_DIR_SETTING;
mod thread_settings;
mod thread_tags;
mod thread_title;
mod threads;
mod tool_batch;
mod tools;
mod trama_help;
mod transcript;
mod turn;
mod turn_end;
mod turn_summary;
mod turn_versions;
mod usage;
mod usage_report;
mod virtual_workspace;

#[cfg(test)]
extern crate self as trama_runtime;

#[cfg(test)]
mod round_tests;

pub(crate) use trama_tools::regular_file;

pub use agent_requests::{ElicitationPrompt, PermissionPrompt};
pub use agent_sign_in::AgentSignIn;
pub use agent_terminals::{MAX_RUNNING as MAX_BACKGROUND_TERMINALS, terminal_update};
pub use agents::SECTION as AGENTS_SETTING;
pub use assets::IMAGE_UNREADABLE;
pub use attached_projects::AttachableProject;
pub use auxiliary::{
    GLOBAL as FAST_MODEL_GLOBAL, PARENT_MODEL as FAST_MODEL_PARENT,
    UNAVAILABLE as FAST_MODEL_UNAVAILABLE, fast_model,
};
pub use claude_agent::PROVIDER as CLAUDE_AGENT;
pub use clone_project::{CLONE_DIR_SETTING, CloneTarget, repository_name};
pub use compaction::{
    AUTOMATIC_SETTING as AUTOMATIC_COMPACTION_SETTING, CompactNowRefusal, ContextBreakdown,
    ContextUsage, JEV_SETTING, METHOD_SETTING as COMPACTION_METHOD_SETTING,
};
pub use credentials::{KEY_FILE_VAR, KeyFile};
pub use error::RuntimeError;
pub use fork::REVIEW_PROMPT;
pub use highlights::NewHighlight;
pub use hooks::{
    ALLOWED_HTTP_HOOK_URLS_SETTING, CLAUDE_CODE_SETTING, DISABLE_ALL_HOOKS_SETTING, HOOKS_SETTING,
    HTTP_HOOK_ALLOWED_ENV_VARS_SETTING, HookList,
};
pub use inbox::{INBOX_PAGE, InboxId, InboxNotification, InboxPage, InboxSubject};
pub use instance::Instance;
pub use instance_events::InstanceEvent;
pub use isolation::tool::{ConfirmationPrompt, NAME as MERGE_CHECKOUT_TOOL};
pub use isolation::{
    Ahead, CheckoutListing, CheckoutMode, GitMerge, ISOLATED_CHECKOUT_DIR_SETTING,
    ISOLATED_IDLE_DAYS_SETTING, Isolated, Left, MergeReport, NEW_THREAD_CHECKOUT_SETTING,
    PERMISSIONS_ALLOW_SETTING, PieceLabel, PieceLeft, PieceMerge, PieceOutcome, Pruned,
    STARTING_BRANCH_SETTING, Unmerged, UnmergedSeal,
};
pub use known_agents::{AdapterState, AgentState, KNOWN_AGENTS, KnownAgent, LoginState};
pub use land::{BUILTIN_LAND_SKILL, CREATE_MERGE_SKILL_PROMPT, LandFork, MergeSkill};
pub use language_extensions::{
    DEFAULT_URL as DEFAULT_LANGUAGE_EXTENSIONS_URL, LanguageExtension, LanguageExtensionError,
    URL_SETTING as LANGUAGE_EXTENSIONS_URL_SETTING,
};
pub use local_servers::{LocalServerState, LocalServerStatus};
pub use login_shell::{DEFAULT_LOGIN_SHELL_TIMEOUT, login_shell_timeout};
pub use machine_sampler::{
    FileSampler, MACHINE_SAMPLE_FILE_VAR, MachineSample, MachineSampler, SystemSampler,
};
pub use mcp::{DISABLED_MCPJSON_SERVERS_SETTING, McpList, SECTION as MCP_SETTING};
pub use mcp_elicitation::McpElicitationPrompt;
pub use mcp_servers::McpTest;
pub use mention_links::{THREAD_LINK, documentation_mention, thread_mention};
pub use model::{
    ChosenModel, DEFAULT_MODEL, DEFAULT_PROVIDER, MODEL_SETTING, ModelSource, ModelSpec,
    ModelSpecError,
};
pub use model_catalog::{
    AGENT_CONFIGURED_MODEL, CatalogModel, CatalogSource, ModelCatalog, ModelEfforts,
    ThreadDefaultModel,
};
pub use open_requests::{OpenRequest, PersonRequest, RequestKey};
pub use options::Options;
pub use palette_ask::NO_MODEL as NO_MODEL_AVAILABLE;
pub use palette_ask::{PaletteAnswer, PaletteCommand};
pub use plugins::ENABLED_PLUGINS_SETTING;
pub use pricing::{ModelPrice, PriceOrigin};
pub use provider_keys::ProviderKey;
pub use provider_turn::AUTO_RESUME_SETTING;
pub use providers::{
    is_builtin as is_builtin_provider, preset_from_setting, preset_provider_id, preset_setting,
    source_name,
};
pub use references::{References, exact_file_mention};
pub use runtime::{Runtime, WorkspaceOpened};
pub use settings::{
    SCHEMA as SETTINGS_SCHEMA, Scope as SettingsScope, Settings, SettingsError, SettingsSchema,
};
pub use settings_check::SettingsCheck;
pub use skills::{
    DIRECTORIES_SETTING as SKILL_DIRECTORIES_SETTING,
    LISTING_BUDGET_SETTING as SKILL_LISTING_BUDGET_SETTING,
};
pub use state_block::is_context_notice;
pub use stop_hook::MAX_STOP_CONTINUATIONS_SETTING;
pub use subagent_control::{SEND_AGENT_MESSAGE, STOP_SUBTHREAD, agent_message};
pub use subagent_models::{LIST_SUBAGENT_MODELS, REQUESTED_MODEL_UNAVAILABLE, SubagentModel};
pub use subagent_profiles::{
    MAX_PROFILES, OVERRIDE_SETTING as SUBAGENT_OVERRIDE_SETTING,
    PROFILES_SETTING as SUBAGENT_PROFILES_SETTING, Profile, ProfileCheckout, Profiles, REVIEWER,
    SCOUT, WORKER,
};
pub use subagent_queue::{
    MAX_PER_THREAD_SETTING as SUBAGENT_MAX_PER_THREAD_SETTING,
    MAX_TOTAL_SETTING as SUBAGENT_MAX_TOTAL_SETTING, SPAWNING_PAUSED,
};
pub use subagents::{
    AGENT_STOPPED, AUTOMATIC_POLICY, DELEGATION_SETTING, Delegation, ISOLATION_INTERRUPTED,
    NO_FINAL_MESSAGE, NativeSubagent, ON_REQUEST_POLICY, SPAWN_SUBTHREAD, STOPPED_BY_USER,
    SpawnRequest, SpawnStatus, Spawned, spawn_result, subagent_update,
};
pub use terminals::{
    AgentTerminal, AgentTerminalStatus, LocalPty, PtyChannels, PtyCommand, PtyHost, PtyInput,
    SHELL_SETTING as TERMINAL_SHELL_SETTING, TerminalId, TerminalInfo, TerminalOutput,
    TerminalProjects, TerminalSize,
};
pub use threads::{
    InstanceThreads, Progress, ThreadSummary, ThreadTree, WaitingOn, WorkspaceThreads,
};
pub use tools::settings_file::edit as edit_settings_file;
pub use tools::{MAX_TERMINAL_TIMEOUT_SETTING, SANDBOX_SETTING};
pub use trama_acp::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, PermissionAnswer, PermissionKind,
    PermissionOption, PermissionRequest, PermissionSubject, ReplyError, RequestId,
    elicitation_form, login_shell_environment, login_shell_environment_within, user_shell,
};
pub use trama_core::{CompactionMethod, ThreadMetadata};
pub use trama_db::AgentOptionValue;
pub use trama_db::NotificationId;
pub use trama_db::ThreadOrder;
pub use trama_db::{
    CheckoutThread, ChildKind, DbError, ForkKind, Member, MemberRefusal, MemberWarning,
    OpenWarning, Opened, SyncWarning, Transcript, TurnRecord,
};
pub use trama_db::{
    FileContent, LastTurnMissing, LineAuthor, LineWriter, SeenFile, SeenMark, TurnFile,
};
pub use trama_db::{TagNameRefusal, ThreadTags};
pub use trama_extensions::{Catalog as SkillCatalog, Skill, SkillProblem, SkillSource};
pub use trama_extensions::{
    Headers as McpHeaders, HookCatalog, HookOrigin, McpEndpoint, McpOrigin, McpServer, Plugin,
    PluginOption, PluginProblem, Plugins, SourcedHook,
};
pub use trama_fuzzy::{Match as FileMatch, PathIndex};
pub use trama_llm::custom::Preset as CustomPreset;
pub use trama_llm::pricing::Rates as PriceRates;
pub use trama_llm::{CancellationToken, Effort};
pub use turn::{Prompt, Sent, TurnCancellation, TurnEvent, TurnHandle, TurnOutcome};
pub use usage::UsageGaps;
pub use usage_report::{
    CostQuality, PeriodCost, UsageGroup, UsageGrouping, UsageReport, UsageTotals,
};
pub use virtual_workspace::{MEMBERS_SETTING, VirtualWorkspace};
