# M3b — ACP como backend de agente externo no app de referência

Data: 2026-11-17

Escopo: comportamento observável no binário analisado em `~/Projects/delta/`, mais a documentação oficial do ACP e o crate Rust. A ADR 0001 vale aqui também: o binário é referência de comportamento, não de estrutura. Estas notas complementam a seção 2 de `docs/research/m3-reference-auth-transports.md` (allowlist com `claude-acp`, instalação, auth pelo agente, tamanho da superfície) e não repetem o que já está lá.

Convenções:

- Caminhos de evidência são relativos a `~/Projects/delta/decompiled/`, no formato `arquivo:linha — símbolo`.
- `delta-app@0x…` é um endereço lido direto em `/Applications/Delta.app/Contents/MacOS/delta-app`, só leitura (`offset = addr − 0x100000000`). `strings@0x…` é o mesmo endereço no dump de strings.
- No corpus, `*Trama` corresponde a `*Delta`. As strings do binário aparecem com `Delta`/`DELTA_`; cito como estão no binário. Nos nomes do corpus, `TRAMA_CLAUDE_ACP_EXECUTABLE` é `DELTA_CLAUDE_ACP_EXECUTABLE` no binário.
- Também li, só leitura, a instalação local do agente em `~/Library/Application Support/Delta/acp/` (registry em cache, `installation.json`, `update-check.json`) e o bundle do `claude-agent-acp` instalado ali.
- `jg` serviu pouco: numa subárvore (`_acp_harness`) devolveu 10 arquivos só com localização, sem trecho; na raiz já tinha falhado antes. A busca foi feita com o índice de nomes do scratchpad, `rg`, strings do binário e o grafo de chamadas.

---

## 0. Achado que muda o resto: a referência fala ACP **v2 (draft)**

**Resposta.**
- O app usa o crate `agent-client-protocol` **5.2.0** com `agent-client-protocol-schema` **1.17.0**, com o feature `unstable_protocol_v2`. Todos os tipos usados são `agent_client_protocol_schema::v2::*`, e o handshake manda `protocolVersion: 2`.
- O v2 é **draft**. Foi publicado em 20/07/2026, com schemas em releases `schema-v2.0.0-alpha.N`, e o próprio site diz que "various pieces can, and will, change before stabilization".
- O v2 muda o contrato em relação ao v1 documentado em `agentclientprotocol.com/protocol/overview`:
  - Some todo o lado cliente de `fs/*` e de `terminal/*`. Os terminais passam a ser do agente e só são exibidos pelo cliente.
  - `session/load` vira `session/resume` com `replayFrom`. `authenticate`/`logout` viram `auth/login`/`auth/logout`.
  - `session/set_mode` vira `session/set_config_option`.
  - A resposta de `session/prompt` devolve `messageId`, e o fim do turno chega por `state_update` com `idle` e `stopReason`.
- A referência **exige** v2. Há a mensagem "ACP agent doesn't support protocol version 2 (selected: …, supported: …)" e a mensagem de UI "… doesn't support the protocol version this version of Delta uses". O crate tem uma camada `protocol_compat` v1↔v2, mas o app recusa agente que não negocie v2.
- Estado atual dos crates (crates.io, 17/11/2026):
  - `agent-client-protocol` **5.3.0** (14/11/2026) adota o schema **1.18.0**.
  - A lista de features do 5.3.0 não traz mais `unstable_protocol_v2`, que existia até o 5.2.0. Pelo changelog, o 5.3.0 organiza módulos `v1`/`v2` versionados.
  - O schema 1.18.0 ainda tem `unstable_protocol_v2`.
- O adaptador instalado (`claude-agent-acp` 0.107.0) fala v1 e v2: tem `CLAUDE_AGENT_ACP_PROTOCOL=v1|v2|auto` e strings de `replayFrom`, `state_update` e `tool_call_content_chunk`.

**Confiança.** Alta para v2 e para as versões dos crates. Média para o status exato do v2 no crate 5.3.0, porque o changelog não menciona o feature.

**Evidência.**
- `strings@0xb6a4028` e seguintes: caminhos `…/agent-client-protocol-5.2.0/src/…` (109 ocorrências). `strings@0xb6a805b`: `…/agent-client-protocol-schema-1.17.0/…`.
- `symbols/agent_client_protocol_schema-api.txt` — só tipos `v2::*`.
- `delta-app@0xb6a4b6c` — "ACP agent doesn't support protocol version 2 (selected: ". `delta-app@0x9fe3547` — "doesn't support the protocol version this version of Delta uses…".
- `symbols/agent_client_protocol-api.txt` — `protocol_compat::imp::ProtocolCompat`, `InitializeOutcome`, `UnsupportedProtocolVersion::requires_newer_client`.
- https://agentclientprotocol.com/protocol/v2/migration — tabela v1→v2 inteira.
- https://agentclientprotocol.com/announcements/acp-v2-draft — "v2 is a Draft", 20/07/2026.
- `https://crates.io/api/v1/crates/agent-client-protocol` e `…/agent-client-protocol-schema` — versões e features.
- https://github.com/agentclientprotocol/rust-sdk/releases — 5.3.0: "adopt schema 1.18.0…". 5.2.0: "adopt schema 1.17.0 and add unstable_session_options".

---

## 1. Métodos usados, dos dois lados

**Resposta.**
- **Cliente → agente.** A lista de nomes de método do app tem exatamente:
  - `initialize`;
  - `auth/login`, `auth/logout` e `auth/status`;
  - `session/new`, `session/resume`, `session/prompt`, `session/cancel` (notificação), `session/close`, `session/delete`, `session/options` e `session/set_config_option`;
  - `terminal/cancel` e `tool_call/cancel`;
  - `$/cancel_request` (cancelamento de request pendente no nível do protocolo).
- Os métodos do v1 nunca aparecem: `authenticate`, `session/load`, `session/set_mode` e `session/set_model`. `session/list` também não aparece.
- **`initialize`.**
  - Envia `info` = `{name: "delta", title: "Delta", version: "0.26.1"}` e `protocolVersion: 2`.
  - Em `capabilities` só existem os campos do v2 cliente: `auth` (`auth.terminal`) e `elicitation` (`form`, `url`). Os dois são preenchidos no handshake.
  - Não há `fs` nem `terminal`, que foram removidos no v2.
- **Agente → cliente.**
  - O cliente registra handler tipado só para `session/request_permission` (`RequestPermissionRequest`) e `elicitation/create` (`CreateElicitationRequest`).
  - Todas as notificações chegam por um handler não tipado: `session/update`, `elicitation/complete` e o status de auth (`AuthStatusUpdateNotification`, mais um formato legado).
  - Não há handler para `fs/read_text_file`, `fs/write_text_file` nem `terminal/*`.
- **Capabilities do agente que o app consulta.** `session.delete`, `session.options` (`supports_session_options`), `session.systemPrompt` (`check_system_prompt`), config inicial no `session/new` (`check_initial_config`), `session.additionalDirectories`, `auth.status` e `session.mcp.http`.
- **Versão do schema.** Crate 5.2.0, schema 1.17.0, protocolo v2 draft.

**Confiança.**
- Alta para a lista de métodos e para a ausência de fs/terminal.
- Média para o conteúdo exato de `capabilities`: os dois `Option` são preenchidos com sentinelas, mas não decodifiquei bit a bit quais subcampos ficam `{}`. A inferência (`auth.terminal`, `elicitation.form` e `.url`) vem do login por terminal e da UI de form e URL.

**Evidência.**
- `strings@0xa0e7ec5` — "initializeauth/loginsession/newsession/set_config_optionsession/promptsession/cancelsession/deletesession/optionssession/resumesession/closeterminal/cancelauth/logoutauth/status". `strings@0xa0df440` — "tool_call/cancel". `strings@0xa0e94e0` — "$/cancel_request".
- `_acp_client/agent_connections/ForegroundWork/Connection__048a9044.c:355-404` — `Connection::connect`: monta "delta" (`0x746c6564`+`a`), "0.26.1" e o título de 5 bytes `delta-app@0xa0e1dfb` = "Delta". Preenche `Option<ClientAuthCapabilities>` e `Option<ElicitationCapabilities>` e chama `InitializeRequest::capabilities`.
- `symbols/agent_client_protocol-api.txt` — `boxed_dispatch` com `RequestHandler<…RequestPermissionRequest…>`, `RequestHandler<…CreateElicitationRequest…>` e `NotificationHandler<…UntypedMessage…>`, as três closures de `Connection::client`.
- `symbols/acp_client-api.txt` — `AgentConnection::{supports_session_delete, supports_session_options, new_session_options}`, `session::capabilities::{check_initial_config, check_system_prompt}`.
- `strings@0xa0ebd34` — `ClientCapabilities` v2 = `auth`, `elicitation`; `ClientAuthCapabilities` → `TerminalAuthCapabilities`.

---

## 2. `session/update` → thread, turno, mensagens e blocos

**Resposta.**
- **Decodificação.**
  - Cada notificação é lida como JSON, pelo campo `sessionUpdate`, e desserializada para `v2::client::SessionUpdate` (23 variantes).
  - Depois vira um evento neutro `thread::external::events::ExternalEvent` (`acp_harness::events::external_event`).
  - Update malformado é ignorado com log ("Ignored a malformed ACP session update"). Variante conhecida que não bate com o schema gera log "known session update `…` did not match its schema".
- **Mapeamento de `external_event`.**

  | Update v2 | Destino na referência |
  |---|---|
  | `user_message_chunk`, `agent_message_chunk`, `agent_thought_chunk` | `message_chunk(kind 0/1/2)`: texto incremental, chaveado por `messageId` |
  | `user_message`, `agent_message`, `agent_thought` | `whole_message`: upsert da mensagem inteira |
  | `state_update` (`running` / `idle` / `requires_action`) | `idle` traz `stopReason` → `ExternalStopReason`; `running` traz o trabalho em background (`BackgroundWork`: terminal, tool call ou subagente) |
  | `tool_call_update` (cria e atualiza; não existe mais `tool_call`) | `ExternalToolCallUpdate` → card de tool call chaveado por `toolCallId`, com patch de campos |
  | `tool_call_content_chunk` | `tool_content` → seção do card (conteúdo, diff com `changes`/`git_patch`, referência a terminal) |
  | `plan_update` / `plan_removed` | `AgentPlan` / remoção do plano |
  | `notice` | `AgentNotice` com severidade info/warning/error |
  | `compaction_update` / `compaction_summary_chunk` | bloco de compactação (`AgentCompactionStatus`) |
  | `session_info_update` | título da thread (`session_title::name_thread`) |
  | `usage_update` | `AcpThreadData.context_usage` e `session_costs` ("could not record ACP usage") |
  | `available_commands_update` | `AcpThreadData.commands` ("could not record ACP commands") |
  | `config_option_update` | opções e config do agente ("could not record ACP configuration") |
  | `terminal_update` / `terminal_output_chunk` | `SessionTerminals` (seção 4) |
  | `subagent_update`, `session_message(_chunk)` | `SessionSubagents` e `SessionPeers` (seção 10) |

- **Onde fica.**
  - A saída vai para o mesmo documento de thread (`thread::ThreadData`, sincronizado pelo tramadb), dentro do turno do assistente (`AssistantTurn`, `MessageSegment`).
  - Os blocos são da família "external". Tool call vira um card `ExternalToolCallState` com `kind`, `status`, `locations`, `rawInput`, `rawOutput` e seções content/diff/terminal, atualizado por patch.
  - Não é o par `ToolUse`/`ToolResult` de turno de provider.
  - O ThreadData tem campos próprios para isso: `harness_selection` (id 67), `acp` (id 68, `AcpThreadData`), `external_records` (id 80) e `controller` (id 83).
  - `AcpThreadData` tem `desired_config` (0), `context_usage` (1), `session_costs` (2), `permission_requests` (3), `permission_decisions` (4), `commands` (5), `subagent` (6), `elicitations` (7) e `elicitation_states` (8).
- **Mesmo formato dos turnos de provider?** Não. A thread e o turno são os mesmos e o transcript é um só, mas o conteúdo de ACP usa blocos "external".
  - Quando esse transcript precisa virar texto, o `ExternalMessageRenderer` renderiza mensagem e tool call em texto/markdown, com `fenced`, `inline_code` e `bound_tool_text`. Isso acontece, por exemplo, para outro harness ou para handoff.
  - No sentido contrário, ao abrir ou substituir uma sessão ACP numa thread que já tem mensagens, o prompt leva a projeção das mensagens que o agente ainda não viu (`prompt::project_messages`, `handoff::capture`), mais edições externas e um aviso de turno interrompido.
  - O binding guarda um cursor (`Prefixes`, `Cursor`) do que a sessão já viu.
- **Fim do turno.**
  - `stopReason` do `idle` vira texto quando não é fim normal: " stopped at its output token limit", " stopped at its limit on model requests for one turn", " declined this request" (refusal) e " ended the turn for a reason Delta doesn't recognize".
  - `error` sem detalhe vira "'s turn failed without error details. Partial output has been kept, and nothing was resent."

**Confiança.**
- Alta para a cadeia decode → `ExternalEvent` → blocos external e para os campos de `AcpThreadData`.
- Média para a ordem exata das variantes no `switch` (deduzida da lista de strings e dos casos) e para o papel de `external_records` em turnos ACP. Esse campo também serve à gravação de integrações via CLI.

**Evidência.**
- `_misc/decode_update_02b264a4.c:51,105,156` — `acp_harness::events::decode_update`: `index_into("sessionUpdate")`, `SessionUpdate::deserialize` e `external_event`.
- `_misc/external_event_02b26a68.c:159-430,439-1019` — `acp_harness::events::external_event`: `switch` com `message_chunk(0|1|2)`, `whole_message`, `stop_reason`, `tool_content`, `tool_call_update`, `agent_plan`, `Notice`→`AgentNoticeSeverity::from_wire_name` e `CompactionStatus`→`AgentCompactionStatus::from_wire_name`.
- `_misc/stop_reason_02b25490.c:9-49` — `acp_harness::events::stop_reason`: 6 variantes mais `error` com mapa.
- `_misc/project_update_06c62f90.c` — `thread::external::projection::project_update` (`ExternalRecord` → `MessageSegment`, `ExternalToolOutput`).
- `strings@0xa0df9fa` — as 23 variantes de `SessionUpdate` e os enums `ToolKind`, `ToolCallStatus` e `DiffChangeOperation`.
- `strings@0xb62f28e-0xb62f479` — campos de `AcpThreadData`. `strings@0xb672906`/`0xb672948` — `harness_selection` (67) e `acp` (68).
- `strings@0xb671171-0xb671247` — textos de stop reason.
- Símbolos `thread::external::{events, keyed_message, keyed_tool_call, projection, rendering, records}` e `acp_harness::prompt::{project_messages, external_edits_part, interrupted_turn_part}` (índice de nomes).

---

## 3. Permissões

**Resposta.**
- **Opções.** A UI mostra as opções que o agente manda (`PermissionOption{optionId, name, kind}`), sem lista fixa do app.
  - Os kinds são `allow_once`, `allow_always`, `reject_once` e `reject_always`.
  - O app valida os ids (`validate_option_ids`) e responde com o `optionId` escolhido (`permission_controls::ChoosePermissionOption`).
  - Fechar sem escolher responde `cancelled` (v2: cobre dispensa e declínio, sem encerrar o turno).
  - No `claude-agent-acp`, as opções seguem a ordem `allow_once`, `allow_always`, rejeições, com ids como `allow-once`, `allow-with-updates`, `allow-skill-*`, `exit-plan-*` e `reject`.
- **Onde fica o pedido.**
  - Pedido e decisão vão para o documento da thread, que é sincronizado (`AcpThreadData.permission_requests` e `permission_decisions`), com redação de segredos.
  - O pedido aparece para todos, mas quem responde é a pessoa da máquina que roda o agente: "Experimental: asks the participant whose machine runs it to approve tool permissions."
  - Há `remote_requester`, e uma elicitation sem quem possa responder é cancelada ("Cancelled an ACP elicitation nobody may be here to answer").
- **Política automática.** O app não tem nenhuma.
  - O que existe é o modo do agente, exposto como config option de categoria `mode`: no Claude, `default`/Manual, `acceptEdits`, `plan`, `auto` e `bypassPermissions`.
  - Pedidos pendentes são interrompidos quando o turno termina ou é cancelado (`WeakAcpPermissions::interrupt_others` e `remove_interrupted`).
  - A telemetria registra o desfecho: `allow_once`, `allow_always`, `reject_once`, `reject_always`, `other_option`, `agent_withdrew`, `session_closed`, `interrupted`, `dismissed` e `parent_finished`.
- **Onde fica "sempre".** Na referência, em lugar nenhum: não há tabela nem setting de regra de permissão; o banco local só tem tabelas de binding e deleção de sessão.
  - O "sempre" é efeito durável aplicado pelo agente. No `claude-agent-acp`, a opção aplica o `PermissionUpdate` do SDK do Claude: `localSettings` para WebFetch, Skill e fallback; grants de sessão para Read, Edit e Write; destino decidido pelo SDK para Shell e MCP.

**Confiança.**
- Alta para "opções vêm do agente", para "decisão na thread sincronizada" e para "sem política nem armazenamento de 'sempre' no app".
- Média para os detalhes do armazenamento no lado do agente, que vêm da doc do adaptador e não do binário.

**Evidência.**
- `_misc/receive_029193c0.c`, `_misc/answer_02918b08.c`, `_misc/follow_decisions_02916544.c` — `SessionPermissions::{receive, answer, follow_decisions}`. Usam `WeakAcpPermissions::open_acp_permission_request`, `redaction::secret_set` e `AcpPermissionResolvedEvent`.
- Símbolos `thread::harness::permissions::{AcpPermissionRequest, AcpPermissionOption, AcpPermissionDecision, validate_option_ids, WeakAcpPermissions::interrupt_others}`.
- `strings@0xa06ecdb` — descrição "Claude Agent … Experimental: asks the participant whose machine runs it to approve tool permissions. Continues one Claude session per thread in the thread's worktrees."
- `strings@0xa50e7a0` — valores de telemetria do desfecho. `strings@0xa0df9fa…` — `allow_once`/`allow_always`/`reject_once`/`reject_always`.
- `~/Projects/delta/tramadb-schema.sql:43-73` — só `app_acp_{deleted_threads, session_bindings, session_deletions, subagent_bindings}`.
- https://github.com/agentclientprotocol/claude-agent-acp/blob/main/docs/air-extensions.md — ordem das opções, `allow-with-updates`, `localSettings`, modos.

---

## 4. Arquivos e terminais

**Resposta.**
- **`fs/write_text_file` não existe no v2**, e a referência não tem handler para ele. O agente lê e grava direto no disco, no `cwd` da sessão.
- Esse `cwd` é o checkout montado da thread. As worktrees do tramadb são materializadas em disco ("Delta worktree … has no on-disk mount available", "failed to mount on disk", "failed to materialize its current version"). As worktrees extras vão em `additionalDirectories`.
- **Como a escrita entra na referência.** Pela camada de mount, não por buffer de editor.
  - O sync do mount traz as mudanças do disco para a linha do tempo.
  - O harness atribui as mudanças à tool call usando o diff que o agente reporta (`changes` e `git_patch` → `thread::external::git_patch::attribute_patch`, `events::file_change`).
  - Escrita que não assenta vira "edição externa": "Mounts didn't settle after ACP subagent …'s work; its writes may be reported as external edits" e "Couldn't record that Claude's file changes are unsettled".
  - No sentido contrário, mudanças feitas por outros na worktree são reportadas ao agente no prompt seguinte (`report_worktree_events`): "Couldn't record the worktree events sent to the agent; the next prompt reports them again".
- **Terminais.** São do agente. O Bash do Claude Code roda dentro do processo do agente, no `cwd` dele.
  - A referência só recebe `terminal_update` (`command`, `cwd`, `size`, `output`, `exitStatus`) e `terminal_output_chunk` (`data` em base64).
  - Liga um emulador de terminal só para exibição (`terminals::attach_emulator`, `retire_emulator`, `output_tail`, `with_carriage_returns`).
  - Guarda o estado na thread como `ExternalTerminalId`, `ExternalTerminalState` e `ExternalTerminalExit`. O card mostra o terminal pelo `terminalId`.
  - Terminais que seguem depois do turno vão para o painel de background (`thread_view::background_terminals`).
  - A pessoa pode parar um terminal ou uma tool call com `terminal/cancel` e `tool_call/cancel` (`SessionWorkControl::{cancel_terminal, cancel_tool_call}`).

**Confiança.** Alta para "sem fs/terminal no cliente" e para "terminal do agente só exibido". Média para o caminho exato de atribuição das escritas (mount sync + diff da tool call), reconstruído por nomes e strings.

**Evidência.**
- Seção 1: lista de handlers e `ClientCapabilities` v2.
- `strings@0xb670fda-0xb67104a` — mensagens de mount da worktree. `strings@0xb671c39` — "Mounts didn't settle…". `strings@0x9fe30a4` e `0x9fe3111` — "unsettled" e "worktree events sent to the agent".
- Símbolos `acp_harness::terminals::{SessionTerminals::{apply_update, append_output, claim, release, retire_idle_emulators, write_model_page}, attach_emulator, output_tail}` e `acp_client::agent_connections::SessionWorkControl::{cancel_terminal, cancel_tool_call}`.
- `strings@0xa0de2a6` — campos de `TerminalUpdate` e `TerminalOutputChunk`.
- https://agentclientprotocol.com/protocol/v2/migration — "The fs capability and fs/* methods are removed… Terminal ToolCallContent becomes an Agent-owned display reference…".

---

## 5. Instalação e atualização

**Resposta.**
- **Versão.** Não há número fixado no app. A versão vem do **registry público** (`cdn.agentclientprotocol.com/registry/v1/latest/registry.json`, cacheado em `acp/registry.json` com ETag).
  - No npm, o pacote é fixado na versão do registry (`npx.package = "@agentclientprotocol/claude-agent-acp@0.107.0"`). A política exige o nome exato do pacote: "ACP agent … must use npm package …, not …".
  - A política tem uma **versão mínima**, decodificada como `0.100.0` (semver `{0,100,0}` em `POLICIES`). Se o registry listar uma versão abaixo, a mensagem é "The registry lists …, but Delta needs … or newer".
- **Distribuição preferida.** O binário de release da plataforma.
  - O texto da setting diz: "agents with a binary for this platform don't need Node".
  - A instalação local usa `distribution: "binary"`: zip `claude-agent-acp-darwin-arm64.zip` v0.107.0 com `integrity: sha256-ba10…`, `bin: ./claude-agent-acp`, e um `claude` (CLI do Claude Code, 328 MB) junto.
  - Regras do binário (`check_binary`):
    - a URL começa com `https://github.com/agentclientprotocol/claude-agent-acp/releases/download/`;
    - o arquivo é `.tar.gz` ou `.zip`;
    - o SHA-256 vem do registry, em hex minúsculo, e é conferido ("SHA-256 mismatch. Expected: …, Got: …");
    - o `cmd` é um caminho relativo dentro do arquivo.
  - Sem binário para a plataforma, cai no npm. Sem nenhum dos dois, a mensagem é "has no binary for this platform and no npm distribution".
- **Node.** Não é embutido nem baixado. Vem do sistema.
  - Usa a setting `general.node-executable` ("Node Executable"), que é local da máquina. Em branco, usa o Node do PATH do login shell.
  - Exige Node ≥ 22 e checa a versão, com erros "Node.js at … is too old" e "Couldn't run the selected Node.js".
  - O npm é procurado ao lado do Node ou no PATH do login shell, roda com `env_clear()` e usa cache próprio (`npm-cache`).
- **Override.**
  - `DELTA_CLAUDE_ACP_EXECUTABLE` (no corpus, `TRAMA_CLAUDE_ACP_EXECUTABLE`) é lido do ambiente de lançamento do app e precisa ser caminho absoluto ("Set DELTA_CLAUDE_ACP_EXECUTABLE to an absolute executable path in Delta's launch environment and restart Delta").
  - A versão do adaptador é conferida: "The ACP adapter reports version …; Delta requires … or newer" e "Install claude-agent-acp … or newer through your package manager".
  - Builds empacotados podem desligar a instalação automática ("Automatic ACP installation is disabled. Configure an ACP adapter in your Delta package") ou só aceitar npm ("this build installs the agent from npm only").
- **Atualização.**
  - Há uma checagem periódica contra o registry (`update-check.json` com `registry_version` e `checked_at`; `RegistryClient::begin_refresh_if_stale`; `AgentConnections::check_for_update`).
  - A versão nova é instalada num diretório novo (`agent-.delta-fs-XXXX`). Em seguida o ponteiro `cached-installation` é trocado (`Installations::finish_update`), e a instalação antiga fica viva enquanto há lease (`InstallationLease`).
  - O agente reinicia com `RestartReason::Update`. Se a versão nova não sobe, a referência volta à anterior: "update failed to start; starting its previous installation".
  - Reinstala quando o registro some ("Couldn't remember …'s installation, so the next start installs it again").
  - Não achei o intervalo de "stale".

**Confiança.**
- Alta para registry como fonte de versão, binário preferido com SHA-256, Node do sistema, override absoluto e fallback na atualização.
- Média para o mínimo `0.100.0`, decodificado do layout de `semver::Version` em `POLICIES`.

**Evidência.**
- `~/Library/Application Support/Delta/acp/claude-acp/agent-.delta-fs-JkP55G/installation.json` e `…/claude-acp/update-check.json`. `…/acp/registry.json` — entrada `claude-acp` com `binary` por plataforma (`archive`, `cmd`, `sha256`) e `npx.package`.
- `delta-app@0x10bab1ee0` — `allowlist::POLICIES`:
  - id `claude-acp`;
  - npm `@agentclientprotocol/claude-agent-acp`;
  - `pre`/`build` vazios (`!0`) e `0`, `0x64`, `0` → 0.100.0;
  - lista de env `0x10bab1ec0`;
  - prefixo de release `0x10a0e092a` (len 0x4a).
- `strings@0xa0e0843-0xa0e0ad4` — regras do arquivo. `strings@0xb6a4c92-0xb6a503c` — mensagens de registry e npm. `strings@0xb6a5d11` — SHA-256 mismatch. `strings@0xb6a5a0e-0xb6a5bb2` — Node.
- `strings@0x9fe3111` — "Couldn't use the configured ACP adapter. Set DELTA_CLAUDE_ACP_EXECUTABLE…" e "Automatic ACP installation is disabled…". `strings@0xb6a4719` — "update failed to start; starting its previous installation". `strings@0xb6a4808` — versão do adaptador.
- `strings@0x9d32bb8` (bloco) — texto da setting "Node Executable" (`general.node-executable`).
- `_misc/npm_environment_0482dedc.c:7,53` — `Command::new("npm")` + `env_clear`.

---

## 6. Processo e ambiente

**Resposta.**
- **Ambiente.**
  - O processo do agente e o npm sobem com `env_clear()`.
  - Depois recebem o ambiente do **login shell** da pessoa, capturado pelo app ("Couldn't load the login-shell environment. Fix shell startup and restart Delta."), mais extras: mapas de `AgentEnvironment`, env da distribuição e mais um mapa por cima.
  - Variáveis de sessão vão no `_meta` do `session/new`, não no processo (seção 10).
  - `ANTHROPIC_API_KEY` está na lista de env da política com flag `1`. O efeito mais provável é removê-la, para forçar a assinatura Claude, mas não achei o código que lê essa lista.
- **Processo.**
  - Sobe com `setsid()` no `pre_exec`, num grupo de processos próprio. No shutdown, o grupo inteiro é terminado ("terminate ACP agent process groups", "ACP agent processes did not stop after forced termination").
  - O app guarda o fim do stderr para "Show process details".
  - Em macOS, reseta as exception ports (`process::reset_exception_ports`).
- **Um processo por agente, compartilhado; uma sessão por thread.**
  - `AgentConnections` mapeia `ConnectionKey` → conexão, e `is_connection_shared` verifica se outra chave usa a mesma conexão viva. Cada thread abre a sua sessão ACP nessa conexão.
  - A UI diz "Continues one Claude session per thread in the thread's worktrees".
  - O efeito colateral aparece no texto: quando uma sessão não fecha, o app **reinicia o agente** ("Restarting the ACP agent because session … didn't close within …"), o que encerra respostas de outras sessões ("Delta restarted … to stop work in a session that didn't close, which ended this response…").
- **cwd.** É por sessão: o checkout montado da thread no `session/new`/`session/resume`. Não identifiquei o cwd do processo.
- **Quando o processo morre.**
  - `record_exit`. O turno aberto termina com "…'s process exited before the response finished. Partial output has been kept, and nothing was resent." ou "…'s connection ended before the response finished. Partial output has been kept."
  - Trabalho que o agente começou sozinho e não chegou a ser mostrado: "…'s connection ended before Delta could show the work it started on its own."
  - No uso seguinte, sobe de novo (`RestartReason`: `FirstUse`, `AfterFailure`, `Update`, `UpdateFailed`, `CloseFailed`, `SignIn`) e retoma a sessão pelo binding (seção 8).
  - O log JSON-RPC fica em memória com limite de bytes ("Open ACP Log", `[payload omitted: exceeds connection log byte limit]`, headers e env de MCP como `[REDACTED]`).

**Confiança.**
- Alta para `env_clear` + login shell, grupo de processos e mensagens de morte do processo.
- Média para "um processo compartilhado por agente", inferido de `is_connection_shared` e do texto de reinício.
- Baixa para o efeito da flag de `ANTHROPIC_API_KEY`, com a mesma conclusão da nota anterior.

**Evidência.**
- `_misc/apply_environment_0482e6dc.c:22-160` — `env_clear` e depois `CommandEnv::set` de 3 mapas, `Command::envs(BTreeMap)` e env da definição.
- `_misc/_closure_0__0486b81c.c:16` — `AgentProcess::spawn` → `_setsid()`.
- `_misc/is_connection_shared_048a3c38.c:9-44` — `AgentConnections::is_connection_shared`.
- `delta-app@0x10bab3508` → "FirstUse", "AfterFailure", "Update", "UpdateFailed", "CloseFailed", "SignIn" (`RestartReason`).
- `strings@0xa0e0760-0xa0e0c3f` — mensagens de processo e grupo. `strings@0xb6714fd`, `0xb670a21`, `0xb670625`, `0xb670da5`, `0xb671328` — mensagens de turno.
- `strings@0x9fe3111` — login shell.

---

## 7. Autenticação

**Resposta.**
- **Estado.**
  - O app pede `auth/status` (`AuthStatusRequest`, feature `unstable_auth_status`) e assina `auth/status_update`.
  - A resposta tem `state` (`authenticated` / `unauthenticated` / `not_required` / `unknown`) e `accounts[]` com `label`, `active`, `email` e `organization`.
  - Há um caminho legado para adaptadores antigos (`legacy_auth_status_update`, que lê `authStatus` e `account` de uma notificação de extensão).
  - O estado fica em `AgentConnections` (`record_auth_status`, `refresh_auth_status`, `forget_auth_status`, `requires_authentication`).
  - O `claude-agent-acp` responde com a identidade em `_meta.claudeCode` (`kind`, `detail`, `plan`).
- **Login.**
  - O método de auth do tipo `terminal`, anunciado no `initialize`, vira um comando (`AgentConnection::terminal_login_command`).
  - O app abre esse comando num **terminal embutido** (`agent_sign_in::SignInTerminal`), onde o próprio agente conduz o login da conta Claude. Há ação para colar código ("Pastes the clipboard into the sign-in terminal, such as a login code").
  - Fechar o terminal cancela o login ("a running terminal login gets Escape instead").
  - Ao terminar, `record_sign_in` reinicia o agente para ele ler a credencial nova ("Restarting ACP agent …, which didn't pick up a new sign-in"; `RestartReason::SignIn`) e consulta o status de novo. Há também `auth/login` (`LoginAuthRequest`) para método do tipo `agent`.
  - Alternativa na UI: "Sign in outside Delta, then check your sign-in." com o botão "Check Sign-in".
- **Logout.** `auth/logout`, só quando `can_sign_out`. Aviso: "Other apps that use this login on this computer are signed out too.", porque a credencial é a do Claude Code na máquina.
- **UI sem login.**
  - Card em Settings › Agent Connections: "Sign In to Claude Agent" / "Use your Claude subscription directly in Delta." / "Sign in with your account to continue.", e depois "Signed In" / "No Sign-In Needed" / "Refresh Account".
  - Com a integração desligada: "Integration is off. Turn it on to check your account on this computer."
  - No seletor de modelo: "Sign in to Claude Agent to see its models."
  - No turno, JSON-RPC `-32000` (auth required) vira "… wasn't signed in on this computer.", com telemetria `AcpAuthenticationRequiredEvent`. Outro texto possível é "Couldn't run …. Check your Claude login and retry."

**Confiança.** Alta para o fluxo e os textos. Média para o formato exato do caminho legado.

**Evidência.**
- `symbols/acp_client-api.txt` — `AgentConnections::{auth_status, can_sign_out, record_auth_status, record_sign_in, refresh_auth_status, requires_authentication}`, `AgentConnection::{logout, terminal_login_command}`, `auth::{auth_status_update, legacy_auth_status_update, AuthStatus::from(AuthStatusResponse)}`.
- `_misc/legacy_auth_status_update_0482eee0.c:30-94`.
- `_misc/agent_error_report_027e6c08.c:37,61,87,101` — `-32000` → "wasn't signed in"; demais códigos → "reported an error…" + "ACP error {code}: {msg}".
- `strings@0x958c104`, `0x958d930`, `0x95d4310` — textos de sign-in e ações. `strings@0xb6a4765` — reinício após sign-in. `strings@0xa0de528` — `authenticated`/`unauthenticated`/`not_required`/`unknown`. `strings@0xa079f79` — seletor de modelo.
- https://github.com/agentclientprotocol/claude-agent-acp/blob/main/docs/air-extensions.md — `auth/status` e `_meta.claudeCode`.

---

## 8. Sessões

**Resposta.**
- **Persistência.**
  - O id de sessão ACP fica no banco **local** (não sincronizado), na tabela `app_acp_session_bindings(thread_id, agent_id, session_id, state_json)`.
  - O `state_json` guarda o binding: cursor e prefixos do transcript já entregues ao agente, prompt pendente e fingerprint do contexto de execução.
  - Subagentes ficam em `app_acp_subagent_bindings`. Deleções pendentes ficam em `app_acp_session_deletions` e `app_acp_deleted_threads`; ao apagar a thread, o app chama `session/delete` se o agente suporta.
- **Reabrir a thread.** Chama `session/resume(sessionId, cwd, …)`, **sem `replayFrom`**: nenhuma referência a `ReplayFrom` fora do schema.
  - A thread já tem o transcript, e o agente só continua a sessão.
  - `session/load` não é usado.
- **Quando o resume falha.**
  - Sessão desconhecida (v2: `-32002`) ou cwd que não está mais anexado: **substitui** a sessão por uma nova e faz handoff do transcript no prompt seguinte ("Replacing ACP session … that the agent no longer has", "Replacing ACP session … whose working directory is no longer attached", e o log "…handoff: …, session replaced this turn: …").
  - A telemetria `AcpSessionStrategyEvent` registra `handoff_fidelity`, `handoff_size_bucket` e `transcript`.
  - Outras falhas: "Couldn't resume …'s saved session. Nothing was sent."
- **Agente sem suporte.** No v2, `session/resume` e `session/close` são obrigatórios para quem anuncia `session`. A referência só testa os opcionais (`delete`, `options`, system prompt, config inicial). Não há fallback para `session/load`.

**Confiança.** Alta para tabela, resume sem replay e substituição com handoff. Média para o conteúdo exato do `state_json`.

**Evidência.**
- `~/Projects/delta/tramadb-schema.sql:43-73`.
- `_alloc/string/String__02a96b7c.c:144` — `SessionExecutionContext::resume_session_request` → `ResumeSessionRequest::new(session_id, cwd)`. Não há chamada a `replay_from`.
- `acp_harness::session_binding::{Binding, Cursor, Prefixes, PendingPrompt, read, write, retire_stored}` e `acp_harness::handoff::capture` (índice de nomes).
- `strings@0xb6706cc-0xb6707ab`, `0xb6707dd-0xb670836` — mensagens de resume e handoff. `strings@0xb6720b3` — "session/new reused live session ID". `strings@0xb6703c2` — deleção.
- https://agentclientprotocol.com/rfds/v2/session-resume-replay e https://agentclientprotocol.com/protocol/v2/migration.

---

## 9. Cancelamento e falhas

**Resposta.**
- **Cancelar.**
  - `AgentSession::cancel` envia `session/cancel`, e requests pendentes recebem `$/cancel_request`.
  - O app espera a confirmação do v2, que é um `state_update` `idle` com `stopReason: cancelled` (`confirm_cancellation`).
  - Pedidos de permissão e elicitation pendentes são interrompidos.
  - Se a sessão não para, o app tenta `session/close`. Se ela não fecha no prazo, **reinicia o agente** (`RestartReason::CloseFailed`). Não extraí o valor do prazo.
- **Textos.**
  - Cancelado antes do agente inserir a mensagem: "This turn was interrupted before … received its message. Nothing was sent."
  - Cancelado depois: "…'s turn was interrupted before it finished. Partial output has been kept, and nothing was resent."
  - Morte do processo e reinício forçado: seção 6.
- **O parcial fica.** Nada é reenviado automaticamente. O Retry é manual e avisa: "… may already have acted on this message, so Retry can repeat those actions."
- **Erros do agente.**
  - `stopReason: error`, ou erro JSON-RPC no prompt, vira "… reported an error. Partial output has been kept, and nothing was resent.", com detalhe "ACP error {code}: {message}".
  - `-32000` vira o caso de login (seção 7).
  - O turno termina como falha genérica com `ErrorReport` (variante `0x20`) e texto.
  - **Não** há mapeamento para as categorias de provider (limite de uso, sobrecarga, credencial): nada em `acp_harness` toca `ProviderErrorCategory` nem retry de provider. Limite de uso e sobrecarga do Claude chegam como texto, notice ou erro do próprio agente.
- **Prompt recusado.**
  - Se a sessão ainda está trabalhando ou esperando ação: "Refusing a prompt for thread …: …'s session is still working or waiting for user action. Nothing was sent. Retry after that work ends."
  - Rejeição no `session/prompt` (v2: a mensagem não foi inserida) é tratada à parte (`is_prompt_rejection`).
- **Trabalho em background.** O agente pode começar trabalho fora de um turno (`state_update` `running` com `BackgroundWork`).
  - A referência abre um turno para mostrar esse trabalho, ou descarta com log ("No turn started for work the ACP agent began on its own…", "Dropping work the ACP agent began on its own…").
  - A pessoa pode parar esse trabalho ("Couldn't stop work Claude started on its own").

**Confiança.** Alta para textos, parcial mantido e ausência de categorias. Média para a sequência cancel → close → restart, montada a partir das mensagens.

**Evidência.**
- `_misc/agent_error_report_027e6c08.c:37-101`. `_misc/failed_027eb5f8.c:34-38` — `ErrorReport::new` e `*param_1 = 0x20`. `_misc/is_prompt_rejection_027e75f4.c`.
- `_acp_harness/confirm_cancellation_…/_closure_0___027789d4.c` e `_misc/_closure_0__027be794.c` — `close_session::{closure#0}` (Duration e "Restarting the ACP agent…").
- `strings@0xb6704aa-0xb6704f8`, `0xb6705cb`, `0xb67087b`, `0xb6713cf`, `0xb67141b-0xb67142c`, `0xb670e25`, `0xb6719e4`, `0xb67059a`.
- `strings@0xa50e7a0` — valores de telemetria (`interrupted`, `session_closed`, `not_cancellable`…).

---

## 10. MCP, modos e modelos, subagentes, `_meta` da sessão

**Resposta.**
- **MCP.**
  - O app sobe um proxy HTTP local (`trama_app::acp_mcp_servers::proxy`) que encaminha para os servidores MCP conectados à conta (`CloudMcpHost`), com acesso por sessão (`SessionAccess`).
  - Declara esses servidores no `session/new`/`session/resume` como `mcpServers` do tipo `http`, com headers.
  - Espera a lista por um tempo limitado e, se ela não chega, abre a sessão sem eles ("Opening an agent session without Delta's MCP servers: no list within …").
  - Os MCP do próprio Claude Code (settings do usuário) continuam por conta do agente.
- **Modos e modelos.** Vêm de **config options**, não do `modes` do v1.
  - Categorias `mode`, `model`, `model_config` e `thought_level`; tipos `select` (com grupos) ou `boolean`.
  - A thread guarda `desired_config` (sincronizado) e aplica no `session/new`, como config inicial se o agente aceita, ou depois via `session/set_config_option` (`apply_desired_config`, `submit_changed_config`).
  - Valor fora da lista: "ACP agent refused unlisted config value for …"; "Couldn't apply this thread's … choice, so … kept its current setting."
  - Antes de existir sessão, `session/options` (`new_session_options`, `AgentOptions::advertised_options`) lista os modelos para o seletor.
  - Se o agente não está logado: "Sign in to Claude Agent to see its models. Send a message … to connect and discover its models."
  - `record_model_in_use` registra o modelo usado.
- **`_meta` do `session/new` (específico do Claude).** Vai em `_meta.claudeCode.options`:
  - `env`: `DELTA_CURRENT_THREAD_ID`, `DELTA_CLI_INTEGRATION=acp_agent`, `DELTA_CLI` (caminho do CLI), `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` e `DELTA_ACP_SESSION`;
  - `extraArgs`: `{"thinking-display": "summarized"}`;
  - `settings`: `claudeMdExcludes` (CLAUDE.md, CLAUDE.local.md, AGENTS.md e .claude/CLAUDE.md dos diretórios ancestrais do mount e de exclusões calculadas) e `enabledPlugins: {"delta@zed-industries": …}`.
  - O prompt ainda recebe contexto volátil sobre o CLI do Delta (`TramaCli::context_text`, `instructions::prepend_context`).
- **Subagentes (v2).**
  - `subagent_update` e `session_message(_chunk)` viram threads filhas ligadas à thread mãe (`app_acp_subagent_bindings`), com checkout próprio quando o subagente trabalha em outra worktree (`subagent_checkouts::ChildCheckout`, "reported a relative working directory").
  - O app consegue cancelar um subagente (`SessionSubagentControl::cancel`), registra config e desfecho, e fecha turnos abandonados ("Couldn't end ACP subagent …'s abandoned turn").
  - Mensagens entre sessões vão por `SessionPeers`. A telemetria registra `AcpSubagentStarted` e `AcpSubagentStopped`.

**Confiança.**
- Alta para config options, `session/options`, proxy MCP e o `_meta.claudeCode`, com strings e chaves lidas no binário.
- Média para o aninhamento exato (`options.settings` vs `options`) de `claudeMdExcludes` e `enabledPlugins`.

**Evidência.**
- `_misc/new_session_request_02ab91bc.c:170-386,442-450,501-546,614-717` — `SessionExecutionContext::new_session_request`:
  - chaves de `env`;
  - `NewSessionRequest::additional_directories`;
  - `claudeCode` e `extraArgs`;
  - `delta-app@0x9fefe70` = "thinking-display" → "summarized";
  - `settings` + `delta-app@0x9fefe80` = "claudeMdExcludes" (`collect_seq<Vec<PathBuf>>`);
  - `enabledPlugins` / "delta@zed-industries".
- `strings@0x9feec50-0x9feed30` — as strings em sequência.
- `_misc/ancestor_instruction_exclusions_02ac68cc.c:34-67` — os quatro nomes de arquivo.
- `strings@0xa0de528` — `mode`/`model`/`model_config`/`thought_level`, `select`/`boolean`. `strings@0xb670e95-0xb670f1f` — config.
- `strings@0xb67109f` — MCP. `strings@0x9dc6163` — "ACP MCP transport failure". Símbolos `trama_app::acp_mcp_servers::{CloudMcpHost, proxy::{serve, start, forward_request, SessionAccess}}`, `acp_harness::mcp_servers::{declare, HttpMcpServers, GlobalMcpHost}`.
- `strings@0xb671b3c-0xb671ed0` — subagentes. `~/Projects/delta/tramadb-schema.sql:66-73`.

---

## 11. Hooks

**Resposta.**
- A referência **não tem sistema de hooks próprio**: o binário não contém nenhum nome de evento de hook do Claude Code (`PreToolUse`, `PostToolUse`, `SessionStart`, `UserPromptSubmit`, …) nem módulo `hooks`.
- Nos turnos ACP, os hooks ficam todos com o agente.
  - O `claude-agent-acp` roda o CLI do Claude Code que vem junto e carrega `settingSources: ["user", "project", "local"]`. Por isso valem os hooks de `~/.claude/settings.json`, do projeto (no cwd, que é o mount) e de `settings.local.json`.
  - O app aponta a pessoa para a pasta de configuração pessoal do Claude: "Open Claude's personal configuration folder on this machine. Add skills and other settings there. Delta's skills are managed separately."
- O app influencia o agente só por `_meta`: liga o plugin `delta@zed-industries` e põe `DELTA_CLI_INTEGRATION=acp_agent` no ambiente da sessão.
  - Se esse plugin traz hooks, eles rodam dentro do Claude Code, não na referência. O conteúdo do plugin não está no binário, e o plugin não está instalado nesta máquina.

**Confiança.** Alta para "sem hooks próprios" e para `settingSources` do adaptador. Baixa para o que o plugin `delta@zed-industries` faz.

**Evidência.**
- `bin-strings.txt` sem ocorrências de `PreToolUse`, `PostToolUse`, `SessionStart`, `UserPromptSubmit` nem `hooks.json`. O índice de nomes não tem módulo `::hooks::`.
- Bundle `~/Library/Application Support/Delta/acp/claude-acp/agent-.delta-fs-JkP55G/claude-agent-acp` — `settingSources: ["user", "project", "local"]` (2 ocorrências).
- `strings@0x958dcdc` (bloco) — "Claude Configuration" / "Open Claude's personal configuration folder…". Símbolo `trama_app::claude_agent::prepare_configuration_folder`.
- `_misc/new_session_request_02ab91bc.c:670-717` — `enabledPlugins` / "delta@zed-industries".
- https://github.com/agentclientprotocol/claude-agent-acp — `CLAUDE_CODE_EXECUTABLE`, `CLAUDE_AGENT_ACP_PROTOCOL`.

---

## Notas para a spec do M3b

- **Versão do protocolo é a primeira decisão.**
  - A referência está em ACP v2 draft (crate 5.2.0, schema 1.17.0). O crate atual é o 5.3.0 com schema 1.18.0, e o v2 continua draft no site.
  - Replicar o comportamento exige v2: terminal do agente, `state_update`, resume, config options, auth/status e subagentes.
  - Com v1, o contrato muda: entram `fs/*` e `terminal/*` do lado do cliente, `session/load` e `set_mode`.
- **Sem `fs/*` nem `terminal/*` no cliente.** O agente grava no checkout montado, e o Trama precisa de um caminho para levar essas escritas à linha do tempo da thread e atribuí-las ao turno: sync do checkout mais o diff da tool call, como na referência.
- **Transcript.** A referência não converte ACP em `ToolUse`/`ToolResult`. Usa blocos "external" (card de tool call com patch por id, upsert de mensagem por `messageId`) e renderiza em texto quando outro harness precisa ler. A spec do Trama precisa decidir se o bloco de conteúdo ganha um tipo novo ou se reaproveita os quatro atuais.
- **Permissões.** Opções vêm do agente; decisão por pedido, sem política no app; "sempre" fica com o agente. Pedido e decisão vão para a thread sincronizada, mas só a máquina que roda o agente responde.
- **Falhas.** Nada de categoria de provider nem retry automático. Falha genérica com texto, parcial mantido, Retry manual com aviso de ação repetida; `-32000` vira estado de login.
- **Processo.** Um processo por agente, compartilhado entre as threads, uma sessão por thread. Ambiente limpo mais o do login shell. Grupo de processos próprio. Reinício como último recurso de cancelamento, e ele derruba as outras sessões.
- **Hooks.** A referência não roda hooks em turno ACP. Se o Trama tiver os 33 eventos de hook do Claude Code, decidir se eles rodam também em turno ACP (risco de rodar duas vezes, porque o agente já roda os hooks do usuário) ou só em turno de provider.
- **Específico do Claude no `_meta`.** `thinking-display`, `claudeMdExcludes` para o mount, env da thread e plugin próprio. É acoplamento ao `claude-agent-acp`, fora do protocolo.
