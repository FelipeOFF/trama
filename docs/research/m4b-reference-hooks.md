# M4b — Hooks no app de referência

Data: 2026-11-19

Escopo: comportamento observável no binário analisado em `~/Projects/delta/`, como referência de comportamento (ADR 0001). Não transcreve código. Complementa, sem repetir:

- `m3b-reference-acp.md` §11: hooks em turno ACP; §10: o `_meta` da sessão;
- `settings-reference.md` §2.7 (prepare script, uma linha), §2.14 (skills) e §2.16 (sem setting de hooks);
- `m4-reference-runtime.md` §1: o `run` headless roda `.agents/prepare`;
- `m4-reference-tools-deep.md`: ambiente do terminal (`DELTA_*`) e sandbox.

Convenções:

- **[F]** é fato visto no código decompilado ou nas strings. **[I]** é inferência.
- Evidência relativa a `~/Projects/delta/decompiled/`, no formato `arquivo:linha — símbolo`. No corpus os crates aparecem como `trama_*`; no binário as strings dizem `delta`/`DELTA_`. Cito as strings como estão no binário.
- `str@0x…` é um offset no dump de strings do `delta-app` (`offset = addr − 0x100000000`). `cli-str` é o mesmo para o binário `delta`.
- **adapter** é o bundle `claude-agent-acp` 0.107.0 que a referência instalou em `~/Library/Application Support/Delta/acp/claude-acp/agent-.delta-fs-JkP55G/`. É JavaScript embutido num executável. Li com `strings` e cito o arquivo-fonte que o próprio bundle marca (`// src/v2/agent.ts`) e a função. **claude** é o Claude Code que vem no mesmo diretório, versão 2.1.323.
- Rodei só `strings` nos três binários e `claude --version` do bundle. Não rodei `delta` nem `delta-app`, e não li `~/.claude` nem `~/.trama`.
- O `jg` não ajudou. Na raiz, voltou "0 relevant files" com orçamento estourado (98 mil arquivos em `_misc`). Reformulado em `_agent`, também voltou 0. A busca saiu das strings, do índice de nomes do scratchpad (`name-index.tsv`) e do `rg`. O grafo também não ajudou, porque as chamadas que importam são closures async (`_closure_0_`), e `run_prepare_hook`/`prepare_checkout` não aparecem como alvo de `CALLS`.

---

## Resumo

- **A referência não tem motor de hooks.** [F] Nenhum dos 33 nomes de evento aparece nos dois binários. Também não aparecem os campos do protocolo (`hook_event_name`, `stop_hook_active`, `hookSpecificOutput`, `permissionDecision`), os arquivos (`hooks.json`, `.claude/settings.json`) nem as variáveis (`CLAUDE_PROJECT_DIR`, `CLAUDE_PLUGIN_ROOT`). Nenhuma função spawna comando configurado pela pessoa em volta do turno.
- **O único "hook" é o prepare script.** O símbolo interno é `worktree_mount::run_prepare_hook`. O app roda um executável do repositório (`.delta/prepare` ou `.agents/prepare`) ao preparar cada checkout gerenciado. O sucesso vem só do código de saída. Não há timeout, sandbox nem pedido de confiança, e a saída não é capturada. É o análogo mais próximo de `WorktreeCreate`/`Setup`.
- **Nos turnos ACP, os hooks são do Claude Code.** O adapter fixa `settingSources: ["user","project","local"]` com cwd no mount. O Claude Code embutido (2.1.323) conhece os 33 eventos. O adapter também registra callbacks próprios em 9 eventos, todos só observadores. A G09 se confirma, com as nuances da seção 12.
- **A referência usa hooks do Claude Code por fora do binário.** [I] O plugin `delta@zed-industries` ("The Delta plugin for Claude Code") grava sessões do Claude Code em threads pelo CLI (`thread create/append/watch/capture`). O desenho do `capture` ("start before the call runs, stop after") casa com `PreToolUse`/`PostToolUse`. O conteúdo do plugin não está disponível.

---

## 1. Motor de hooks próprio para turnos de provider

**Resposta.** Não existe. [F]

**Evidência.**

- Dump de strings do `delta-app` (611.892 strings) e do `delta`. Os acertos têm contagem zero para estes tokens:
  - nomes de evento: `PreToolUse`, `PostToolUse`, `UserPromptSubmit`, `SessionStart`, `SubagentStart`, `PreCompact`, `PostCompact`, `TeammateIdle`, `InstructionsLoaded`;
  - campos do protocolo: `hook_event_name`, `stop_hook_active`, `transcript_path`, `permissionDecision`, `hookSpecificOutput`, `additionalContext`;
  - arquivos e variáveis: `hooks.json`, `hooks/`, `CLAUDE_PROJECT_DIR`, `CLAUDE_PLUGIN_ROOT`, `CLAUDE_ENV_FILE`;
  - settings e opções de handler: `disableAllHooks`, `allowManagedHooksOnly`, `asyncRewake`.
- Falsos positivos:
  - `SessionEnd` e `StopFailure` só aparecem dentro de variantes de erro coladas (`RemovedSessionEnded…`, `ToolErrorSharedStopFailure…`, bloco `str@0x958dcdc`).
  - O único `statusMessage` é "…completion status" + "Message not delivered…".
- Índice de nomes: os símbolos com `hook` são da std (`panicking`, `thread::spawnhook`), do tokio (`task_hooks`), do `image`, do `similar`, do `signal_hook_registry` e o `wal_hook` do SQLite, mais um único do app: `worktree_mount::run_prepare_hook` (seção 2). Não há módulo `hooks`.
- Funções que criam processo filho (busca por `Command>::spawn|output|status` cruzada com o índice):
  - git (`tramadb::git::*`) e jj (`worktree_mount::jujutsu_mount::ProcessJujutsuCommandRunner`);
  - shell do terminal (`native_thread_view::shell_warmer`);
  - `worktree_mount::prepare_checkout` e `trama_headless::run`;
  - `claude_agent::init`, instalador e update (`installation_lock::spawn_installer`, `auto_update::extract_archive`);
  - abrir no editor (`open_in_jamal`), som de notificação e lixeira.
  - Nenhuma roda comando configurado pela pessoa em volta de prompt, tool, compactação ou fim de turno.
- Settings: `PortableSettings` e `NativeSettings` não têm campo de hooks (`settings-reference.md` §2.16).
- Banco: nenhuma das 69 tabelas de `~/Projects/delta/tramadb-schema.sql` trata de hook, prepare ou notice.
- Ressalva: o corpo do laço do turno (`TurnRunner::run_rounds`) não foi decompilado (`m4-reference-runtime.md`, convenções). A ausência ali é inferida das strings e dos pontos de spawn, não da leitura do laço.

## 2. Eventos disparados e de onde

**Turnos de provider (motor da referência).** [F] Nenhum dos 33 eventos dispara. Também não há evento "aceito sem disparar", porque nada lê configuração de hook.

O que existe é comportamento fixo, sem callback externo, nos pontos em que o Claude Code teria um evento:

| Evento do Claude Code | O que a referência faz no mesmo ponto | Fonte |
|---|---|---|
| `WorktreeCreate` / `Setup` | Roda `.delta/prepare` ou `.agents/prepare` depois de preparar o checkout gerenciado. Não substitui a criação do worktree, ao contrário do `WorktreeCreate`. | seção 7 |
| `PreToolUse` / `PermissionRequest` | Nada. As tools nativas não pedem aprovação (H13). Nos turnos ACP, os pedidos de permissão vêm do agente (`AcpPermissionRequestId`). | `m4-reference-runtime.md`, `m3b-reference-acp.md` |
| `PreCompact` / `PostCompact` | A compactação existe (H18), sem gancho externo. | `m4-grill-with-docs.md` H18 |
| `SubagentStart` / `SubagentStop` | Threads filhas. No ACP só há telemetria (`trama_telemetry::events::acp::AcpSubagentStoppedEvent`). | `_trama_telemetry/events/acp/AcpSubagentStoppedEvent__…/_closure_0___029ac4a0.c:4` |
| `InstructionsLoaded` | O AGENTS.md pessoal é relido a cada turno, e `read_file` anexa o AGENTS.md aninhado. | `m4-reference-runtime.md` |
| `FileChanged` | Os eventos de edição externa no worktree entram antes de cada rodada. | `m4-reference-runtime.md` §2 |
| `Notification` / `Stop` | Som opcional quando o agente termina (`play_sound_when_agent_done`). | `settings-reference.md` |
| `Elicitation` | Formulários de elicitação ACP vindos do agente (`thread::harness::elicitation::AcpForm*`). | `str@0xb38f236` |

**Turnos ACP.** Quem dispara é o Claude Code embutido. [F] As 33 strings de evento aparecem no binário `claude` 2.1.323 (`"PreToolUse"` 59 vezes, `"MessageDisplay"` 11 vezes; todas com pelo menos 6). [I] O que dispara de fato depende do Claude Code, não da referência.

O adapter acrescenta callbacks próprios, em processo, em 9 eventos. [F] Todos devolvem `{continue: true}` e nunca bloqueiam nem alteram nada:

- `SubagentStart`, `SubagentStop`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure` e `PostModelSwitch`: rastreiam as tarefas de subagente quando o input traz `agent_id` (adapter `src/v2/child-config.ts`, `subagentHooks`).
- `PreToolUse` com matcher `Edit|Write`: monta um preview do patch antes da edição (`src/v2/file-preview.ts`, `fileChangePreviewHook`).
- `PostToolUse`: detecta a entrada em plan mode (`createPostToolUseHook`, chamado em `src/v2/agent.ts`).
- `PostModelSwitch`: avisa a sessão quando o modelo troca, exceto se a origem for `sdk` ou `resume` (`src/v2/config.ts`, `modelSwitchHook`).
- `PostCompact`, só na sessão principal: manda o resumo da compactação para o cliente (`src/v2/reports.ts`, `reportHooks`).
- `TaskCreated` e `TaskCompleted`: atualizam o plano de tarefas (`reportHooks`).
- A junção é `withClientHooks` (`src/v2/setup.ts`): os hooks que o cliente mandar em `_meta.claudeCode.options.hooks` vêm primeiro, os do adapter depois. A referência não manda nenhum (seção 3).

## 3. De onde vem a configuração

**Motor próprio.** Não há configuração de hook. [F] O app não lê `~/.claude/settings.json`, `.claude/settings.json`, `.claude/settings.local.json`, managed settings, `plugin.json`, `.claude-plugin`, `marketplace.json`, `hooks/hooks.json`, `.claude/skills`, `.claude/agents` nem `.claude/commands`: as strings não existem nos binários. Os `settings.json` que aparecem são os do próprio app (`str@0xa90ae0e`, `0x9fae7d0`).

O que a referência lê do espaço do Claude Code:

- [F] A pasta pessoal do Claude, só para abri-la no Finder ("Open Claude's personal configuration folder…"). Usa `CLAUDE_CONFIG_DIR` do ambiente e, sem ele, `~/.claude`.
  - `_misc/_closure_1__0170e338.c:104,122,207` — `claude_agent::init::{closure#1}::{closure#1}` (`home_dir`, busca da chave de 17 bytes `CLAUDE_CONFIG_DIR`, junção com `.claude`).
- [F] Os nomes `CLAUDE.md`, `CLAUDE.local.md` e `.claude/CLAUDE.md`, para montar o `claudeMdExcludes` do mount (G16; `str@0x9feed23`).

**Prepare script.** [F] O app procura primeiro `.delta/prepare` e, se não existir, `.agents/prepare`. Com os dois presentes, o legado vence. Isso inverte a leitura de `settings-reference.md` §1.2, que trata `.agents/prepare` como principal.

- `_misc/_closure_0__033c3964.c:503-506` — `worktree_mount::prepare_checkout::{closure#0}`: junta a raiz do checkout com a string de 14 bytes em `0xa04baf3` (`.delta/prepare`) e faz `symlink_metadata`.
- `:663-683`: só quando o erro é "não encontrado", tenta a de 15 bytes em `0xa04bb01` (`.agents/prepare`).
- Não há cache nem watcher: o caminho é resolvido a cada preparação.

**Skills.** [F] O diretório global é observado e recarregado (`agent_skills::global_skills::{watch_global_skills, register_skills_watch, refresh_global_skills_inner}`). Não é hook, mas é o único "reload ao mudar o arquivo" perto do assunto.

**Turnos ACP.** Precedência, junção, deduplicação e recarga são do Claude Code.

- [F] O adapter fixa `settingSources: ["user","project","local"]` e `cwd: request.cwd` (adapter `src/v2/agent.ts`, `openQuery`).
  - A chave vem antes do espalhamento das opções do cliente, então um cliente poderia trocá-la por `_meta.claudeCode.options.settingSources`.
  - A referência não troca. O `_meta` dela só leva env, `extraArgs` (`summarized`) e `enabledPlugins` com `delta@zed-industries` (`_misc/new_session_request_02ab91bc.c:164-371,450,501,534,670,699`).
- [I] O cwd é o checkout gerenciado (mount), não o checkout original da pessoa. As settings "project" e "local" são as cópias que existem no mount. Um `.claude/settings.local.json` fora do git não iria para lá, a não ser que o mount copie arquivos ignorados, o que não verifiquei.

## 4. Schema

**Motor próprio.** Nada: sem matcher, tipo de handler, `timeout`, `async`, `once`, `statusMessage`, `shell`, interpolação nem lista de env vars. [F] Seção 1.

**Prepare script.** É o único "schema" e é implícito. [F] `_misc/_closure_0__033c3964.c`:

- Precisa ser arquivo regular, depois de seguir symlink (`:531`, `:580`). Precisa ter algum bit de execução (`:581`). Sem isso, falha com "… must be a regular file" ou "… must be executable" (`:622-636`; `str@0xb68568b`, `0xb6856a1`).
- Roda o arquivo direto, sem shell e sem argumentos. Por isso precisa de shebang [I]. O programa é o próprio caminho e a lista de argumentos é vazia (`:600-607`).
- O cwd é a raiz do checkout (`:612-616`).
- O mapa de variáveis a acrescentar é vazio (`:608-609`). [I] O processo herda o ambiente do app e não recebe as variáveis `DELTA_*` que o terminal do agente recebe (`m4-reference-tools-deep.md`).
- Não vi timeout nem limite de saída (seção 7).

**Turnos ACP.** É o schema do Claude Code 2.1.323. A referência não interfere.

## 5. Entrada JSON

**Motor próprio.** Não há. [F] O prepare script também não recebe entrada: nem argumentos, nem variáveis próprias, nem JSON. Não vi stdin configurado [I].

**`transcript_path`.**

- [F] A referência não tem JSONL próprio: o transcript é relacional e replicado (como na ADR 0002 do Trama).
- Turnos ACP:
  - O Claude Code calcula o próprio `transcript_path`. [F] O adapter mantém a persistência ligada (`openQuery(…, { persist = true })`; só passa `persistSession: false` quando `persist` é falso).
  - [I] Então o caminho aponta para o JSONL do Claude Code na pasta de config do agente, com o mount como cwd. O arquivo existe, mas não é a thread da referência.
- [I] O que a referência tem de mais próximo de um "arquivo de transcript" para entregar a um hook:
  - `thread show` imprime campos do transcript como JSON;
  - `thread watch` assina a thread como JSONL;
  - `thread request` imprime as mensagens do request ao modelo;
  - o JSONL "schema-1" do contrato "Record conversations" (`m4-reference-runtime.md` §1; `cli-help.txt`).

## 6. Saída

**Motor próprio.** Não há protocolo de saída: nada de exit 2, JSON na stdout, `decision`, `updatedInput`, `additionalContext` nem `stop_hook_active`. [F] Seção 1.

**Prepare script.** [F] `_misc/_closure_0__033c3964.c`:

- Só o status de saída importa. O app espera com `Child::status` (`:160`), não com `output`, então a stdout não é lida.
- Status zero é sucesso (`:296-324`).
- Qualquer outro status, inclusive morte por sinal, é falha. A mensagem fica "{caminho} exited with {status}; run it manually from {raiz} to inspect its output" (`:325-338`; `str@0xb6856bb`, `0xb6856ca`, `0xb6856e3`).
- Erro ao iniciar o processo vira erro com o caminho no contexto (`:94-108`).
- [I] A própria mensagem pede para rodar o script à mão para ver a saída, então a saída não é capturada nem mostrada.

**Turnos ACP.** As decisões dos hooks valem dentro do Claude Code; a referência só vê o efeito no stream ACP. [F] Os callbacks do adapter sempre devolvem `{continue: true}` (seção 2).

## 7. Execução

**Prepare script.**

- **Quando.** É aguardado dentro de `ThreadMounts::reconcile_locked` → `ThreadMounts::prepare_checkout`, sob `CheckoutLeases::acquire`.
  - [F] `__trama_app/app/thread_mounts/ThreadMounts_/reconcile_locked/_closure_0___00a530ac.c:210` (a future do reconcile contém a do prepare) e `__trama_app/app/thread_mounts/ThreadMounts_/prepare_checkout/_closure_0_/_closure_0_/_closure_0___0114742c.c` (`CheckoutLeases::acquire::<…prepare_checkout…>`).
  - No headless, roda em `trama_headless::build_tool_environment`, antes do turno (`_misc/_closure_0__01697fbc.c:4`).
  - A UI diz que roda "on every worktree Delta creates" (`str@0x95c958c`) e "configures every managed checkout Delta creates" (bloco `str@0x95ba122`).
- **Ordem e paralelismo.** Um script por checkout, sem fila de hooks. [I] Checkouts diferentes podem preparar em paralelo; não verifiquei.
- **Timeout.** [F] Não há timer na future de `prepare_checkout`. Existe `gpui::util::WithTimeout` em volta de `Command::output` em outro lugar do app, mas não aqui.
- **Sandbox.** [F] A função não chama nada do sandbox. [I] O sandbox do terminal vale só para a tool `terminal` (H13), então o prepare roda sem sandbox.
- **Arquivo ausente.** [F] Se nenhum dos dois caminhos existe, o resultado é sucesso sem rodar nada (`:523-525`). Outros erros de `stat` viram falha com o caminho no contexto (`:714-723`).
- **Cancelamento.** [I] Descartar a future descarta o `Child`. Se isso mata o processo, não verifiquei.
- **Efeito da falha.**
  - App: `TramaWindow::handle_prepare_checkout_failure` monta um `ErrorReport` "Running .agents/prepare failed" com a sugestão "Debug" e o põe no `ThreadView` (`_misc/handle_prepare_checkout_failure_00864adc.c:264-310`; `str@0x95cbbb8`, `0x95cbc20`). O slot do worktree fica marcado como falho (`_misc/_closure_1__010a7568.c:38` — `WorktreeMounts::fail_worktree_mount_slot`).
  - O "Debug" abre uma thread nova com ".agents/prepare failed in this worktree. Please debug it and propose fixes" (`TramaWindow::create_prepare_script_debug_thread`, `_misc/create_prepare_script_debug_thread_0086abe4.c:25-26`; `str@0x95c9605`). [I] A ligação entre o botão e essa função vem do nome.
  - Headless: loga o erro com o caminho e grava "Running .agents/prepare failed" como mensagem de erro da thread (`_misc/_closure_0__01697fbc.c:379` — `Thread::set_error_message`; `str@0x9dc9694`). Se o turno segue depois disso, não verifiquei.

**Turnos ACP.** Tudo do Claude Code: paralelismo, timeout padrão, shell e cwd (o mount). [I] O ambiente dos hooks herda o do processo do Claude Code. Isso inclui o que o adapter passa (`process.env` dele, o env do cliente e `CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS=1`, em `src/v2/agent.ts`) e, portanto, as variáveis da referência: `DELTA_CURRENT_THREAD_ID`, `DELTA_CLI_INTEGRATION=acp_agent`, `DELTA_CLI` e `DELTA_ACP_SESSION`.

## 8. Segurança

- **Confiança no projeto.** [F] Não existe.
  - `prepare_checkout` roda o script do repositório sem perguntar nada.
  - No índice de nomes, os únicos símbolos com `trust` são de TLS (`security_framework`, `webpki`, `rustls`) e do `gix`.
  - As strings "Restricted mode prevents: Project settings… / Trust all projects in parent directory" (`str@0xb52032d`) ficam no meio dos exemplos da galeria de componentes `ui::components::*` herdada do Zed ("New York", "$100,000"). [I] É texto de exemplo, sem uso no app.
- **`disableAllHooks` / `allowManagedHooksOnly`.** [F] Não existem.
- **Aviso quando hooks mudam.** [F] Não existe.
- **Git.** [F] Os scripts git do app rodam com `core.hooksPath=/dev/null` (`settings-reference.md` §2.9). No sandbox do terminal, os hooks e o config do git ficam só leitura (H13), com a exceção da H40.
- **Turnos ACP.** É a política do Claude Code. [I] No modo SDK, o Claude Code não mostra o diálogo de confiança da pasta. Então os hooks do `.claude/settings.json` versionado no repositório rodariam no mount sem confirmação. Não verifiquei no binário `claude`.

## 9. Como a saída aparece e se é persistida

**Motor próprio.**

- Não há saída de hook. A falha do prepare aparece como `ErrorReport` no `ThreadView`, com "Debug" (seção 7).
- No headless, vira a mensagem de erro da thread, que fica no documento replicado, não numa tabela.
- [F] Nenhuma tabela nem migration de hook (seção 1).

**Turnos ACP.**

- [F] Os eventos de ciclo de vida de hook não chegam à referência.
  - No caminho v1, o adapter descarta `hook_started`, `hook_progress` e `hook_response` (`src/v1/acp-agent.ts`).
  - No caminho v2, que é o da referência, `openQuery` não liga `includeHookEvents`, então o SDK nem emite esses eventos (`src/v2/agent.ts`).
- [F] As mensagens de sistema `informational` com nível diferente de `info` viram `notice` ACP. As de nível `info` são descartadas (`src/v2/reports.ts`).
  - O adapter reconhece o prefixo de quem fala ("{nome} says: ", regex `HOOK_SPEAKER` em `src/session-notices.ts`) e junta as linhas.
- [F] A referência recebe `v2::client::Notice` e guarda como bloco do transcript (`thread::message_segment::{AgentNotice, NoticeBlock}`), passando antes por `acp_harness::redact_notice`.
- [I] Avisos e erros gerados por hooks do Claude Code aparecem na thread como notice, com segredos mascarados, e são persistidos e sincronizados com o resto do transcript. A saída normal de hook não aparece.

## 10. Settings ligadas a hooks

[F] Nenhuma setting de hook (`settings-reference.md` §2.16). O que fica perto:

| Item | Tipo / onde | Padrão | Fonte |
|---|---|---|---|
| Página "Prepare script" (`thread.prepare-script`; palavras de busca `prepare`, `script`, `setup`) | sem chave; o arquivo do repositório é a configuração | sem script | `str@0x95ba122`, `0x9d33061`; `trama_app::prepare_script_settings::PrepareScriptSettingsView` (`_misc/render_00618db8.c`) |
| Ação `CreatePrepareScript` ("Creates a setup script for preparing the current project.") e botão "Create with Delta" | abre uma thread com "Please create .agents/prepare. This script must run fast (it happens on every worktree Delta creates). We'd like it to: * " para a pessoa completar | — | `str@0x95c958c`; `_misc/create_prepare_script_thread_0085f240.c:25-26` |
| `native.sandbox.enabled` | bool | `false` | `settings-reference.md` §2.8 |
| `native.play_sound_when_agent_done` ("Agent Completion Sound") | bool | ? | análogo fixo de `Notification`/`Stop` (`settings-reference.md` §2.10) |

## 11. Skills, plugins e a ligação com hooks

**Skills.** Existem (`settings-reference.md` §2.14, `m4-reference-runtime.md`).

- [F] O frontmatter do `SKILL.md` só reconhece `name`, `metadata`, `description`, `user-invocable` e `disable-model-invocation`. O resto é ignorado em silêncio.
  - `__agent_skills/SkillFrontmatter_as_serde_core_fb0a4c8230443035_/de/Deserialize_/deserialize/__FieldVisitor__070e2d70.c:102-128`; `str@0xb396dbb`.
  - Não há `hooks` nem `allowed-tools` (zero ocorrências de `allowed-tools`).
- Os perfis de agente (`ProfileSettings`) também não têm hooks (`settings-reference.md` §2.7).

**Plugins.** [F] Não há sistema de plugins para o runtime da referência: as strings `plugin.json`, `.claude-plugin` e `marketplace.json` não existem.

**O plugin `delta@zed-industries` é um plugin do Claude Code, não da referência.**

- [F] O app liga esse plugin em cada sessão ACP pelo `_meta` (`_misc/new_session_request_02ab91bc.c:670-699`).
- [F] O CLI registra a integração como "The Delta plugin for Claude Code" (`delta integration register`; `cli-str` bloco de `runner serve`, "claude-codeThe Delta plugin for Claude Code"; símbolo `CloudSession::register_claude_code_plugin`, `_misc/register_claude_code_plugin_023efbb0.c`).
- [F] "Open in Claude Code" abre a thread compartilhada no Claude Code "through the Delta plugin" (`str@0xa07089d`).
- [F] O instalador pede para fechar "background Delta clients (including Claude Code plugin sessions)" (`str@0x9fde45e`).
- [I] O plugin usa hooks do Claude Code para chamar o contrato de gravação do CLI:
  - `thread create --source claude-code --external-id <session>`;
  - `append` com JSONL schema-1;
  - `watch --owner-pid`;
  - `capture start|stop`, cuja ajuda diz que o produtor "starts capture before the call runs and stops it after". Isso casa com `PreToolUse`/`PostToolUse`.
  - Isso explica a variável `DELTA_CLI` no env da sessão ACP. Não confirmei: o plugin não está no binário, e a cópia instalada ficaria em `~/.claude`, que não li.

## 12. G09 contra o código

G09: "Como na referência: o Trama não dispara hooks em turnos ACP. O agente roda os hooks do Claude Code (settings de usuário, projeto e local). Os hooks de `.trama` só valem para turnos de provider."

- **Confirmado [F].** A referência não dispara hooks em turno ACP. Ela não dispara hooks em turno nenhum (seção 1).
- **Confirmado [F].** O agente carrega `user`, `project` e `local` (adapter `src/v2/agent.ts`), com cwd no mount.
- **Nuances que a G09 não diz:**
  1. O adapter registra 9 callbacks próprios de hook (seção 2). Eles coexistem com os do usuário e só observam. Um adapter ACP do Claude depende de hooks para montar o próprio stream: subagentes, preview de edição, plan mode, troca de modelo, resumo de compactação e plano de tarefas.
  2. Além das três fontes, valem as managed settings da máquina (política do Claude Code) e os hooks dos plugins habilitados. A referência habilita o próprio plugin em toda sessão (seção 11).
  3. [I] "Projeto" e "local" são os arquivos do checkout gerenciado, não os do checkout original da pessoa (seção 3).
  4. [I] Os hooks do usuário rodam com as variáveis `DELTA_*` da sessão no ambiente (seção 7).
  5. [F] A referência só vê avisos e erros de hook como notice (seção 9).
  6. [F] O `settingSources` é escolha do adapter, e o cliente pode sobrescrevê-lo pelo `_meta`. [I] No Trama, que não instala o agente (#71), quais settings valem depende da versão do adapter que a pessoa declarar.

---

## O que isto deixa em aberto para o M4b

- A D23 (motor com `command` e `http`, leitura de `~/.trama/`, `<projeto>/.trama/` e dos arquivos do Claude Code) não tem precedente na referência: forma, precedência, confiança, timeout, saída e persistência são decisões do Trama.
- O prepare script é o único comportamento de hook da referência e ainda não foi decidido no Trama (nenhum grill o menciona). Pontos para decidir:
  - se entra, e como `WorktreeCreate` ou como script fixo;
  - a ordem `.delta` × `.agents` × `.trama`;
  - o efeito da falha no turno.
- `transcript_path` não tem resposta na referência. As candidatas estão na seção 5.
- Para a UI, a única pista da referência é a do ACP: só avisos e erros de hook viram notice no transcript, com redação de segredos.

## Lacunas

- **Conteúdo do plugin `delta@zed-industries`.** Não confirmei que ele usa hooks, nem quais eventos e comandos usa. Ele não está no binário, e a cópia instalada ficaria em `~/.claude`.
- **Prepare script:**
  - para onde vão stdout e stderr;
  - se o cancelamento mata o processo;
  - se o turno segue depois da falha, no app e no headless;
  - se roda também nos forks isolados dos subagentes ("Couldn't prepare the subagent's worktrees", `str@0x9f910a7`) e a cada montagem ou só na criação;
  - o comportamento em Linux e Windows.
- **Laço do turno.** O corpo de `TurnRunner::run_rounds` não está decompilado. A ausência de hooks ali vem das strings e dos pontos de spawn.
- **Notice no v2.** Não confirmei que a referência declara alguma capacidade de notice no `initialize`. No caminho v2, o adapter emite o notice sem checar capacidade.
- **Claude Code em modo SDK.** Não verifiquei no binário `claude` a política de confiança da pasta nem o padrão de timeout e o paralelismo dos hooks.
- **Settings "local" no mount.** Não verifiquei se o mount copia arquivos ignorados pelo git, como `.claude/settings.local.json`.
