# Hooks do Claude Code: especificação pública (para o grill do M4b)

Pesquisa feita em 2026-11-19 só sobre a documentação oficial (`code.claude.com/docs`, que é para onde
`docs.claude.com/.../claude-code/...` aponta hoje). Nenhuma configuração, transcript ou sessão real foi lida.

**Versão.** O `claude --version` desta máquina responde `2.1.327`, não `2.1.325`. A documentação publicada
acompanha a versão mais recente, `2.1.329`, lançada em 2026-11-19
(https://code.claude.com/docs/en/changelog). As diferenças que importam entre a 2.1.327 instalada e a
documentação estão no fim de cada seção e em "Lacunas". O MCP Context7 não estava disponível nesta sessão,
então as fontes são as páginas em Markdown baixadas direto (`https://code.claude.com/docs/en/<página>.md`).

Abreviações de URL usadas nas linhas "Fonte":

- `H` = https://code.claude.com/docs/en/hooks
- `HG` = https://code.claude.com/docs/en/hooks-guide
- `SR` = https://code.claude.com/docs/en/settings-reference
- `S` = https://code.claude.com/docs/en/settings
- `P` = https://code.claude.com/docs/en/permissions
- `SK` = https://code.claude.com/docs/en/skills
- `SA` = https://code.claude.com/docs/en/sub-agents
- `PC` = https://code.claude.com/docs/en/plugins/components
- `PM` = https://code.claude.com/docs/en/plugins/manifest-reference
- `PL` = https://code.claude.com/docs/en/plugins/loading
- `EV` = https://code.claude.com/docs/en/env-vars
- `CL` = https://code.claude.com/docs/en/changelog

Cada `#âncora` depois de uma abreviação é a seção da página.

---

## 1. Eventos

### 1.1 Lista atual

A lista oficial tem 33 eventos, exatamente os 33 do briefing. Nenhum mudou de nome e nenhum evento novo de
hook em settings apareceu além deles (Fonte: `H#hook-lifecycle`, `HG#how-hooks-work`).

Duas novidades de forma, que não são eventos novos:

- **Quinto tipo de handler, `mcp_tool`**: chama uma tool de um servidor MCP já configurado
  (`H#mcp-tool-hook-fields`). Ver seção 3.
- **Mods**: um plugin pode registrar hooks como funções JavaScript que rodam dentro do processo do Claude
  Code e desenham na interface. Esses hooks têm eventos próprios (por exemplo `tool.check`) e documentação
  separada; os hooks desta nota continuam funcionando ao lado deles (`H` introdução;
  https://code.claude.com/docs/en/plugins/mods/events). Fora do escopo desta nota.

Cadências (`H#hook-lifecycle`): por sessão (`SessionStart`, `SessionEnd`); por turno (`UserPromptSubmit`,
`Stop`, `StopFailure`); por chamada de tool no loop (`PreToolUse`, `PostToolUse`), exceto a tool
`EndConversation`, que não dispara nenhum dos dois.

### 1.2 Matriz de resumo

Legenda de handlers: C = `command`, H = `http`, M = `mcp_tool`, P = `prompt`, A = `agent`.

| Evento | Bloqueia? (exit 2) | Matcher sobre | Handlers aceitos |
|---|---|---|---|
| `SessionStart` | Não | `source` | C, M |
| `Setup` | Não | `trigger` | C |
| `InstructionsLoaded` | Não | `load_reason` | C, H, M |
| `UserPromptSubmit` | Sim | sem matcher | C, H, M, P, A |
| `UserPromptExpansion` | Sim | `command_name` | C, H, M, P, A |
| `MessageDisplay` | Não (só troca o texto na tela) | sem matcher | C, H, M |
| `PreToolUse` | Sim | `tool_name` | C, H, M, P, A |
| `PermissionRequest` | Não por exit 2; decide por JSON | `tool_name` | C, H, M, P |
| `PermissionDenied` | Não | `tool_name` | C, H, M, P, A |
| `PostToolUse` | Não (stderr vai ao Claude) | `tool_name` | C, H, M, P, A |
| `PostToolUseFailure` | Não (stderr vai ao Claude) | `tool_name` | C, H, M, P, A |
| `PostToolBatch` | Sim (para o loop) | sem matcher | C, H, M, P, A |
| `Notification` | Não | `notification_type` | C, H, M |
| `SubagentStart` | Não | `agent_type` | C, H, M |
| `SubagentStop` | Sim (subagente continua) | `agent_type` | C, H, M, P, A |
| `TaskCreated` | Sim (desfaz a criação) | sem matcher | C, H, M, P, A |
| `TaskCompleted` | Sim (task fica aberta) | sem matcher | C, H, M, P, A |
| `Stop` | Sim (Claude continua) | sem matcher | C, H, M, P, A |
| `StopFailure` | Não (saída ignorada) | `error` | C, H, M |
| `TeammateIdle` | Sim (teammate continua) | sem matcher | C, H, M, P, A |
| `ConfigChange` | Sim (exceto `policy_settings`) | `source` | C, H, M |
| `CwdChanged` | Não | sem matcher | C, H, M |
| `DirectoryAdded` | Não | `source` | C, H, M |
| `FileChanged` | Não | nome do arquivo | C, H, M |
| `WorktreeCreate` | Sim (qualquer código ≠ 0 falha) | sem matcher | C, H, M |
| `WorktreeRemove` | Sim (qualquer código ≠ 0 falha) | sem matcher | C, H, M |
| `PreCompact` | Sim | `trigger` | C, H, M |
| `PostCompact` | Não | `trigger` | C, H, M |
| `PreModelSwitch` | Sim | modelo de destino (nome canônico) | C, H, M |
| `PostModelSwitch` | Não | modelo de destino (nome canônico) | C, H, M |
| `Elicitation` | Sim (recusa) | nome do servidor MCP | C, H, M |
| `ElicitationResult` | Sim (vira `decline`) | nome do servidor MCP | C, H, M |
| `SessionEnd` | Não | `reason` | C, H, M |

Fonte: `H#exit-code-2-behavior-per-event`, `H#matcher-patterns`, `H#prompt-based-hooks` (lista de tipos por
evento). Um `prompt` ou `agent` em evento que não aceita o tipo: a doc não diz o que acontece, exceto em
`PermissionRequest`, onde o `agent` é pulado e o fluxo segue (`H#prompt-based-hooks`).

### 1.3 Tabelas por evento

Os campos comuns (seção 2) não se repetem abaixo. "Saída" lista só o que o evento lê além dos campos
universais (`continue`, `stopReason`, `systemMessage`, `terminalSequence`, seção 4).

#### SessionStart

| | |
|---|---|
| Dispara | Sessão nova ou retomada. Em sessão interativa roda em segundo plano, mas a primeira resposta do Claude espera o hook terminar. `/resume` dentro da sessão espera o hook. |
| Matcher | `source`: `startup`, `resume` (`--resume`, `--continue`, `/resume`), `clear`, `compact`, `fork` (`--fork-session`, `/fork`, `/branch`, mover para segundo plano). |
| Entrada | `source`; `model` (opcional, pode faltar); `agent_type` (com `--agent`); `session_title` (se houver título custom). Em `resume`/`fork` com resposta prévia: `seconds_since_last_response`, `context_tokens`, `prompt_cache_likely_expired`, `estimated_cache_write_usd` (v2.1.251+). |
| Saída | `hookSpecificOutput.additionalContext` (ou stdout em texto puro) entra no contexto antes do primeiro prompt; `initialUserMessage` (só em `-p`, vira o primeiro turno); `sessionTitle` (em `startup`, `resume`, `fork`); `watchPaths` (lista absoluta para `FileChanged`); `reloadSkills: true` (reescaneia skills depois dos hooks). Não bloqueia. Tem `CLAUDE_ENV_FILE`. Só `command` e `mcp_tool`; o `mcp_tool` é pulado na partida (MCP ainda não conectado) e roda em `clear`/`compact`. |
| Fonte | `H#sessionstart`, `H#sessionstart-input`, `H#sessionstart-decision-control`, `H#persist-environment-variables`, `H#events-that-fire-before-mcp-servers-are-available` |

#### Setup

| | |
|---|---|
| Dispara | Só com `claude --init-only`, ou `-p` com `--init` ou `--maintenance`. Nunca na partida normal. `--init-only` roda Setup e `SessionStart` (`startup`) e sai. |
| Matcher | `trigger`: `init`, `maintenance`. |
| Entrada | `trigger`. |
| Saída | Nenhuma: todos os campos JSON são descartados, exit code ignorado. Tem `CLAUDE_ENV_FILE`. Só `command`. |
| Fonte | `H#setup`, `H#setup-input`, `H#setup-decision-control` |

#### InstructionsLoaded

| | |
|---|---|
| Dispara | Quando um `CLAUDE.md` ou `.claude/rules/*.md` entra no contexto: na partida e em carga preguiçosa (subdiretório com `CLAUDE.md` aninhado, regra com `paths:`). Não dispara quando o `AGENTS.md` é lido direto pela opção "Project instructions"; dispara se um `CLAUDE.md` importa o `AGENTS.md`. Roda assíncrono. |
| Matcher | `load_reason`: `session_start`, `nested_traversal`, `path_glob_match`, `include`, `compact`. |
| Entrada | `file_path`, `memory_type` (`User`, `Project`, `Local`, `Managed`), `load_reason`, `globs` (só `path_glob_match`), `trigger_file_path` (carga preguiçosa), `parent_file_path` (só `include`). |
| Saída | Nenhuma; JSON descartado, exit ignorado. Só observação. |
| Fonte | `H#instructionsloaded` |

#### UserPromptSubmit

| | |
|---|---|
| Dispara | Prompt enviado, antes de o Claude processar. Também em turnos que o Claude Code inicia: tarefa agendada da sessão (`/loop`), subagente em segundo plano reportando, mensagem de outra sessão. Timeout padrão 30 s para C/H/M. Timeout cancela o hook e descarta a saída; o prompt segue sem o contexto, salvo `onFailure: "block"`. |
| Matcher | Não tem. |
| Entrada | `prompt` (com `[Pasted text #N]` expandido; pode vir entre `<pasted_content id="…">`), `session_title` (se houver). Num `/skill` digitado, recebe a linha como digitada, não a skill expandida. |
| Saída | `decision: "block"` + `reason` (mostrado ao usuário, não vai ao contexto); `hookSpecificOutput.additionalContext` ou stdout em texto puro entram no contexto; `sessionTitle`; `suppressOriginalPrompt` (tira o prompt da mensagem de bloqueio). Não reescreve o prompt. |
| Fonte | `H#userpromptsubmit`, `H#userpromptsubmit-input`, `H#userpromptsubmit-decision-control`, `H#what-a-blocked-prompt-leaves-behind` |

#### UserPromptExpansion

| | |
|---|---|
| Dispara | Quando um comando digitado (skill, comando custom, prompt MCP) se expande em prompt, antes de chegar ao Claude. Cobre o caminho que `PreToolUse` no tool `Skill` não pega: `/skill` digitado direto. |
| Matcher | `command_name` (nomes de skills/comandos). |
| Entrada | `expansion_type` (`slash_command` ou `mcp_prompt`), `command_name`, `command_args`, `command_source` (ex.: `plugin`), `prompt`. |
| Saída | `decision: "block"` + `reason` (ao usuário); `additionalContext` junto do prompt expandido. |
| Fonte | `H#userpromptexpansion` |

#### MessageDisplay

| | |
|---|---|
| Dispara | Enquanto o texto do assistente é exibido, uma vez por lote de linhas completas. Em `-p` e no Agent SDK, uma vez por mensagem, com o texto inteiro. Mensagem só com tool call não dispara. Timeout padrão 10 s; falha ou timeout mostra o texto original. |
| Matcher | Não tem. |
| Entrada | `turn_id`, `message_id` (UUID local, não o `msg_…` da API), `index`, `final`, `delta`. |
| Saída | `hookSpecificOutput.displayContent` troca o texto na tela. Só exibição: transcript e o que o Claude vê ficam com o original. `systemMessage` e `continue` descartados. |
| Fonte | `H#messagedisplay` |

#### PreToolUse

| | |
|---|---|
| Dispara | Depois de o Claude montar os parâmetros, antes de executar a tool. Toda tool exceto `EndConversation` (built-ins como `Bash`, `PowerShell`, `Edit`, `Write`, `Read`, `Glob`, `Grep`, `Agent`, `Workflow`, `WebFetch`, `WebSearch`, `AskUserQuestion`, `ExitPlanMode`, e tools MCP). Não dispara para arquivos citados com `@` no prompt. Roda antes da checagem de permission mode, em todos os modos. |
| Matcher | `tool_name`. Um matcher `Bash` também roda para comandos da tool `Monitor` (v2.1.314+), mas lá `allow` e `updatedInput` não valem. |
| Entrada | `tool_name`, `tool_input` (esquema por tool, `file_path` sempre absoluto), `tool_use_id`; `mcp_server` `{name, source}` para tools MCP (v2.1.274+). |
| Saída | `hookSpecificOutput.permissionDecision`: `allow` (pula o prompt, mas regras deny/ask continuam valendo), `deny`, `ask`, `defer` (só em `-p` e com uma única tool call no turno); `permissionDecisionReason`; `updatedInput` (substitui o input inteiro); `additionalContext`. `decision`/`reason` no topo estão obsoletos (`approve`→`allow`, `block`→`deny`). Exit 2 = deny com stderr como motivo. |
| Fonte | `H#pretooluse`, `H#pretooluse-input`, `H#pretooluse-decision-control`, `H#defer-a-tool-call-for-later`, `HG#hooks-and-permission-modes` |

#### PermissionRequest

| | |
|---|---|
| Dispara | Quando o Claude Code vai pedir permissão ao usuário, ou quando negaria sozinho uma chamada que não pode perguntar (ex.: subagente em segundo plano em `-p`). Se ninguém decide, nega. Com `--permission-prompt-tool` ou `canUseTool`, roda em paralelo com o host e vale quem decidir primeiro. Não roda para pedido de rede de comando em sandbox. |
| Matcher | `tool_name`. Mesma regra do `Monitor` que `PreToolUse`. |
| Entrada | `tool_name`, `tool_input` (sem `tool_use_id`), `mcp_server` (tools MCP), `permission_suggestions` (lista de "permission update entries"). |
| Saída | `hookSpecificOutput.decision`: `behavior` `allow`/`deny`; com `allow`: `updatedInput`, `updatedPermissions` (entradas `addRules`, `replaceRules`, `removeRules`, `setMode`, `addDirectories`, `removeDirectories`, com `destination` `session`/`localSettings`/`projectSettings`/`userSettings`); com `deny`: `message`, `interrupt`. Exit 2 sem `decision` não muda nada. Não pode aprovar o que uma regra deny recusa. `prompt` com `ok:false` não tem efeito; `agent` é pulado. |
| Fonte | `H#permissionrequest`, `H#permissionrequest-decision-control`, `H#permission-update-entries` |

#### PermissionDenied

| | |
|---|---|
| Dispara | Só no auto mode, quando o classificador nega uma chamada (inclusive negação sem veredito). Não dispara em negação manual, em bloqueio por `PreToolUse` nem por regra deny. |
| Matcher | `tool_name`. |
| Entrada | `tool_name`, `tool_input`, `tool_use_id`, `reason`, `mcp_server` (MCP). |
| Saída | `hookSpecificOutput.retry: true` avisa o modelo que pode tentar de novo (não desfaz a negação; ignorado sem veredito). Exit 2 e stderr ignorados. `prompt`/`agent` rodam mas a saída é descartada. |
| Fonte | `H#permissiondenied` |

#### PostToolUse

| | |
|---|---|
| Dispara | Logo depois de uma tool terminar com sucesso. Em chamadas paralelas, dispara em paralelo. Não dispara para escrita feita por `Bash` ou processo externo (use `FileChanged`). Se o turno é encerrado por `Ctrl+Enter`, os hooks têm 10 s. |
| Matcher | `tool_name`. |
| Entrada | `tool_name`, `tool_input`, `tool_response` (objeto estruturado da tool, ex. Write `{filePath, type}`; Agent traz `status`, `agentId`, `content`, `resolvedModel`, `totalTokens`, `usage` etc.; Bash pode trazer `bashEditDiff`), `tool_use_id`, `duration_ms`, `mcp_server`. |
| Saída | `decision: "block"` + `reason` (adiciona o motivo ao lado do resultado; o Claude ainda vê o original); `additionalContext`; `updatedToolOutput` (troca o resultado; precisa bater com o formato da tool, senão é ignorado em built-ins; MCP passa sem validar); `updatedMCPToolOutput` (só MCP, legado); `classifierContext` (nota para o classificador do auto mode, até 2.000 caracteres por chamada, v2.1.236+). Exit 2 mostra stderr ao Claude. |
| Fonte | `H#posttooluse`, `H#posttooluse-input`, `H#posttooluse-decision-control`, `H#annotate-a-result-for-the-auto-mode-classifier` |

#### PostToolUseFailure

| | |
|---|---|
| Dispara | Tool que começou a executar e falhou (erro lançado ou resultado de erro MCP). Não dispara para tool desconhecida, input inválido (nem `PreToolUse` dispara) ou permissão negada. |
| Matcher | `tool_name`. |
| Entrada | `tool_name`, `tool_input`, `tool_use_id`, `error` (texto, formato instável; Bash começa com `Exit code N`), `is_interrupt`, `duration_ms`, `mcp_server`. |
| Saída | `additionalContext`. Não reescreve o erro. Exit 2 mostra stderr ao Claude. |
| Fonte | `H#posttoolusefailure` |

#### PostToolBatch

| | |
|---|---|
| Dispara | Uma vez depois que todas as tool calls de um lote resolvem, antes da próxima chamada ao modelo. |
| Matcher | Não tem. |
| Entrada | `tool_calls`: lista de `{tool_name, tool_input, tool_use_id, tool_response}`, com `tool_response` no formato serializado que o modelo recebe (diferente do `PostToolUse`). |
| Saída | `additionalContext` (injetado uma vez antes da próxima chamada). `decision: "block"` ou `continue: false` param o loop antes da próxima chamada ao modelo; o motivo aparece como aviso e fica na conversa. |
| Fonte | `H#posttoolbatch` |

#### Notification

| | |
|---|---|
| Dispara | Quando o Claude Code emite uma notificação, mesmo com notificações de desktop desligadas. `permission_prompt` só depois de ~6 s sem digitação (use `PermissionRequest` para sinal imediato); `idle_prompt` ~60 s depois da resposta. |
| Matcher | `notification_type`: `permission_prompt`, `idle_prompt`, `auth_success`, `auth_storage_failure`, `elicitation_dialog`, `elicitation_url_dialog`, `elicitation_complete`, `elicitation_response`, `agent_needs_input`, `agent_completed`, `quota_auto_resume_fired`, `quota_auto_resume_stale`, `quota_auto_resume_disabled`, `plugin_notification`. |
| Entrada | `message`, `title` (opcional), `notification_type`. |
| Saída | Não bloqueia nem muda a notificação. `systemMessage` e `continue` descartados; `terminalSequence` funciona. |
| Fonte | `H#notification` |

#### SubagentStart

| | |
|---|---|
| Dispara | Quando o Claude cria um subagente com a tool `Agent`, quando retoma um subagente, e a cada mensagem nova de um teammate in-process. |
| Matcher | `agent_type`: `general-purpose`, `Explore`, `Plan`, `name` do frontmatter de agente custom, ou nome com escopo de plugin (`^meu-plugin:revisor$`). |
| Entrada | `agent_id`, `agent_type`. |
| Saída | `additionalContext` entra no contexto do subagente, antes do primeiro prompt dele (sem duplicar em reexecuções). Não bloqueia; exit 2 só mostra stderr no transcript do subagente. |
| Fonte | `H#subagentstart` |

#### SubagentStop

| | |
|---|---|
| Dispara | Quando um subagente termina de responder. Também para agentes internos do Claude Code (sugestões de prompt, `/btw`), com `agent_type` vazio ou o agente da sessão. |
| Matcher | `agent_type` (mesmos valores). Matcher que nomeia tipos não casa com `agent_type` vazio. |
| Entrada | `stop_hook_active`, `agent_id`, `agent_type`, `agent_transcript_path`, `last_assistant_message`, `background_tasks`, `session_crons`. |
| Saída | Igual ao `Stop`: `decision: "block"` + `reason` mantém o subagente rodando e entrega o `reason` como próxima instrução; `additionalContext` como feedback sem erro. Para injetar contexto no pai, use `PostToolUse` no `Agent`. |
| Fonte | `H#subagentstop` |

#### TaskCreated

| | |
|---|---|
| Dispara | Ao criar uma task pela tool `TaskCreate`. Não dispara em sessão sem as tools de task. |
| Matcher | Não tem. |
| Entrada | `task_id`, `task_subject`, `task_description` (opcional), `teammate_name` (opcional), `team_name` (obsoleto), `agent_id` (v2.1.290+). |
| Saída | Exit 2 ou `decision: "block"` + `reason`: apaga a task e devolve a mensagem ao Claude como erro da tool. `continue: false` ignorado. |
| Fonte | `H#taskcreated` |

#### TaskCompleted

| | |
|---|---|
| Dispara | Quando uma task vai ser marcada como concluída: via `TaskUpdate`, ou quando um teammate termina o turno com tasks em andamento. |
| Matcher | Não tem. |
| Entrada | `task_id`, `task_subject`, `task_description`, `teammate_name`, `team_name` (obsoleto), `agent_id`. |
| Saída | Exit 2 ou `decision: "block"`: a task fica aberta e o motivo volta ao modelo. `continue: false` + `stopReason`: no fim do turno de teammate, ele fica ocioso mesmo se outro hook bloqueia; em `TaskUpdate`, ignorado. |
| Fonte | `H#taskcompleted` |

#### Stop

| | |
|---|---|
| Dispara | Quando o agente principal termina de responder. Não dispara em interrupção do usuário; erro de API dispara `StopFailure`. |
| Matcher | Não tem. |
| Entrada | `stop_hook_active`, `last_assistant_message`, `background_tasks` (`id`, `type`, `status`, `description`, `command`, `agent_type`, `server`, `tool`, `name`), `session_crons` (`id`, `schedule`, `recurring`, `prompt`). |
| Saída | `decision: "block"` + `reason` (obrigatório) impede a parada e o `reason` vira instrução; `hookSpecificOutput.additionalContext` continua a conversa como "Stop hook feedback", sem erro. Limite de 8 continuações seguidas (seção 5.6). |
| Fonte | `H#stop`, `H#stop-input`, `H#stop-decision-control` |

#### StopFailure

| | |
|---|---|
| Dispara | No lugar do `Stop` quando o turno termina por erro de API. |
| Matcher | `error`: `rate_limit`, `authentication_failed`, `oauth_org_not_allowed`, `account_on_hold`, `billing_error`, `invalid_request`, `model_not_found`, `server_error` (inclui HTTP 529), `max_output_tokens`, `cloud_credential_error` (v2.1.267+), `unknown`. Matcher exato aceita só letras, dígitos, `_` e `\|`. |
| Entrada | `error`, `error_details` (opcional), `last_assistant_message` (o texto do erro de API). |
| Saída | Ignorada, exceto `terminalSequence`. |
| Fonte | `H#stopfailure`, `H#matcher-patterns` |

#### TeammateIdle

| | |
|---|---|
| Dispara | Quando um teammate de agent team vai ficar ocioso depois do turno. |
| Matcher | Não tem. |
| Entrada | `teammate_name`, `team_name` (obsoleto), `agent_id` (v2.1.290+). |
| Saída | Exit 2 ou `decision: "block"` + `reason`: o teammate recebe o motivo e continua. `continue: false` + `stopReason`: fica ocioso mesmo que outro hook bloqueie. |
| Fonte | `H#teammateidle` |

#### ConfigChange

| | |
|---|---|
| Dispara | Mudança em arquivo de settings, de política gerenciada (`managed-settings.json`, `managed-settings.d/`) ou de skill durante a sessão. Não dispara para regras salvas pela própria sessão (`/permissions`, `/model`, "don't ask again"), settings gerenciados por servidor, MDM ou registro. |
| Matcher | `source`: `user_settings`, `project_settings`, `local_settings`, `policy_settings`, `skills`. |
| Entrada | `source`, `file_path` (opcional). |
| Saída | Exit 2 ou `decision: "block"`: a nova configuração não é aplicada à sessão (bloqueio ignorado em `policy_settings`). `reason` aceito mas nunca exibido; `systemMessage` e `continue` descartados. |
| Fonte | `H#configchange` |

#### CwdChanged

| | |
|---|---|
| Dispara | Quando um comando de shell na conversa principal muda o diretório (`cd`). |
| Matcher | Não tem. |
| Entrada | `old_cwd`, `new_cwd`. |
| Saída | `watchPaths` substitui a lista dinâmica do `FileChanged`; `systemMessage` vira notificação breve no terminal. Não bloqueia. Tem `CLAUDE_ENV_FILE`, limpo no próximo `CwdChanged`. |
| Fonte | `H#cwdchanged` |

#### DirectoryAdded

| | |
|---|---|
| Dispara | Depois de `/add-dir` ou do control request `register_repo_root` do SDK. Não dispara com `--add-dir` na partida, pela aba Workspace do `/permissions`, nem para diretório já coberto. Não espera o hook (timeout 600 s em segundo plano). |
| Matcher | `source`: `slash_command`, `register_repo_root`. |
| Entrada | `directory`, `source`. |
| Saída | Sem decisão. Em `slash_command`, o `systemMessage` vai ao Claude como contexto no próximo turno; em `register_repo_root`, só ao debug log. |
| Fonte | `H#directoryadded` |

#### FileChanged

| | |
|---|---|
| Dispara | Quando um arquivo vigiado muda em disco, por qualquer causa (watcher de filesystem). |
| Matcher | Dois papéis: monta a lista de vigilância (o valor é quebrado em `\|` e cada pedaço é um nome literal no diretório de trabalho; regex não serve) e filtra os grupos pelo basename do arquivo mudado. Matcher omitido casa com qualquer arquivo vigiado sem acrescentar nada à lista. |
| Entrada | `file_path`, `event` (`change`, `add`, `unlink`). |
| Saída | `watchPaths` (substitui a lista dinâmica); `systemMessage` como notificação. Não bloqueia. Tem `CLAUDE_ENV_FILE`. |
| Fonte | `H#filechanged` |

#### WorktreeCreate

| | |
|---|---|
| Dispara | Ao criar worktree por `--worktree`, `EnterWorktree`, subagente com `isolation: "worktree"`, workflow, sessão em segundo plano ou `claude remote-control` em modo worktree. Não dispara para `git worktree add` via Bash. Configurar o hook substitui o `git worktree` (e o `.worktreeinclude`). |
| Matcher | Não tem. |
| Entrada | `name` (slug, ex. `bold-oak-a3f2`). |
| Saída | `command`: caminho na última linha não vazia do stdout (sem JSON). `http`: `hookSpecificOutput.worktreePath`. Falha ou caminho ausente = criação falha. Caminho absoluto com `.`/`..` ou que passa por symlink dentro do repo é recusado. |
| Fonte | `H#worktreecreate` |

#### WorktreeRemove

| | |
|---|---|
| Dispara | Ao limpar uma worktree que um `WorktreeCreate` criou (saída da sessão com remoção, `ExitWorktree`, apagar sessão em segundo plano, limpeza do `remote-control`). Não dispara quando subagente ou workflow terminam. |
| Matcher | Não tem. |
| Entrada | `worktree_path`. |
| Saída | Só exit code: 0 = removida; ≠ 0 com o diretório ainda existindo = falha. JSON descartado. O Claude Code não apaga a branch. |
| Fonte | `H#worktreeremove` |

#### PreCompact

| | |
|---|---|
| Dispara | Antes de compactar. |
| Matcher | `trigger`: `manual` (`/compact`), `auto` (janela de auto-compact e compactação por ociosidade). |
| Entrada | `trigger`, `custom_instructions` (texto do `/compact` ou `null`). |
| Saída | Exit 2 ou `decision: "block"` bloqueia. Se proativa, a conversa segue sem compactar; se era recuperação de erro de limite de contexto, o erro aparece e o request falha. Com exit 0 sem bloqueio, o stdout vira instrução para o resumo (corte em 10.000 caracteres). `systemMessage` e `continue` descartados. |
| Fonte | `H#precompact`, `H#precompact-output` |

#### PostCompact

| | |
|---|---|
| Dispara | Depois da compactação. |
| Matcher | `trigger`: `manual`, `auto`. |
| Entrada | `trigger`, `compact_summary`. |
| Saída | Nenhuma decisão; `systemMessage` e `continue` descartados. |
| Fonte | `H#postcompact` |

#### PreModelSwitch

| | |
|---|---|
| Dispara | Antes de aplicar uma troca de modelo pedida pelo usuário ou cliente (`/model`, seletor, `/config`, fast mode, `set_model` do SDK ou Remote Control). Não dispara em troca automática (fallback, restauração no resume). v2.1.251+. Timeout padrão 30 s; timeout bloqueia a troca. |
| Matcher | Nome canônico do modelo de destino, sem sufixo `[1m]` (alias e IDs de provedor casam com o canônico). Sem nome canônico conhecido, roda todos os hooks. |
| Entrada | `from_model`, `to_model`, `requested_model`, `source` (`command`, `picker`, `sdk`), `context_tokens`, `prompt_cache_warm`, `cache_ttl`, `estimated_cache_write_usd`, `pricing`. |
| Saída | Exit 2 ou `decision: "block"` cancela. `permissionDecision` `allow` (pula a confirmação de cache quente), `deny`, `ask` (só `/model` interativo; nos outros casos vira recusa) + `permissionDecisionReason`. Sem `defer`, `updatedInput` ou `additionalContext`. Precedência `deny` > `ask` > `allow`. |
| Fonte | `H#premodelswitch`, `H#premodelswitch-decision-control` |

#### PostModelSwitch

| | |
|---|---|
| Dispara | Depois que o modelo da sessão muda, inclusive por fallback automático, `opusplan` e restauração no resume. Não dispara para substituição de um turno pela cadeia de fallback. |
| Matcher | Igual ao `PreModelSwitch`. |
| Entrada | Os campos do `PreModelSwitch`; `source` ganha `auto` e `resume`. |
| Saída | stdout em texto puro ou `additionalContext` vão ao Claude no próximo request (se não terminar em 5 s, vai no seguinte; só a saída da última troca). Não bloqueia. |
| Fonte | `H#postmodelswitch` |

#### Elicitation

| | |
|---|---|
| Dispara | Quando um servidor MCP pede input do usuário durante uma tool call. |
| Matcher | Nome do servidor MCP. |
| Entrada | `mcp_server_name`, `message`, `mode` (`form`/`url`), `url`, `elicitation_id`, `requested_schema`. |
| Saída | Com exit 0: `hookSpecificOutput.action` `accept` (+ `content`), `decline`, `cancel`; sem saída, o diálogo aparece. Exit 2 ou `decision: "block"` = `decline`. Recusa de um hook vence `accept`/`cancel` de outro. `reason`, `systemMessage`, `continue` descartados. |
| Fonte | `H#elicitation`, `H#other-ways-to-decline-an-elicitation` |

#### ElicitationResult

| | |
|---|---|
| Dispara | Depois que o usuário responde a uma elicitation, antes de a resposta ir ao servidor. Não roda quando um hook `Elicitation` já respondeu. Roda também em `decline`/`cancel` do usuário. |
| Matcher | Nome do servidor MCP. |
| Entrada | `mcp_server_name`, `action`, `mode`, `elicitation_id`, `content`. |
| Saída | Sem saída: passa inalterado. `action` `accept` + `content` (substitui tudo), `decline`, `cancel`. Exit 2 ou `decision: "block"` viram `decline`. |
| Fonte | `H#elicitationresult` |

#### SessionEnd

| | |
|---|---|
| Dispara | Fim da sessão. |
| Matcher | `reason`: `clear`, `resume`, `logout`, `prompt_input_exit`, `other` (`bypass_permissions_disabled` removido na v2.1.234). |
| Entrada | `reason`. |
| Saída | Nenhuma decisão; JSON descartado. Orçamento total de 1,5 s, ampliado até 60 s pelo maior `timeout` por hook em arquivos de settings (timeouts de plugin não contam), ou por `CLAUDE_CODE_SESSIONEND_HOOKS_TIMEOUT_MS`. |
| Fonte | `H#sessionend`, `EV` (`CLAUDE_CODE_SESSIONEND_HOOKS_TIMEOUT_MS`) |

---

## 2. Campos comuns da entrada

| Campo | Significado |
|---|---|
| `session_id` | ID da sessão. |
| `prompt_id` | UUID do prompt em processamento; casa com `prompt.id` do OpenTelemetry. Ausente antes do primeiro input. |
| `transcript_path` | Caminho do JSONL da conversa; escrito de forma assíncrona e pode estar atrasado. Para o texto final, use `last_assistant_message` em `Stop`/`SubagentStop`. |
| `cwd` | Diretório de trabalho quando o hook roda; segue `cd` e worktree (diferente de `CLAUDE_PROJECT_DIR`). |
| `scratchpad_dir` | Diretório de scratchpad da sessão, quando existe (v2.1.257+). |
| `permission_mode` | `default`, `plan`, `acceptEdits`, `auto`, `dontAsk`, `bypassPermissions`. O modo "Manual" chega como `default`. Nem todo evento recebe. |
| `effort` | Objeto `{level}` (`low` a `max`) em `PreToolUse`, `PostToolUse`, `Stop`, `SubagentStop` e outros com contexto de tool, em modelos com effort. |
| `hook_event_name` | Nome do evento. |
| `agent_id` | ID do subagente ou teammate in-process onde o hook disparou. |
| `agent_type` | Nome do agente (`Explore`, `security-reviewer`), presente com `--agent` ou dentro de subagente; o do subagente vence o do `--agent`. |

Só `SessionStart` recebe `model`, e nem sempre; não existe `$CLAUDE_MODEL`. Hooks de settings, managed e
plugins também rodam dentro de subagentes, com `agent_id`/`agent_type` na entrada.

Fonte: `H#common-input-fields`, `H#hook-locations`.

---

## 3. Tipos de handler e campos

### 3.1 Estrutura

Três níveis: evento → lista de grupos `{ "matcher", "hooks": [...] }` → handlers. Um arquivo de hooks de
plugin aceita ainda um `description` no topo. Fonte: `H#configuration`, `H#reference-scripts-by-path`.

### 3.2 Campos comuns a todos os tipos

| Campo | Obrigatório | Efeito |
|---|---|---|
| `type` | sim | `command`, `http`, `mcp_tool`, `prompt`, `agent`. |
| `if` | não | Uma regra de permissão (`Bash(git *)`, `Edit(*.ts)`). Só avaliado em `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `PermissionRequest`, `PermissionDenied`; em outro evento, o hook com `if` nunca roda. Sem `&&`/`\|\|`. Em Bash, checa cada subcomando, `$()` e crases, ignora `VAR=x` no início; se não consegue quebrar o comando, roda o hook. |
| `timeout` | não | Segundos. Padrão 600 para `command`/`http`/`mcp_tool`; 30 para `prompt`; 60 para `agent`. Baixa para 30 em `UserPromptSubmit`, `PreModelSwitch`, `PostModelSwitch`; 10 em `MessageDisplay`; `SessionEnd` tem orçamento de 1,5 s. Não aplicado a `command` com `async: true`. |
| `statusMessage` | não | Texto do spinner enquanto roda. |
| `once` | não | Remove o hook depois da primeira execução bem-sucedida. Só vale em frontmatter de skill; ignorado em settings e em frontmatter de agente. |

Fonte: `H#common-fields`, `H#how-if-patterns-match-bash-commands`.

### 3.3 `command`

| Campo | Efeito |
|---|---|
| `command` | Comando de shell (forma shell) ou executável (forma exec). |
| `args` | Se presente, forma exec: `command` resolvido no `PATH` e executado sem shell, cada elemento é um argumento literal, placeholders substituídos como texto. Sem `args`, forma shell: `sh -c` em macOS/Linux, Git Bash no Windows, PowerShell sem Git Bash. |
| `async` | Roda em segundo plano sem bloquear (seção 5.5). Só em `command`. |
| `asyncRewake` | Segundo plano, mas exit 2 acorda o Claude com stderr (ou stdout) como system reminder; o `timeout` vale. |
| `shell` | `bash` (padrão) ou `powershell`. Ignorado com `args`. |
| `onFailure` | `continue` ou `block` (v2.1.295+); seção 4.4. |

Fonte: `H#command-hook-fields`, `H#exec-form-and-shell-form`.

### 3.4 `http`

| Campo | Efeito |
|---|---|
| `url` | POST com a entrada JSON no corpo, `Content-Type: application/json`. |
| `headers` | Mapa de headers; valores aceitam `$VAR`/`${VAR}` só para variáveis listadas em `allowedEnvVars` (as outras viram vazio). `Content-Length` e `Transfer-Encoding` ignorados (v2.1.326). |
| `allowedEnvVars` | Lista das variáveis interpoláveis. |
| `onFailure` | `continue` ou `block`. |

Resposta: 2xx vazio = sucesso sem saída; 2xx com objeto JSON = mesma saída do `command`; 2xx com outro corpo,
não 2xx ou falha de conexão = erro não bloqueante; timeout = cancelado. Não existe código 2 em HTTP: para
bloquear, devolva 2xx com os campos de decisão. Settings `allowedHttpHookUrls` (padrões de URL com `*`) e
`httpHookAllowedEnvVars` restringem quais hooks HTTP rodam e quais variáveis entram.

Fonte: `H#http-hook-fields`, `H#http-response-handling`, `H#limit-http-hooks`, `SR#allowedhttphookurls`,
`SR#httphookallowedenvvars`, `CL` (2.1.326).

### 3.5 `mcp_tool`

| Campo | Efeito |
|---|---|
| `server` | Servidor MCP configurado; para servidor de plugin, `plugin:<plugin>:<servidor>`. |
| `tool` | Nome da tool. |
| `input` | Argumentos; strings aceitam `${caminho}` da entrada do hook (ex. `"${tool_input.file_path}"`). |
| `onFailure` | `continue` ou `block` (no `mcp_tool`, v2.1.328+, ou seja, depois da 2.1.327 instalada). |

O texto da tool é lido como o stdout de um `command`. `isError: true` = erro não bloqueante. Em eventos que
bloqueiam ou mudam resultado, espera um servidor ainda conectando até `MCP_TIMEOUT`; em eventos de observação,
não espera. Pulado em `SessionStart` na partida e em `Setup`. Fonte: `H#mcp-tool-hook-fields`.

### 3.6 `prompt` e `agent`

| Campo | `prompt` | `agent` |
|---|---|---|
| `prompt` | Texto enviado ao modelo; `$ARGUMENTS` vira a entrada JSON (sem o placeholder, a entrada é anexada no fim); `\$` escapa. | Igual. |
| `model` | Opcional; padrão é o modelo de "background functionality" do Claude Code. | Igual. |
| `timeout` | Padrão 30 s. | Padrão 60 s. |
| `continueOnBlock` | `true` devolve o `reason` ao Claude e continua, em vez de encerrar o turno (só nos eventos que aceitam). | Não existe; age sempre como `continueOnBlock: true`. |

Resposta esperada do modelo: `{"ok": bool, "reason": "...", "impossible": bool}`. `impossible` só vale em
`Stop`/`SubagentStop` com `prompt` (deixa o turno terminar). O `agent` é um subagente com tools como Read,
Grep e Glob, até 50 turnos, e está marcado como experimental. Até 12 hooks `prompt`/`agent` rodam ao mesmo
tempo por evento; o resto espera, e o timeout só começa quando cada um começa.

Efeito de `ok: false` por evento: `Stop`/`SubagentStop` continuam com o `reason` como instrução;
`PreToolUse` nega e encerra o turno (ou devolve como erro da tool com `continueOnBlock`); `PostToolUse`
encerra o turno (ou continua com `continueOnBlock`); `PostToolBatch`, `UserPromptSubmit`,
`UserPromptExpansion` encerram o turno; `PostToolUseFailure` e `TaskCreated` devolvem como erro da tool;
`TaskCompleted` em `TaskUpdate` devolve como resultado; `TeammateIdle` e `TaskCompleted` de teammate deixam
ocioso (ou continuam com `continueOnBlock`); `PermissionRequest` e `PermissionDenied`: sem efeito.

O "modelo de background functionality" é o que `ANTHROPIC_DEFAULT_HAIKU_MODEL` controla
(https://code.claude.com/docs/en/model-config, tabela de variáveis).

Fonte: `H#prompt-and-agent-hook-fields`, `H#prompt-based-hooks`, `H#response-schema`, `H#agent-based-hooks`,
`H#hook-handler-fields`.

---

## 4. Saída

### 4.1 Códigos de saída

- **0**: sucesso; aplica o JSON impresso.
- **2**: erro bloqueante; nos eventos que bloqueiam, para a ação. A mensagem é o stderr, ou o `reason` de um
  JSON que também bloqueie.
- **Outro código, falha ao iniciar ou JSON inválido**: erro não bloqueante; a ação segue (salvo
  `onFailure: "block"`). Exit 1 não bloqueia.

Combinação stdout × código (`H#exit-code-output`):

| Stdout | Exit 0 | Exit 2 | Outro |
|---|---|---|---|
| Objeto JSON válido no schema | Sucesso, campos valem | Bloqueia; campos lidos, mas `PreToolUse` fica bloqueado mesmo com `allow` | Sucesso: o código é ignorado e o JSON decide (com `onFailure: "block"`, conta como falha) |
| JSON que não parseia ou falha no schema | Erro não bloqueante | Bloqueia; stderr é o motivo | Erro não bloqueante |
| Texto puro ou nada | Sucesso | Bloqueia; stderr é o motivo | Erro não bloqueante |

Regras de parse do stdout síncrono: só é JSON se for um único objeto, com nada além de espaço em volta. Não
começa com `{` ou não termina com `}` = texto puro (array e string JSON contam como texto). Várias linhas
JSON com um objeto de saída no meio = falha de parse. Campos no nível errado são ignorados em silêncio.

Texto puro com exit 0 vai ao contexto do Claude só em `UserPromptSubmit`, `UserPromptExpansion`,
`SessionStart` e `PostModelSwitch`; em `PreCompact` vira instrução do resumo. Stderr com exit 0 nunca chega
ao Claude.

Exceções: `WorktreeCreate`/`WorktreeRemove` falham com qualquer código ≠ 0; em `Stop`, `SubagentStop`,
`TaskCompleted` e `UserPromptSubmit` de plugin, exit 2 sem stdout e com stderr de arquivo ausente vira erro
não bloqueante; `Elicitation`/`ElicitationResult` só aplicam `hookSpecificOutput` com exit 0; eventos que
descartam saída (`StopFailure`) ignoram o JSON salvo `terminalSequence`.

O que o exit 2 faz em cada evento está na matriz da seção 1.2 e nas tabelas por evento. Em `SessionStart`,
`SubagentStart` e `PostModelSwitch`, o stderr do exit 2 aparece como aviso no transcript e o Claude não vê.

Fonte: `H#exit-code-output`, `H#exit-code-0`, `H#exit-code-2`, `H#other-exit-codes`,
`H#exit-code-2-behavior-per-event`, `HG#fields-at-the-wrong-level`.

### 4.2 Campos JSON universais

| Campo | Padrão | Efeito |
|---|---|---|
| `continue` | `true` | `false` para o Claude por completo depois do hook. Não bloqueia a tool em `PreToolUse` (precisa de `deny`). Em `Stop`/`SubagentStop` vence o exit 2. |
| `stopReason` | — | Mensagem ao usuário quando `continue: false`; fica na conversa. |
| `suppressOutput` | `false` | **Sem efeito** na versão atual. |
| `systemMessage` | — | Aviso ao usuário; alguns eventos descartam ou entregam em outro lugar. |
| `terminalSequence` | — | Sequência de escape que o Claude Code emite (OSC 0/1/2/9/99/777 e BEL); só sessão interativa e hook síncrono. |

Limite: `additionalContext`, `systemMessage`, `initialUserMessage` e stdout em texto puro têm 10.000
caracteres cada, medidos um a um. Acima disso (exceto `PreCompact`), o texto vai para um arquivo na pasta da
sessão e o Claude recebe o caminho com prévia de 2.000 caracteres; sem setting para mudar.

Fonte: `H#json-output`, `H#emit-terminal-notifications`.

### 4.3 Campos de decisão

| Padrão | Eventos | Campos |
|---|---|---|
| `decision` no topo | `UserPromptSubmit`, `UserPromptExpansion`, `PostToolUse`, `PostToolUseFailure`, `PostToolBatch`, `Stop`, `SubagentStop`, `ConfigChange`, `PreCompact` | `decision: "block"` (único valor) + `reason` |
| Exit code ou `decision` | `TeammateIdle`, `TaskCompleted`, `TaskCreated` | exit 2 ou `decision: "block"`; `continue: false` com regras próprias |
| `hookSpecificOutput` | `PreToolUse` | `permissionDecision` (`allow`/`deny`/`ask`/`defer`), `permissionDecisionReason`, `updatedInput`, `additionalContext` |
| `hookSpecificOutput` ou `decision` | `PreModelSwitch` | `permissionDecision` (`allow`/`deny`/`ask`), `permissionDecisionReason`; `decision: "block"` cancela |
| `hookSpecificOutput` | `PermissionRequest` | `decision.behavior`, `decision.updatedInput`, `decision.updatedPermissions`, `decision.message`, `decision.interrupt` |
| `hookSpecificOutput` | `PermissionDenied` | `retry` |
| Caminho | `WorktreeCreate` | stdout (`command`) ou `worktreePath` (`http`) |
| Exit code | `WorktreeRemove` | — |
| `hookSpecificOutput` ou `decision` | `Elicitation`, `ElicitationResult` | `action` (`accept`/`decline`/`cancel`), `content` |
| `hookSpecificOutput` | `MessageDisplay` | `displayContent` |
| Só contexto | `SessionStart`, `SubagentStart`, `PostModelSwitch` | `additionalContext` (+ extras do `SessionStart`) |
| Nenhum | `Setup`, `Notification`, `SessionEnd`, `PostCompact`, `InstructionsLoaded`, `StopFailure`, `CwdChanged`, `DirectoryAdded`, `FileChanged` | — (`CwdChanged`/`FileChanged` aceitam `watchPaths`) |

`hookSpecificOutput` exige `hookEventName`. Reescrita de conteúdo existe em `PreToolUse` (`updatedInput`),
`PermissionRequest` (`decision.updatedInput`) e `PostToolUse` (`updatedToolOutput`, `updatedMCPToolOutput`);
`UserPromptSubmit` não reescreve o prompt e `PostToolUseFailure` não reescreve o erro.

`additionalContext` vira um system reminder inserido onde o hook disparou (início da conversa em
`SessionStart`/`SubagentStart`; junto do prompt em `UserPromptSubmit`/`UserPromptExpansion`; junto do
resultado em `PreToolUse`/`PostToolUse`/`PostToolUseFailure`/`PostToolBatch`; no fim do turno em
`Stop`/`SubagentStop`; no próximo request em `PostModelSwitch`). Tags `<system-reminder>` no texto têm o `<`
trocado por `&lt;`. O texto fica salvo no transcript e, no resume, é reaplicado sem rodar o hook de novo
(exceto `SessionStart`, que roda de novo com `source: "resume"`).

Fonte: `H#decision-control`, `H#add-context-for-claude`.

### 4.4 Falha do hook e `onFailure`

Por padrão, hook que falha ou estoura o timeout deixa a ação seguir (fail-open). `onFailure: "block"` em
`command`, `http` ou `mcp_tool` faz a falha agir como exit 2 do evento (em `PermissionRequest`, nega). Conta
como falha: não iniciar; código ≠ 0 e ≠ 2 (mesmo com JSON de `allow`); HTTP sem conexão ou não 2xx; MCP
desconectado ou com erro; timeout; saída inválida. Sem efeito em `Stop`, `SubagentStop`, `TaskCompleted`,
`TeammateIdle` e em hooks `async`/`asyncRewake`. Em `PreModelSwitch`, timeout já bloqueia sem `onFailure`.
Callbacks do Agent SDK em `PreToolUse` e `UserPromptSubmit` que estouram o timeout bloqueiam (fail-closed).

Fonte: `H#block-the-action-when-a-hook-fails`, `H#timeouts`, `H#userpromptsubmit`.

### 4.5 Precedência entre vários hooks

- Todos os hooks que casam rodam até o fim antes da fusão; o `deny` de um não impede os efeitos colaterais dos
  outros (`HG#combine-results-from-multiple-hooks`).
- `PreToolUse`: `deny` > `defer` > `ask` > `allow` (`H#pretooluse-decision-control`).
- `PreModelSwitch`: `deny` > `ask` > `allow` (`H#premodelswitch-decision-control`).
- `Elicitation`/`ElicitationResult`: `decline` de um hook vence `accept`/`cancel` de outro
  (`H#other-ways-to-decline-an-elicitation`).
- `TeammateIdle` e `TaskCompleted` de teammate: `continue: false` vence o bloqueio de outro hook
  (`H#teammateidle-decision-control`, `H#taskcompleted-decision-control`).
- `additionalContext`: todos os valores chegam ao Claude (`H#add-context-for-claude`).
- `updatedInput` de vários `PreToolUse`: o Claude Code não funde e não garante qual vale
  (`HG#limitations`); a 2.1.326 diz ter melhorado a retenção do `updatedInput` com vários hooks, sem
  definir regra (`CL`).
- `classifierContext`: notas de vários hooks somam até 2.000 caracteres por chamada; uma nota é descartada se
  outra reescrita substitui a saída que ela descrevia (`H#annotate-a-result-for-the-auto-mode-classifier`).
- Hooks não afrouxam regras: `allow` não passa por regra deny/ask, nem por tool que exige interação; `deny`
  vale em qualquer permission mode, inclusive `bypassPermissions` (`HG#hooks-and-permission-modes`,
  `P#precedence-among-rules-hooks-and-mods`). Em plan mode, `allow` não aprova edição
  (`P#hook-approvals-in-plan-mode`).

---

## 5. Execução

### 5.1 Paralelismo e ordem

Os hooks que casam rodam em paralelo; a doc não define ordem entre eles. Limite de 12 hooks `prompt`/`agent`
simultâneos por evento. `PostToolUse` dispara em paralelo em tool calls paralelas; `PostToolBatch` dispara uma
vez por lote. Fonte: `H#hook-handler-fields`, `HG#how-hooks-work`, `H#posttoolbatch`.

### 5.2 Deduplicação

O mesmo handler definido em mais de um arquivo de settings roda uma vez. A cópia em plugin ou skill fica
separada (roda de novo). A doc não define "mesmo handler" campo a campo. Fonte: `H#hook-handler-fields`.

### 5.3 Diretório e ambiente

- **cwd**: o diretório atual da sessão. Se ele sumiu, o Claude Code tenta, nesta ordem, o diretório onde a
  sessão começou, a raiz do projeto, o home, o temp do sistema (`H#hook-handler-fields`).
- **Sem terminal de controle**: em macOS/Linux o hook roda em sessão própria, sem `/dev/tty`
  (`H#hook-input-and-output`).
- **Herança**: o processo herda o ambiente do pai, menos as variáveis `OTEL_*` de exportação e, com
  `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1`, as credenciais (`H#common-input-fields`, `EV`).
- **Variáveis exportadas ao hook**:

| Variável | Quando |
|---|---|
| `CLAUDE_PROJECT_DIR` | Sempre; raiz onde a sessão começou (não segue `cd` nem worktree). |
| `CLAUDE_PLUGIN_ROOT` | Hooks de plugin; diretório da versão instalada (muda a cada update). |
| `CLAUDE_PLUGIN_DATA` | Hooks de plugin; `~/.claude/plugins/data/<id>/`, sobrevive a updates. |
| `CLAUDE_PLUGIN_OPTION_<KEY>` | Hooks de plugin; cada opção de `userConfig`. |
| `CLAUDE_ENV_FILE` | Só `SessionStart`, `Setup`, `CwdChanged`, `FileChanged` (e não em PowerShell). Arquivo de `export` que roda antes de cada comando Bash. |
| `CLAUDE_CODE_REMOTE` | `"true"` em sessão na nuvem. |
| `CLAUDE_CODE_BRIDGE_SESSION_ID` | Com Remote Control ativo. |
| `CLAUDECODE=1`, `CLAUDE_CODE_CHILD_SESSION=1` | Em todo subprocesso do Claude Code, hooks inclusos. |
| `CLAUDE_CODE_SESSION_ID` | ID da sessão (igual ao `session_id`, atualizado no `/clear`). |
| `CLAUDE_EFFORT` | Nível de effort, quando o modelo suporta. |
| `CLAUDE_PID` | PID do Claude Code. |
| `TRACEPARENT` | Com propagação de trace ligada. |
| `CLAUDE_CODE_MESSAGING_SOCKET`, `CLAUDE_CODE_MESSAGING_TOKEN` | Em sessões com inbox de mensagens. |

`CLAUDE_CODE_SHELL_PREFIX` envolve hooks de forma shell (não os de forma exec nem PowerShell).

Placeholders `${CLAUDE_PROJECT_DIR}`, `${CLAUDE_PLUGIN_ROOT}`, `${CLAUDE_PLUGIN_DATA}` são substituídos no
`command` e no `args` antes de rodar; `${user_config.*}` só em forma exec de plugin (em forma shell, o hook
falha). Fonte: `H#reference-scripts-by-path`, `H#exec-form-and-shell-form`, `PM#environment-variables`,
`PC#environment-quoting-and-matching-mcp-tools`, `EV`.

### 5.4 Timeout e limite de saída

Timeouts padrão na seção 3.2. Timeout cancela o hook e descarta a saída (sem decisão), salvo
`onFailure: "block"` e `PreModelSwitch`. Limite de 10.000 caracteres por campo de texto (seção 4.2). Hook que
deixa processo filho com stdout/stderr abertos atrasa até 10 s para terminar; uma decisão impressa por
processo em segundo plano depois do fim não é lida. Fonte: `H#timeouts`,
`H#hooks-that-start-a-background-process`.

### 5.5 Hooks assíncronos

`async: true` (só `command`): o Claude segue sem esperar; `decision`, `permissionDecision`, `continue` não
têm efeito. Ao terminar, `additionalContext` e `systemMessage` vão ao Claude no próximo turno (não ao
usuário). Sem timeout enquanto roda. Em `-p`, hooks ainda rodando no fim são mortos (`cancelled`).
`asyncRewake` acorda o Claude na hora com exit 2, mesmo ociosa. `SessionStart` async não repete texto
idêntico. Fonte: `H#run-hooks-in-the-background`, `H#limitations`.

### 5.6 Como o `Stop` evita laço

- Entrada `stop_hook_active: true` quando o Claude já está continuando por causa de um stop hook; o script
  deve sair cedo nesse caso.
- Limite de 8 continuações seguidas por stop hooks; na nona, o Claude Code ignora o bloqueio e encerra. O
  contador zera a cada tool call do Claude. `CLAUDE_CODE_STOP_HOOK_BLOCK_CAP` muda o limite (`0` desliga).
  Vale também para `SubagentStop` e para `additionalContext` em `Stop`.
- Hook `prompt` pode devolver `impossible: true` para liberar a parada.
- `onFailure` não se aplica a `Stop` (hook que não roda não deveria prender o Claude).

Fonte: `H#stop-input`, `H#stop-decision-control`, `HG#stop-hook-hits-the-block-cap`, `EV`
(`CLAUDE_CODE_STOP_HOOK_BLOCK_CAP`), `H#response-schema`.

---

## 6. Fontes de configuração e precedência

### 6.1 Onde hooks podem ser definidos

| Local | Escopo |
|---|---|
| `~/.claude/settings.json` | Todos os projetos do usuário. |
| `.claude/settings.json` | Projeto, versionado. |
| `.claude/settings.local.json` | Projeto, local (lido da raiz do repositório git). |
| Managed settings (`managed-settings.json`, `managed-settings.d/`, MDM, servidor) | Organização. |
| `--settings <arquivo-ou-json>` | Só a sessão. |
| Plugin: `hooks/hooks.json` e chave `hooks` do `plugin.json` | Enquanto o plugin estiver habilitado. |
| Frontmatter de skill (`hooks:`) | Do momento em que a skill é invocada até o fim da sessão. |
| Frontmatter de subagente (`hooks:`) | Enquanto o subagente roda; `Stop` vira `SubagentStop`. |

Hooks de settings vêm só do `.claude/` do diretório atual, sem subir para diretórios pais; `/cd` ativa os
hooks do novo diretório. Fonte: `H#hook-locations`, `P#where-output-styles-hooks-and-local-settings-load-from`,
`P#move-the-session-to-another-directory`.

### 6.2 Precedência e fusão

- Settings em geral: managed > linha de comando (`--settings`) > local > projeto > usuário (`S#settings-precedence`).
- **Hooks não seguem essa precedência: se somam.** Usuário, projeto e local acrescentam hooks sem remover os
  managed; não há como desligar um hook isolado sem tirá-lo do arquivo (`H#hook-locations`,
  `H#disable-or-remove-hooks`, `SR#hooks`).
- `disableAllHooks: true`: segue a precedência normal (um `false` no projeto vence um `true` do usuário;
  `--settings '{"disableAllHooks": true}'` vence projeto e local). Fora de managed, desliga hooks de usuário,
  projeto, local e plugins, mas não os managed, os do SDK nem os de plugins forçados por managed
  `enabledPlugins`. Em managed, desliga tudo menos os callbacks do SDK. Também desliga status line, file
  suggestion e mods do usuário; `/goal` não roda (`SR#disableallhooks`).
- `allowManagedHooksOnly` (só managed): rodam só hooks managed, do SDK e de plugins forçados por managed
  `enabledPlugins` (casando `plugin@marketplace`); bloqueia usuário, projeto, local, outros plugins e
  frontmatter de agente (`SR#allowmanagedhooksonly`).
- `strictPluginOnlyCustomization` com `"hooks"` (só managed): para hooks de settings de usuário/projeto/local
  e frontmatter de skills/comandos/agentes dessas fontes; mantém managed e plugins. Uma skill pessoal ou de
  projeto com `hooks` perde a pré-aprovação de `allowed-tools` (`SR#strictpluginonlycustomization-hooks`).
- `--bare` não lê hooks do projeto; `--safe-mode`/`CLAUDE_CODE_SAFE_MODE=1` não carrega hooks (salvo
  managed); `--setting-sources` escolhe as fontes (`P#what-runs-before-you-trust-a-folder`, `EV`).

### 6.3 Captura e mudanças em sessão

A doc atual não fala em snapshot de hooks no início da sessão nem em revisão obrigatória de mudanças. Ela diz
que o Claude Code vigia os arquivos de settings e aplica edições de `hooks` à sessão em andamento sem
reiniciar; se o watcher perder a mudança, reinicie (`S#when-edits-take-effect`, `H#disable-or-remove-hooks`,
`HG#hooks-shows-no-hooks-configured`). O `/hooks` hoje é um navegador só de leitura, que rotula cada hook
pela origem (settings de usuário, projeto, local, plugin, sessão) (`H#the-%2Fhooks-menu`). Edições diretas em
settings disparam `ConfigChange`, que pode impedir a aplicação (seção 1.3). Hooks de skill só aparecem no
`/hooks` depois que a skill é invocada (`HG#hook-not-firing`). Mudanças em `hooks/` de plugin pedem
`/reload-plugins` (`SK#edit-a-skill-during-a-session`, `PL#check-which-stage-a-plugin-reached`).

### 6.4 Confiança no diretório

- **Sessão interativa**: nenhum hook de arquivo de settings roda, nem o do `~/.claude/settings.json`, até o
  usuário aceitar o diálogo de confiança da pasta (ou de um pai cuja confiança a cubra). Na 2.1.329 o diálogo
  passou a dizer onde os hooks da pasta estão declarados (`H#workspace-trust`, `CL`).
- **`-p` ou SDK**: o diálogo nunca aparece e a pasta conta como confiável, então hooks do
  `.claude/settings.json` de um repositório rodam (`H#workspace-trust`).
- **Hooks de skill de projeto**: mesma regra dos settings; rodam inclusive em `-p` numa pasta nunca
  confiada, assim como o `allowed-tools` (`H#hooks-in-skills-and-agents`, `SK#pre-approve-tools-for-a-skill`).
- **Hooks de subagente de projeto**: regra mais estrita. Só rodam depois de aceitar a confiança da pasta do
  arquivo do agente; confiança de pasta pai e `-p` não contam. Agentes de `~/.claude/agents/` e de `--agents`
  não precisam (`SA#hooks-in-subagent-frontmatter`, `P#what-runs-before-you-trust-a-folder`).
- **Plugin `@skills-dir` de projeto** e `extraKnownMarketplaces` do repositório: só com confiança explícita
  (`P#what-runs-before-you-trust-a-folder`, `PL#trust-check-and-component-limits-for-repository-plugins`).
- Confiança manual: `projects["<raiz>"].hasTrustDialogAccepted = true` em `~/.claude.json`
  (`P#what-runs-before-you-trust-a-folder`).

---

## 7. Plugins e skills

### 7.1 Plugin instalado no disco

Estágios: declarado em settings (`enabledPlugins`, `extraKnownMarketplaces`) → baixado em
`~/.claude/plugins/` → carregado pela sessão (no início ou em `/reload-plugins`). A carga na partida usa
`installed_plugins.json` e o cache, sem rede. Fonte: `PL#check-which-stage-a-plugin-reached`.

| Caminho (raiz `~/.claude/plugins`, ou `CLAUDE_CODE_PLUGIN_CACHE_DIR`) | Conteúdo |
|---|---|
| `installed_plugins.json` | Um registro por instalação, com `scope`, `installPath`, `version`. |
| `known_marketplaces.json` | Um por usuário: `source`, `installLocation`, `lastUpdated`, `autoUpdate` de cada marketplace (`known_marketplaces_claudeai.json` para os do claude.ai). |
| `cache/<marketplace>/<plugin>/<versão>/` | Arquivos do plugin; é o `${CLAUDE_PLUGIN_ROOT}`. |
| `data/<plugin-id>/` | `${CLAUDE_PLUGIN_DATA}`; `<id>` com tudo fora de `[A-Za-z0-9_-]` trocado por `-`. |
| `marketplaces/<nome>/` | Clone do marketplace vindo de git/URL. |
| `mcpb/` | Bundles MCP extraídos (v2.1.324+). |
| `synced/`, `.trash/` | Plugins sincronizados do claude.ai e os removidos (sempre sob `~/.claude/plugins`). |

Fonte: `PL#find-plugins-on-disk`, `PM#environment-variables`.

IDs têm a forma `<nome>@<origem>`: `@<marketplace>` (instalado), `@inline` (`--plugin-dir`, `--plugin-url`,
`CLAUDE_CODE_PLUGIN_DIRS`, opção `plugins` do SDK), `@skills-dir` (pasta com `.claude-plugin/plugin.json`
dentro de `~/.claude/skills/` ou `.claude/skills/`, carregada no lugar), `@synced` (claude.ai). O Claude Code
não varre `.claude/plugins/` do projeto. `--plugin-dir` e plugins de marketplace local carregam no lugar; os
demais são copiados para o cache. Fonte: `PL#find-where-a-plugin-came-from`, `PL#in-place-and-copied-plugins`,
`PL#plugins-shared-through-a-repository`.

`enabledPlugins` (`"nome@marketplace": bool`) funde chave a chave, nesta ordem crescente: `--add-dir` <
usuário < projeto < local < `--settings` < managed. Sem entrada, vale o `defaultEnabled` do manifesto
(padrão `true`). Managed `true` força e `false` bloqueia. Fonte: `PL#find-where-a-plugin-is-enabled`,
`SR#enabledplugins`, `PM#defaultenabled`.

### 7.2 Hooks em plugin

- `hooks/hooks.json` na raiz do plugin, com o mapa de eventos dentro de uma chave `"hooks"` no topo (e
  `description` opcional), no mesmo formato do `settings.json`. A chave `hooks` do `plugin.json` aceita
  caminho, objeto inline (sem o envoltório) ou lista, e soma com o `hooks/hooks.json` (`PC#hooks`,
  `PM#hooks`).
- Registrados quando a sessão carrega o plugin, disparam em todos os eventos a partir daí; não esperam uma
  skill do plugin ser usada (`PC#when-plugin-hooks-fire`).
- Dois plugins habilitados com o mesmo nome de manifesto: só um registra o `hooks/hooks.json`
  (`PL#hooks-when-two-enabled-plugins-share-a-name`).
- Agentes de plugin ignoram `hooks`, `mcpServers` e `permissionMode` no frontmatter (`PC#frontmatter-fields-in-plugin-agents`,
  `SA#choose-the-subagent-scope`).
- Tools MCP do próprio plugin: `mcp__plugin_<plugin>_<servidor>__<tool>` no matcher; no `mcp_tool`,
  `server: "plugin:<plugin>:<servidor>"` (`H#match-mcp-tools`, `H#mcp-tool-hook-fields`).
- Ao perguntar (`ask`), o prompt rotula a origem: `[settings]`, `[plugin:<nome>]`, `[skill]`
  (`H#pretooluse-decision-control`).

### 7.3 Formato do `SKILL.md`

Uma pasta por skill com `SKILL.md`; frontmatter YAML entre `---` na primeira linha. Todos os campos são
opcionais; campo desconhecido é ignorado sem erro; YAML que não parseia carrega a skill sem campos.

| Campo | Efeito |
|---|---|
| `name` | Nome do comando (padrão: nome da pasta). |
| `description` | O que faz e quando usar; padrão é a primeira linha não vazia do corpo. Somado a `when_to_use`, cortado em 1.536 caracteres na listagem. |
| `when_to_use` | Gatilhos extras, anexados à descrição. |
| `argument-hint` | Dica no autocomplete. |
| `arguments` | Nomes posicionais para `$nome`. |
| `disable-model-invocation` | Só o usuário invoca; a descrição sai do contexto. |
| `user-invocable` | `false`: só o modelo invoca. |
| `allowed-tools` | Tools aprovadas sem prompt no turno que invoca a skill. |
| `disallowed-tools` | Tools removidas enquanto a skill está ativa (até a próxima mensagem). |
| `model`, `effort` | Override no resto do turno (ou do subagente com `context: fork`). |
| `context: fork`, `agent`, `background` | Roda a skill num subagente do tipo `agent`, em segundo plano por padrão. |
| `hooks` | Hooks registrados na invocação, até o fim da sessão; aceita `once`. |
| `paths` | Globs de arquivos que ativam a skill. |
| `shell` | `bash` ou `powershell` para os comandos `` !`cmd` ``. |
| `metadata`, `license`, `compatibility` | Aceitos e não usados pelo Claude Code. |

Substituições no corpo: `$ARGUMENTS`, `$ARGUMENTS[N]`, `$N`, `$nome`, `${CLAUDE_SESSION_ID}`,
`${CLAUDE_EFFORT}`, `${CLAUDE_SKILL_DIR}`, `${CLAUDE_PROJECT_DIR}`, `${CLAUDE_PLUGIN_ROOT}` e
`${CLAUDE_PLUGIN_DATA}` (os dois últimos só em skill de plugin). `` !`cmd` `` injeta a saída de um comando.

Fonte: `SK#frontmatter-reference`, `SK#available-string-substitutions`, `SK#inject-dynamic-context`.

Limites das hooks de skill (v2.1.304+): por fonte de skills (projeto, pasta pessoal, cada plugin), até 1.024
hooks por sessão e 16.384 caracteres de matcher somados; acima disso, a skill registra nenhum hook
(`H#limits-on-skill-hooks`).

### 7.4 Locais e conflito de nomes

Locais: enterprise (`.claude/skills/` no diretório de managed settings), pessoal (`~/.claude/skills/`),
projeto (`.claude/skills/`, subindo até a raiz do repositório), aninhado (carrega quando o Claude mexe em
arquivo ali), `--add-dir`, plugin (`<plugin>/skills/`, comando `/<plugin>:<skill>`), claude.ai
(`~/.claude/skills/synced/`). Conflito: enterprise > pessoal > projeto; skill vence comando de
`.claude/commands/`; skill de plugin não conflita por ter namespace. Comandos em `.claude/commands/*.md` são o
formato antigo com o mesmo frontmatter (menos `name` e `paths`). Fonte: `SK#choose-where-skills-load`,
`SK#resolve-skills-that-share-a-name`, `SK#how-a-skill-gets-its-command-name`.

### 7.5 Como o modelo vê as skills

- Uma listagem com nome e descrição de cada skill entra no contexto. O orçamento é 1% da janela de contexto
  (`skillListingBudgetFraction`, `SLASH_COMMAND_TOOL_CHAR_BUDGET`); se estoura, o Claude Code tira descrições
  das menos usadas, mas mantém todos os nomes (`SK#skill-descriptions-are-cut-short`).
- O corpo só entra quando a skill é invocada, pelo usuário com `/nome` ou pelo modelo pela tool `Skill`
  (https://code.claude.com/docs/en/tools-reference, linha `Skill`). Entra como uma mensagem e fica nos turnos
  seguintes; o arquivo não é relido. Reinvocar com o mesmo conteúdo gera só uma nota. Depois de compactação,
  cada skill invocada volta com os primeiros 5.000 tokens, num total de 25.000
  (`SK#skill-content-lifecycle`).
- Subagentes com `skills:` recebem o corpo inteiro no início (`SK#control-who-invokes-a-skill`).
- Permissão: `Skill(nome)` e `Skill(nome *)` em regras allow/deny (`SK#restrict-claudes-skill-access`).
- O Claude Code vigia as pastas de skills e aplica mudanças em `SKILL.md` sem reiniciar
  (`SK#edit-a-skill-during-a-session`).

---

## 8. Matchers

| Valor | Avaliado como |
|---|---|
| `"*"`, `""` ou ausente | Casa tudo. |
| Só letras, dígitos, `_`, `-`, espaço, `,` e `\|` | String exata, ou lista de exatas separadas por `\|` ou `,` (com espaços opcionais). `Edit\|Write` e `Edit, Write` casam as duas. |
| Qualquer outro caractere | Regex JavaScript sem âncora (`RegExp.prototype.test`): `Edit.*` casa `NotebookEdit`; use `^Edit$` para inteiro. |

- Em `FileChanged` e `StopFailure`, o conjunto exato é só letras, dígitos, `_` e `|`; hífen, espaço ou vírgula
  levam para regex. `FileChanged` monta a lista de vigilância com outra regra (seção 1.3).
- Matcher em evento sem suporte é ignorado em silêncio.
- MCP: `mcp__<servidor>__<tool>`. Para todas as tools de um servidor, `mcp__memory__.*`; `mcp__memory` sozinho
  é exato e não casa nada. Plugin: `mcp__plugin_<plugin>_<servidor>__.*`.
- Nome de agente de plugin (`meu-plugin:revisor`) tem `:` e cai em regex; use `^meu-plugin:revisor$`.
- Matchers diferenciam maiúsculas (`HG#hook-not-firing`).
- O filtro fino por argumentos é o campo `if` do handler, com sintaxe de regra de permissão (seção 3.2).
- `PreModelSwitch`/`PostModelSwitch` comparam com o nome canônico derivado de `to_model`.

Fonte: `H#matcher-patterns`, `H#match-mcp-tools`, `H#subagentstart`, `H#filechanged`, `H#premodelswitch`.

---

## Lacunas

1. **Versão instalada × documentação.** A doc descreve a 2.1.329; a máquina tem a 2.1.327. Mudanças da 2.1.328
   que a 2.1.327 não tem: `onFailure` em `mcp_tool`; `CLAUDE_CODE_DISABLE_DEFERRED_TOOL_RESUME`; `PostToolUse`
   managed deixa de disparar para chamadas recusadas antes de rodar; Code Mode deixa de rodar
   `UserPromptSubmit` na saída de scripts; comando reescrito por `PermissionRequest` para um comando fora do
   sandbox passa a rodar fora. Da 2.1.329: aviso de onde os hooks estão no diálogo de confiança; `Monitor` como
   `monitor` em `background_tasks`; erro de `PreToolUse` em Code Mode deixa de recusar (`CL`). A doc não tem
   versão por versão; o que vale para a 2.1.325 citada no briefing não dá para afirmar.
2. **Schema formal.** Não há JSON Schema publicado da entrada nem da saída; "passa na validação do schema" é
   citado sem o schema. Os campos de `tool_input`/`tool_response` só estão documentados para algumas tools.
3. **Ordem e determinismo.** A doc diz "em paralelo" e não define ordem de início, ordem de fusão de
   `systemMessage`, nem qual `updatedInput`/`updatedToolOutput` vence entre vários hooks.
4. **Deduplicação.** "O mesmo handler" não é definido campo a campo (só `command`? `command`+`args`+`timeout`?).
5. **Snapshot e revisão.** A doc atual não menciona captura no início nem revisão no `/hooks`; descreve
   recarga automática pelo watcher. Versões antigas da doc descreviam snapshot com revisão obrigatória; não
   achei isso em fonte atual, e o histórico não foi verificado.
6. **Tipo não suportado num evento.** Fora `PermissionRequest` (agent pulado) e `SessionStart`/`Setup`
   (`mcp_tool` pulado na partida), a doc não diz o que acontece com `prompt`/`agent` num evento que não os
   aceita (ignorado, erro, aviso).
7. **Hooks `prompt`/`agent`.** Não estão documentados: o system prompt usado, o formato exato do JSON de entrada
   inserido em `$ARGUMENTS`, a lista completa de tools do `agent` ("como Read, Grep e Glob") e o que acontece
   se o modelo devolve JSON inválido.
8. **`installed_plugins.json`.** Só os campos `scope`, `installPath`, `version` são citados; a estrutura do
   arquivo (chaves, versão de formato, vários escopos por plugin) não está documentada.
9. **Limites de stdout.** Há corte de 10.000 caracteres para texto que vai ao contexto, mas nenhum limite
   documentado para o stdout bruto lido (por exemplo, JSON grande de `updatedToolOutput`) nem para o corpo
   HTTP.
10. **HTTP.** Só POST; não há doc de redirects, TLS, retries, nem de como `WorktreeCreate` trata status ≠ 2xx
    além de "falha".
11. **Concorrência entre eventos.** Não está dito se hooks de eventos diferentes (por exemplo `PostToolUse` de
    chamadas paralelas e um `FileChanged`) podem rodar ao mesmo tempo sobre o mesmo estado, nem se há fila.
12. **`suppressOutput`.** Documentado como "sem efeito"; não diz desde quando nem se será removido.
13. **Mods.** Hooks em JavaScript dentro do processo (eventos como `tool.check`) ficam fora desta nota; a
    interação deles com os hooks daqui só aparece nas regras de precedência de `P#precedence-among-rules-hooks-and-mods`.
