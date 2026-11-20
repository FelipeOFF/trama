# Seams do Trama para os hooks do M4b

Base: `main` em `111e661` (2026-11-19). Só leitura; caminhos relativos a `~/Projects/trama/crates/`,
salvo quando começam por `docs/` ou pela raiz. Decisões citadas: D23 (M1), F09, F10 e G09 (M3),
H01–H56 (M4), em `docs/grill/`. O mapa geral do runtime está em `docs/research/m4-trama-seams.md`
(base `a881947`, antes do M4); esta nota só acrescenta o que os hooks pedem.

## 1. O que já existe de hooks

| Item | Onde | O que faz |
|---|---|---|
| `HookEvent` (33 variantes), `HookEvent::ALL`, `as_str`, `FromStr` → `UnknownHookEvent` | `trama-core/src/hooks.rs:14`, `:90`, `:127`, `:176`, `:86` | Os nomes do Claude Code 2.1.325, na ordem dele (`docs/research/m1-reference-app.md` §6). |
| `StopFailureError::for_failure`, `as_str` | `trama-core/src/hooks.rs:188`, `:209`, `:227` | A tradução F09 da `FailureCategory` para os 8 valores de `error` que o Trama produz. |
| `TurnEndHook::for_state`, `event` | `trama-core/src/hooks.rs:249`, `:263`, `:280` | A regra F10: `Completed{MaxTokens}` → `StopFailure(max_output_tokens)`; outro `Completed` → `Stop`; `Failed` → `StopFailure(categoria)`; `Cancelled` e estados abertos → nada. |
| Reexport | `trama-core/src/lib.rs:26` | Única referência fora do próprio módulo. |

**Ninguém chama isso.** Nenhum crate usa `HookEvent`, `TurnEndHook` ou `StopFailureError` fora de
`trama-core` (busca exata em `crates/`). Não há motor, leitura de configuração de hook, execução de
processo de hook nem evento de turno ligado a hook.

**O payload do `StopFailure` (F09)** existe só em parte:

- a categoria está no `TurnState::Failed { category, .. }` e vira `error` por `for_failure`;
- o `last_assistant_message` (`API Error: …`) é o `failure_message` gravado:
  `round.rs:321` grava `failure.api_error()` (`trama-llm/src/event.rs:130`, `API Error: {status} {message}`);
- o status HTTP não tem coluna (`trama-db/migrations/0004_turns.sql`, `0008_failure_categories.sql`):
  ele só aparece dentro do texto, ou no `trama_llm::Failure` em memória, que `round::end_state` e
  `round::final_state` (`trama-runtime/src/round.rs:305`, `:315`) descartam ao montar o estado;
- no fim por `max_tokens` não há falha, só o `StopReason`.

**O contrato JSON dos eventos não está no repositório.** A pesquisa do M1 só guardou os 33 nomes.
O input (`session_id`, `transcript_path`, `cwd`, `permission_mode`, `hook_event_name` e os campos
de cada evento) e o output (exit code 2, `decision`, `hookSpecificOutput`, `additionalContext`,
`updatedInput`, `continue`, `systemMessage`) dos eventos mais novos (`PostToolBatch`,
`UserPromptExpansion`, `PreModelSwitch`, `PostModelSwitch`, `Setup`, `MessageDisplay`,
`DirectoryAdded` e os de equipe e tarefa) precisam ser lidos no binário 2.1.325 antes do grill.

## 2. Onde o turno ACP se separa do turno de provider (G09)

- O ponto único é `owner::run` (`trama-runtime/src/owner.rs:59`): o `match &prepared` em
  `owner.rs:72-88` manda `Prepared::Provider` para `provider_turn::run` e `Prepared::Agent` para
  `acp_turn::run`. O turno que a fila abre passa pelo mesmo `match` (`owner.rs:89-98`).
- A escolha vem de `Runtime::prepare` (`trama-runtime/src/runtime.rs:308`): `agents.prepare`
  (`agents.rs:170`) devolve o agente para o `claude-agent` e para os agentes de `agents.<id>` (H35);
  senão é provider (`runtime.rs:317-336`).
- `acp_turn` (`acp_turn.rs:96-143`) não passa por `Round`, `Calls` nem `Compactor`. Os hooks ligados
  em `provider_turn.rs`, `round.rs`, `tools/calls.rs` e `compaction/` ficam fora do ACP sem teste
  nenhum.
- Os momentos fora do turno precisam testar o provider na mão: `UserPromptSubmit`, as trocas de
  modelo, `SessionStart` e `SessionEnd`. Com turno aberto, `prompt_thread` não prepara nada
  (`runtime.rs:377-378`), então o teste é pelo `open.model.provider_id`: `claude_agent::PROVIDER`, ou
  `agents::external(settings, id)` (`agents.rs:50`).
- Também ficam fora: as threads filhas (`children.rs`, só ACP), o título da thread de agente
  (`runtime.rs:283-289`) e o `Prepared::reload` do agente declarado (`owner.rs:36`).

## 3. Os 33 eventos

"Bloquear/reescrever" diz o que o ponto permite no código de hoje, não o que o Claude Code promete.
Todos os dados de turno saem do `TurnContext` (`round.rs:23`): `turn` (thread, turno, `ModelRef` com
`effort`), `root` (raiz do checkout, o `cwd` natural), `workspace_root`, `settings_root`, `cancel`,
`events`, `terminal` (sandbox e timeout).

| Evento | Equivalente no Trama | Dados à mão | Pode bloquear ou reescrever? |
|---|---|---|---|
| `PreToolUse` | `Calls::start` (`tools/calls.rs:53`), chamado por `Round::apply` no `ToolUseDone` (`round.rs:223-231`), ainda durante o stream (H14). A execução nasce em `execution` (`calls.rs:174`) e roda numa task do `JoinSet` (`calls.rs:64`). | id da call, nome, input completo (`Value`), índice do bloco; `ToolContext` (`tools/mod.rs:107`): `root`, `workspace_root`, sandbox, timeout. | Sim, dentro da task, antes de `tool.run`: um deny vira `ToolOutput::error(motivo)` e um `updatedInput` vira o input de `run`. Hoje `execution` cria o future da tool na hora (`calls.rs:176`), e o `summary` e o `ToolStarted` saem com o input original (`calls.rs:56`, `:73`). `ask` não tem para onde ir, porque nenhuma tool nativa pede aprovação (H13). |
| `PostToolUse` | `Calls::keep` (`calls.rs:149`) com `is_error == false`, antes de `recorder.results` (`round.rs:203-204`, `:257-258`). | id, nome, saída inteira antes da paginação (`calls.rs:153-157`), `touched`. O input não fica guardado: `Call` só tem o id (`calls.rs:31`). | Dá para acrescentar texto ao resultado. Os problemas das settings já entram assim (`calls.rs:163-168`). `keep` roda fora do select e segura o stream enquanto isso (`calls.rs:147`), então um hook lento ali atrasa a rodada. |
| `PostToolUseFailure` | O mesmo `Calls::keep`, com `is_error == true`. Inclui `INTERRUPTED` (`tools/mod.rs:62`, `calls.rs:192-199`), a saída de cancelamento do terminal (`terminal.rs:69`) e a tool inexistente (`calls.rs:61`). Numa tentativa refeita, `abort` tira a saída das interrompidas (`calls.rs:122-145`). | Os mesmos dados, e se foi interrupção. | Só contexto no resultado. |
| `PostToolBatch` | `Round::wait_tools` → `RoundEnd::Tools` (`round.rs:253-266`), visto em `follow_rounds` (`provider_turn.rs:149-156`) antes do próximo request. `brake` lê a fila nesse mesmo ponto (`provider_turn.rs:213-214`). | Os resultados da rodada, na ordem dos `tool_use` (`Calls::results`, `calls.rs:96`), e o transcript. | Sim: uma mensagem `user` antes do request, como o aviso do freio (`provider_turn.rs:262-271`), ou o fim do turno com `close`, como o `Verdict::Stop` (`provider_turn.rs:254-260`). `Retry` e cancelamento não fecham lote. |
| `Notification` | Sem equivalente no turno de provider: não há pedido de permissão nem espera por input. O mais perto são os avisos `TurnEvent::Waiting` (`provider_turn.rs:322`) e `SettingsRejected` (`reload.rs:55`). Permissão e elicitation existem só no ACP (`acp_turn.rs:310-315`). | — | — |
| `UserPromptSubmit` | `Runtime::start_thread` (`runtime.rs:245`, antes de `create_thread` e `submit_prompt` em `:265-269`), `Runtime::prompt_thread` (`runtime.rs:369`, antes de `submit` em `:387`) e `Runtime::send_now` (`runtime.rs:419`, antes de `request_send_now` em `:441`). | Blocos do prompt, modelo pedido, raiz do checkout e do workspace (`runtime.rs:256-258`, `found.place`). Na thread nova o `ThreadId` só nasce em `create_thread`, junto com o `submit_prompt`. | Sim: recusar antes de gravar (um `RuntimeError` novo). Contexto extra entra como mensagem do turno `pending` (`append_message` aceita turno aberto). A mensagem posta na fila é decisão: hook no processo que a enfileira, ou no que a lê (`owner::read_queue`, `owner.rs:123`). |
| `UserPromptExpansion` | Sem equivalente. O prompt vai literal (`trama-cli/src/run.rs:309`); não há slash command, skill nem a referência `#nome`. | — | — |
| `SessionStart` | Sem momento próprio (seção 4). Dois candidatos: `Runtime::spawn` (`runtime.rs:342`), na primeira vez que o runtime executa a thread, ou `provider_turn::start` (`provider_turn.rs:163`), depois de `streaming` e do `read_queue` e antes do primeiro request, onde um contexto ainda entra. | thread, turno, modelo, `root`; `source` sai de quem chamou: `start_thread` → startup, `prompt_thread` ou `--continue` → resume, depois de um marcador de compactação → compact. | Não bloqueia; o contexto entra como mensagem. |
| `SessionEnd` | Sem equivalente: `Runtime` não tem fechamento. O CLI sai depois de `wait_titles` (`trama-cli/src/run.rs:122`), e `main` chama `shutdown_background` (`trama-cli/src/main.rs:68`). | As threads que o runtime executou e o último `TurnOutcome`. | Não bloqueia. Precisa de `Runtime::close` ou de um `Drop`. |
| `Stop` | `follow_rounds` (`provider_turn.rs:152-157`), quando `after_round` devolve `Break` com `Completed` fora de `MaxTokens`, antes de `close` (`provider_turn.rs:386`). O `Verdict::Stop` do freio também fecha `Completed{ToolUse}` (`provider_turn.rs:149-150`). | `TurnEndHook::for_state`, o `TurnReply` com o texto final (`trama-db/src/turns.rs:391`), o uso somado, thread, turno e modelo. | Sim: o bloqueio vira mensagem `user` com o motivo e mais uma volta no `loop`, o padrão do aviso do freio. Pede um `stop_hook_active` por turno. |
| `StopFailure` | Depois de `close` (`provider_turn.rs:386`) com `Completed{MaxTokens}` ou `Failed`. Inclui a falha antes da primeira rodada (`provider_turn.rs:84-89`) e o turno de reserva vencida que outro processo encerra (`runtime.rs:186`, `:465-473`). | Categoria → `for_failure`; `failure_message` = `API Error: …`; o status só no texto ou no `Failure` em memória (`round.rs:305-323`). | Não, só observa (F10). |
| `SubagentStart` | Sem equivalente no turno de provider: nenhuma tool nativa abre subagente (H12). As filhas são do ACP, em `Children::open` (`children.rs:215`), onde a G09 tira os hooks. | — | — |
| `SubagentStop` | Igual: `Children::finish` (`children.rs:245`), só no ACP. | — | — |
| `PreCompact` | `Compactor::run` (`compaction/mod.rs:250`), antes de `method.compact(job)` (`:274`): resumo e Jev, sempre automáticos. Na nativa, o request só leva `compact_at` (`:171-173`) e o provider decide dentro dele (`StreamEvent::Compacted`, `round.rs:240`), então não há "antes" garantido. Não há compactação manual. | `Job { model, turn, messages, cancel }` (`compaction/mod.rs:76`), o método, o tamanho estimado e se é refit. | Dá para pular (`Ran::Skipped`), salvo no refit, em que a thread não cabe na janela (`compaction/mod.rs:214`) e o request falharia sem a compactação. |
| `PostCompact` | `record` (`compaction/mod.rs:439`), chamado de `run` (`:276`) e de `finish_round` (`:290-311`, a nativa). | O `Compaction` gravado: método, `through`, `readable_summary` (`trama-core/src/compaction.rs:83`), uso. | Não. |
| `PreModelSwitch` | `Runtime::prepare` (`runtime.rs:308`) com `model::choose` (`model.rs:157`): há troca quando `ModelSource::Prompt` difere do `thread_model` (`runtime.rs:380-383`, `:427-428`). Dentro do turno o modelo não muda (H53, `reload.rs:6`). | Modelo antigo (`Inner::thread_model`, `runtime.rs:82`), modelo novo e `source` (`ChosenModel`, `model.rs:143`), thread. | Sim, antes do `submit`: recusar ou manter o modelo da thread. |
| `PostModelSwitch` | Depois do `submit` ou do `request_send_now` que abre o turno no modelo novo (`runtime.rs:387`, `:441`). | O `Turn.model` gravado. | Não. |
| `PermissionRequest` | Sem equivalente no turno de provider (H13). Os pedidos existem só no ACP (`acp_turn.rs:310`). | — | — |
| `PermissionDenied` | Sem equivalente. As recusas que existem são erros da tool, como o sandbox indisponível (`terminal.rs:211-219`) e os caminhos fora do checkout ou em `.git` (`tools/path.rs`); chegam como `PostToolUseFailure`. | — | — |
| `Setup` | Parcial: `Runtime::open_workspace` com `created` (`runtime.rs:195-208`, H29) e `Instance::prepare` (`instance.rs:74`). | Diretório e workspace novo. | Não. |
| `TeammateIdle` | Sem equivalente (H12 tira as mensagens entre agentes). | — | — |
| `TaskCreated` | Sem equivalente: não há tool de tarefas, e o plano é só do ACP. | — | — |
| `TaskCompleted` | Sem equivalente. | — | — |
| `Elicitation` | Sem equivalente no turno de provider (não há MCP); só no ACP (`acp_turn.rs:313`). | — | — |
| `ElicitationResult` | Sem equivalente. | — | — |
| `ConfigChange` | `LiveSettings::read` e `State::layer` (`settings/live.rs:92`, `:118`) percebem a mudança na leitura, e `Reload::round` (`reload.rs:45`) lê no começo de cada rodada. A `trama_settings` grava em `change` (`tools/trama_settings.rs:375`), e `SettingsAccess::edited` (`trama_settings.rs:105`) confere o `edit_file` e o `apply_patch`. | Arquivo, escopo, a versão anterior válida (`Kept`, `live.rs:39-44`) e a nova. | Dá para bloquear tratando a versão nova como rejeitada: a última versão válida já fica guardada (`live.rs:131-143`). Hoje uma versão válida só sobrescreve o `Kept`, sem comparar (`live.rs:126-129`). Sem watcher, a mudança só aparece no começo da rodada. |
| `WorktreeCreate` | Sem equivalente no runtime. O `trama-db` tem `fork_timeline` (`trama-db/src/trees.rs:462`) e `mount_timeline` (`mounts.rs:218`), mas nem o runtime nem o CLI criam checkout por thread. | — | — |
| `WorktreeRemove` | Sem equivalente. | — | — |
| `InstructionsLoaded` | `system_prompt::for_turn` (`system_prompt.rs:42`) → `Instructions::load` (`instructions.rs:58`), chamado em `provider_turn::start` (`provider_turn.rs:183`) a cada turno (H16). As aninhadas entram por `NestedInstructions::attach` (`nested.rs:77`), dentro de `Calls::keep` (`calls.rs:159-162`). | Caminho, pessoal ou do projeto (`instructions.rs:48-53`) e texto; na aninhada, o arquivo que a tool tocou. | Não, só observa. |
| `CwdChanged` | Sem equivalente: o cwd da thread é a raiz do checkout, e o `terminal` abre um `/bin/sh` novo por chamada (`terminal.rs:200-209`); `home: true` só vale para aquele comando. | — | — |
| `FileChanged` | Sem equivalente: não há watcher. O mais perto são `disk_state::snapshot` por rodada (`provider_turn.rs:237`) e `ToolOutput.touched` (`tools/mod.rs:134`). | — | — |
| `DirectoryAdded` | Sem equivalente: os diretórios do turno são o checkout e os repositórios do `thread_scope`, relidos a cada turno (`system_prompt.rs:47-59`). Um repositório que o `open_workspace` acha entra sem evento. | — | — |
| `MessageDisplay` | Parcial e incerto: o runtime manda `TurnEvent::Text` em pedaços (`round.rs:217-219`), e o CLI os mostra em `Output::event` (`trama-cli/src/output.rs:107-109`). Não há uma "mensagem exibida" inteira. | Pedaços de texto com índice. | Não sem buffer. |

Resumo: 13 eventos têm um ponto claro hoje (`PreToolUse`, `PostToolUse`, `PostToolUseFailure`,
`PostToolBatch`, `UserPromptSubmit`, `Stop`, `StopFailure`, `PreCompact`, `PostCompact`,
`PreModelSwitch`, `PostModelSwitch`, `ConfigChange`, `InstructionsLoaded`). 5 pedem um conceito ou
uma API nova (`SessionStart`, `SessionEnd`, `Setup`, `Notification`, `MessageDisplay`). Os outros
15 não têm equivalente no turno de provider.

## 4. Sessão, `session_id` e `transcript_path`

- **Processo do `trama run`**: tem uma thread por chamada (H03), mas executa também os turnos que a
  fila abre (`owner.rs:59-99`). O runtime do M6 vai durar muito e executar várias threads ao mesmo
  tempo, então uma sessão por processo misturaria threads.
- **`Runtime`**: não tem identidade estável. O `LeaseOwnerId` (`runtime.rs:155`, `:174`) muda a cada
  abertura e serve à reserva (H10).
- **Thread**: é o que o Claude Code chama de sessão: uma conversa persistente que se retoma. O
  `ThreadId` é o candidato natural a `session_id`. O CONTEXT evita "sessão" como nome da thread, e o
  ACP já usa `session_id` para a sessão do agente (`SessionBinding`), mas a G09 mantém os dois
  separados.
- Com sessão = thread, `SessionStart` dispara quando um runtime começa a executar a thread
  (`Runtime::spawn`, `runtime.rs:342`): `startup` na thread nova, `resume` na existente. O `Inner`
  precisaria de um conjunto das threads já iniciadas. `SessionEnd` dispara no fechamento do runtime
  (API nova) ou na saída do processo.
- **`transcript_path`**: o transcript é relacional (ADR 0002) e não há arquivo. As opções:
  - o banco (`Instance::database`, `instance.rs:58`), que quebra os hooks que leem JSONL;
  - um JSONL exportado antes de cada chamada, em `inner.temp_dir` ou em
    `<instância>/transcripts/<thread>.jsonl`, no formato do `trama thread show --json`
    (`trama-cli/src/thread.rs:253`) ou no do Claude Code;
  - vazio.
- `permission_mode` não tem equivalente: o turno de provider nunca pede permissão (H13).

## 5. Rodadas em paralelo e o `terminal`

**Encaixe nas rodadas (H14, H21).** Cada `tool_use` começa assim que o input fecha, numa task própria,
sem limite. Os resultados voltam na ordem dos `tool_use` (`calls.rs:1-7`, `:96`).

- `PreToolUse` cabe dentro da task de cada call, e as calls paralelas rodam os hooks em paralelo.
- `PostToolUse` e `PostToolUseFailure` cabem no fim da task ou em `keep`. Em `keep` o hook bloqueia
  o select da rodada.
- `PostToolBatch` cabe uma vez por `RoundEnd::Tools`, antes de `brake` ler a fila.
- Numa tentativa refeita (`Followed::Retry`, `round.rs:193-197`), `stop_tools` derruba as calls que
  não editam (`calls.rs:122-131`). Um processo de hook dentro de uma task abortada precisa morrer junto
  (`kill_on_drop`, grupo de processos).
- O Ctrl-C cancela o `ToolContext::cancel` (`calls.rs:112-117`), e o hook precisa ouvir o mesmo
  token.

**Nomes das tools.** As tools do Trama são `read_file`, `list_directory`, `grep`, `read_tool_output`,
`fetch`, `edit_file` ou `apply_patch`, `terminal` e `trama_settings` (`tools/mod.rs:199-210`), com
inputs próprios: o `terminal` tem `command`, `home` e `timeout_ms`, e o `edit_file` tem `path` e
`edits[]`. Um hook escrito para o Claude Code (`matcher: "Bash"`, `tool_input.command`) não casa
com `terminal` sem um mapeamento de nome e de input.

**O `terminal` não serve inteiro para um hook `command`.** O `Process` (`tools/pty.rs:40`) junta stdout
e stderr num PTY, não escreve no stdin e devolve só o texto visível. Um hook precisa do JSON no stdin,
do stdout separado do stderr e do exit code (o 2 bloqueia). O certo é um `tokio::process::Command` com
pipes; a feature `process` do tokio já está ligada (`trama-runtime/Cargo.toml:21`). Dá para
aproveitar:

- o ambiente sem as credenciais dos providers (`terminal.rs:233-253`, `credentials::credential_env_vars`
  em `trama-llm/src/credentials/mod.rs:120`);
- o `Policy::wrap` do sandbox (`tools/sandbox.rs:161`, `:218`), se os hooks entrarem no sandbox (a H13
  hoje o limita ao terminal);
- o padrão do limite de tempo (`terminal.rs:292-308`) e a morte do grupo de processos (`pty.rs:124-129`).

O handler `http` pode usar o `reqwest`, que já é dependência (tool `fetch`). Como na H13, ele não
bloqueia endereço local nem privado.

## 6. Compactação, filhas, título, fila, hot reload, instruções e modelo

- **Compactação (H18, H25, H27)**: há três caminhos e todos são automáticos. O resumo e o Jev rodam
  antes do request (`Compactor::prepare`, `compaction/mod.rs:144`; `jev_pass` em `:179`;
  `summary_pass` em `:206`). A nativa roda dentro dele (`round.rs:240`, `finish_round` em
  `compaction/mod.rs:290`). Não há compactação manual, então `trigger: manual` e as instruções
  customizadas não têm origem. Decisão: se `SessionStart` com `source: compact` dispara depois de
  `record`, que acontece no meio do turno.
- **Threads filhas (H11)**: só existem no ACP (`children.rs:1-7`), então `SubagentStart` e
  `SubagentStop` continuam inativos, como a D23 previa para a fase 1.
- **Título (H19)**: `Titles::start` (`thread_title.rs:65`) é um pedido auxiliar em paralelo com o
  turno. Nenhum evento corresponde a ele, e ele não deveria disparar hook.
- **Fila e enviar agora (D15, D16, H21)**:
  - a fila é lida no começo do turno e entre rodadas (`provider_turn.rs:182`, `:213-214`, via
    `owner::read_queue`, `owner.rs:123`);
  - o que sobra abre o próximo turno no mesmo handle (`owner.rs:89-98`, `TurnEvent::NextTurn`);
  - o `send_now` cancela o turno aberto, que termina `cancelled` e não dispara `Stop` (F10), e abre um
    turno novo (`runtime.rs:419-450`);
  - decisão: em que processo o `UserPromptSubmit` da mensagem posta na fila dispara, e se a mensagem da
    fila que entra entre rodadas também dispara.
- **Hot reload (H53)**: cada rodada relê as settings (`reload.rs:45`), então uma chave `hooks` valeria
  na rodada seguinte, como as outras. No Claude Code, pela documentação pública, os hooks são lidos no
  início da sessão e uma edição externa pede revisão antes de valer; isso precisa ser conferido no
  binário e decidido contra a H53.
- **Instruções (H16, H34)**: os arquivos são relidos a cada turno (`instructions.rs:1`,
  `system_prompt.rs:59`), e as aninhadas entram pelas tools. Decisão: se `InstructionsLoaded` dispara
  a cada turno ou só quando o conjunto muda.
- **Modelo (H17)**: a troca só acontece entre turnos, pelo `--model` (`Prompt::with_model`,
  `turn.rs:38`). Uma troca de provider para agente, ou de agente para provider, na mesma thread cruza
  a fronteira da G09.

## 7. Settings

- **Schema** (`settings.schema.json` na raiz, embutido por `settings/schema.rs:23`): é um subconjunto
  do JSON Schema 2020-12 (`schema.rs:5-10`): `type`, `enum`, `properties`, `additionalProperties`,
  `items`, `minimum` e `$ref`, mais as anotações `x-scope`, `x-default` e `x-key`. Não há `required`,
  `oneOf` nem `pattern`. A união `command`/`http` de um handler tem de ser conferida por quem lê a
  chave, como o `command` obrigatório dos agentes (`docs/settings.md`, "O schema confere cada arquivo
  sozinho"). Cada objeto declara `additionalProperties`, e cada chave de primeiro nível declara
  `x-scope`.
- **Deriva**: `crates/trama-runtime/tests/settings_schema.rs`. O `:779` confere a tabela de
  `docs/settings.md` entre os marcadores `chaves:início`/`chaves:fim`, o `:797` confere os exemplos,
  o `:652` exige `null`, efeito e escopo em toda chave, e o `:598` confere o schema publicado. Em debug,
  `assert_described` (`settings.rs:282`) para o build quando o código lê uma chave que o schema não
  descreve.
- **Arquivos e mescla**: o da instância e o do workspace (`Inner::settings_files`, `runtime.rs:117`),
  e as flags vão na frente (`Inner::given`, `runtime.rs:109`). Em `merge` (`settings.rs:402`), um
  objeto se mescla chave por chave e uma lista substitui a de baixo: um `hooks.PreToolUse` no workspace
  apagaria o da instância. No Claude Code, os hooks de todas as fontes somam.
- **Onde entra `hooks`**: uma chave de primeiro nível `hooks`, `instance_and_workspace`, com os 33
  nomes em `properties` e `additionalProperties: false`, para um evento com erro de digitação ser
  recusado como o `UnknownHookEvent`. Cada evento leva uma lista de `{matcher, hooks: [{type, command,
  url, headers, timeout, …}]}`. O Claude Code usa camelCase (`allowedEnvVars`, `statusMessage`) e o
  Trama usa snake_case.
- **O arquivo do workspace é versionado e vai para o time** (`docs/settings.md`). Um hook ali roda
  comandos de quem clona o repositório. Não existe mecanismo de confiança.
- **Arquivos do Claude Code**: hoje o Trama só lê os `CLAUDE.md`: o do projeto (`instructions.rs:28`)
  e o de `~` e `~/.claude` (`instructions.rs:36-39`, `:61-70`). Nada lê `~/.claude/settings.json`,
  `.claude/settings.json`, `.claude/settings.local.json`, plugins nem skills (busca exata em
  `crates/`). No ACP, quem lê esses arquivos é o próprio agente (G09,
  `docs/research/m3b-reference-acp.md:431`). Pôr esses arquivos em `settings_files` faria a conferência
  do schema recusá-los por causa das chaves desconhecidas. Eles pedem um leitor próprio, que extraia só
  `hooks`.
- `trama settings check` (`settings_check.rs`) passaria a conferir também os handlers, depois da
  mescla.

## 8. Como a saída de um hook chega à pessoa

- **`TurnEvent`** (`turn.rs:62-164`) é `non_exhaustive`. No CLI, `Output::event` → `notice` →
  `thread_event` → `repeated` termina em `_ => return` (`trama-cli/src/output.rs:107`, `:133`,
  `:256`, `:174`): uma variante nova some calada até ganhar um braço próprio.
- **Saída do CLI (H06)**: o stdout leva só o texto do assistente, e um aviso de hook vai para o
  stderr por `note` (`output.rs:463`). Com `--json`, só sai o `result` no fim (`output.rs:515`), e o
  que o hook disse se perde.
- **Fora do turno**: `UserPromptSubmit` antes de o turno existir, `PreModelSwitch` recusado e
  `SessionEnd` não têm `TurnHandle`, então precisam voltar por `RuntimeError` ou por um canal novo.
- **Logs**: não há `tracing-subscriber` no workspace, e os `tracing::warn!` do runtime não aparecem
  em lugar nenhum.
- **Banco**: a última migration é `0017_thread_metadata.sql`, e a próxima livre é a **0018**
  (`trama-db/src/migrate.rs:107-112`). Ela só é necessária em alguns casos:
  - sem migration: o contexto injetado vira mensagem `system` ou `user` por `append_message`, no
    `content_json` que já existe;
  - um `ContentBlock` novo pede uma evolução v5 do `MessageContent` (D29), também sem SQL;
  - com migration: registrar as execuções (evento, handler, exit code, duração, decisão, saída
    redigida) para o `trama thread show`, ou guardar o status HTTP da F09 numa coluna.

## 9. Redaction

- **Não existe `trama-redact`** em `111e661`: os membros do workspace são `trama-acp`, `-cli`,
  `-core`, `-db`, `-jev`, `-llm`, `-runtime` e `-sync` (`Cargo.toml:3-11`).
- **O que existe**:
  - `sensitive`, `redacted`, `userinfos` e `without_userinfo` da `trama_settings`
    (`tools/trama_settings.rs:468-541`, privadas, H55);
  - o ambiente do terminal sem as variáveis de credencial (`terminal.rs:233-253`);
  - o `ANTHROPIC_API_KEY` fora do ambiente do agente ACP (`trama-acp/src/command.rs:12`,
    `auth.rs:185`, G06);
  - os `Debug` que escondem segredo (`trama-llm/src/credentials/mod.rs:197`, `:274`, `:359`;
    `headers.rs:62`; `custom.rs:275`; `chatgpt.rs:65`, `:238`; `openrouter.rs:119`;
    `trama-runtime/src/credentials.rs:52`).
- **Para os hooks**:
  - o JSON de entrada leva prompt, `tool_input` e `tool_response`, que podem trazer token;
  - o ambiente do hook decide se as chaves dos providers vazam para um comando de workspace
    versionado;
  - os headers `http` precisam do segredo fora das settings (H44), como no `$VAR` com
    `allowedEnvVars` do Claude Code;
  - stdout e stderr mostrados ou gravados pedem as funções da `trama_settings` num módulo comum.

## Lacunas

1. O contrato de input e output de cada evento do Claude Code 2.1.325 não está no repositório, só os
   nomes. Ele precisa ser lido no binário, sobretudo dos eventos novos.
2. O que é a sessão (thread, processo ou runtime) e o que vai em `session_id`, `transcript_path` e
   `permission_mode`.
3. `SessionEnd` precisa de uma API de fechamento do `Runtime`, que não existe.
4. Mapear ou não os nomes e os inputs das tools nativas para os do Claude Code (`terminal` ↔ `Bash`),
   já que a D23 manda ler os arquivos do Claude Code.
5. A mescla de `hooks` entre instância, workspace e arquivos do Claude Code: somar, como o Claude
   Code, ou substituir, como a mescla do Trama.
6. Quais arquivos do Claude Code entram (usuário, projeto, local, plugins), com que escopo, e o leitor
   separado que eles pedem.
7. A confiança nos hooks do arquivo versionado do workspace, e hot reload (H53) ou snapshot na
   abertura.
8. O processo do hook: shell, sandbox ou não, ambiente com ou sem credenciais, timeout padrão e
   cancelamento pelo Ctrl-C.
9. `PreToolUse` com `ask` sem UI de permissão, e se `PostToolUse` roda na task da call ou em `keep`.
10. `UserPromptSubmit` da mensagem posta na fila (qual processo) e da thread nova, que ainda não tem
    id.
11. `Stop` que continua o turno: como fica com o freio H15 e a H37 e com o `stop_hook_active`.
12. `StopFailure` do turno que outro processo encerra por reserva vencida, e o status HTTP separado
    do texto.
13. `PreCompact` na compactação nativa, o refit que não pode ser pulado e a falta de compactação
    manual.
14. Persistência (migration 0018 ou não), a exibição no CLI (as variantes que hoje somem caladas) e o
    `--json`.
15. Um módulo comum de redaction, já que o `trama-redact` não existe.
16. Os ambientes remotos (#72): o hook roda na instância local mesmo quando a tool roda no ambiente?
