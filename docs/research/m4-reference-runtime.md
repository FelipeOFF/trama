# M4 — Como a referência roda um turno de provider de ponta a ponta

Data: 2026-11-18

Escopo: o que o binário analisado em `~/Projects/delta/` faz, como referência de comportamento (ADR 0001). Não transcreve código. Complementa `docs/research/m3-reference-llm.md` (retry, SSE, cancelamento do stream, defaults de request), `m3b-reference-acp.md` (turno ACP, permissões ACP) e `m1-reference-behavior.md` (um turno por thread, envio interrompe). O que já está nessas notas só aparece aqui como referência cruzada.

Convenções:

- Evidência relativa a `~/Projects/delta/decompiled/`, no formato `arquivo — símbolo`. No corpus os crates aparecem como `trama_*`; no binário as strings dizem `delta`/`DELTA_` (`delta_runner`, `delta_thread`, `DELTA_CONFIG_DIR`). Cito as strings como estão no binário.
- `str@0x…` é um offset no dump de strings do `delta-app` (`offset = addr − 0x100000000`). Li strings e tabelas de ponteiros direto do binário, só leitura.
- Rodei só comandos sem efeito: `delta <sub> --debug --help` para `runner serve` e os subcomandos de `thread` (saída em `scratchpad/cli-sub-help.txt`) e `delta thread contract --json`. Não rodei `delta-app run`, `thread request` nem nada que abra o banco real.
- O corpo do laço principal (`TurnRunner::run_rounds::{closure#0}`) **não foi decompilado**. Só existem as closures internas e a drop glue. O desenho do laço abaixo foi reconstruído dessas closures, da telemetria e das strings.
- `jg` devolveu poucas pistas, só com localização e sem trecho. O grosso da busca saiu do índice de nomes do scratchpad (`name-index.tsv`), de `grep` e do grafo.

---

## 1. CLI: `runner`, `thread` e modo headless

**Comportamento.**

- **O CLI `delta` não roda turno.** Ele é um cliente IPC do app. Para cada comando, abre uma instância privada do app (`delta-app --no-window --private-ipc --stdin-lease`: "Starts the application headless without creating a window for CLI requests"). O app responde: "runner serving must be handled by the application".
- **`delta runner serve [--name]`.** Faz login se precisar (imprime URL para aprovar), registra a máquina na conta como runner e atende turnos até ser interrompido.
  - Os turnos chegam pela nuvem: `RunnerRequest<StartTurn>` num canal e uma lane por turno (`serve_start_turns`, `serve_one_start_turn`, `spawn_lane`, `TurnLease`).
  - Cada turno roda no mesmo motor da GUI (`ThreadTurns` → `TurnRunner`), e o resultado volta pela sincronização da thread.
  - Imprime só o progresso do registro (`{"operation":"registered",…}`), não o conteúdo do turno.
  - Ao parar, remove o registro, a menos que a máquina esteja registrada em Settings ("This machine is registered in Settings, so it stays registered after this command stops.").
- **`delta thread`** tem dois grupos:
  - **Leitura e colaboração**: `list`, `show`, `search`, `tree`, `share`, `fork`, `sync`, `request`. `request` imprime as mensagens do request ao modelo como JSON.
  - **`query`** é a única chamada LLM direta pelo terminal. Ela responde a uma pergunta usando transcripts persistidos, com `--model` e por padrão o modelo default do registro. Não é turno de agente.
  - **"Record conversations"** é o contrato para um *produtor externo* (ex.: `claude-code`) gravar a própria conversa numa thread. Não executa nada:
    - `create --source --external-id [--prompt] [--model provider/model-id[effort=LEVEL]]`;
    - `append`: JSONL schema-1 no stdin, com um recibo por registro (`--acknowledge server|local`);
    - `watch`: mantém vivo o turno do produtor enquanto o processo dele existe;
    - `status`, `stop`, `capture start|stop` (atribui edições em disco a uma tool call), `send`, `mount` e `merge`;
    - `contract` → `{"min":8,"max":12}`.
  - **`thread stop`**: "Delta's agent stops at once; an external harness learns that its turn was superseded and stops itself."
  - **`thread send`** entrega uma mensagem de agente a outra thread e pede ao host dela que responda, o que dispara um turno no app.
- **Existe um modo headless que roda um turno pelo terminal, mas no binário do app, não no CLI.** É o subcomando `run` do `delta-app` (`trama_app::eval_run`, crate `delta_headless`, nome interno "eval run"):
  - Argumentos: `--model MODEL` ("Model id used to pick the agent"), `--repo PATH_OR_URL` (anexa como worktree um caminho local ou URL git; o padrão é o cwd), `--thread-id` (acrescenta o prompt a uma thread existente; não combina com `--repo`), `--output` ("Write a versioned JSON artifact containing the run summary and model messages") e `PROMPT` (lido do stdin se omitido).
  - Exige conta logada e organização ("cannot run thread: no organization selected").
  - Passos:
    1. Clona o repositório de forma não interativa em `headless-clones`, com askpass que recusa prompt.
    2. Roda `.agents/prepare` se existir.
    3. Espera os providers carregarem e resolve o modelo exato.
    4. Grava o prompt como rascunho e o sela como mensagem do usuário.
    5. Roda um turno com `HeadlessTurnPresenter`.
    6. Sincroniza com a nuvem e publica a thread.
  - **Saída**: durante o turno, só log. O presenter headless não imprime stream; erros vão para a thread. No fim, imprime em stdout um `RunSummary` JSON formatado com:
    - `thread_id`, `join_id`, `delta_url`, `web_url`, `model`;
    - `outcome`: `completed`, `errored`, `blocked` ou `invalid_change_guide`;
    - `timing`: `total_ms`, `pre_turn_ms`, `turn_ms`, `post_turn_sync_ms`;
    - `tokens`: input, cache creation, cache read, output, totais e `cache_efficiency`;
    - `model_request_count`.

**Evidência.**
- `cli-help.txt`; `scratchpad/cli-sub-help.txt` (ajuda de `runner serve`, `thread create/append/watch/status/stop/send/capture/contract/query/show/request`).
- `str@0x9f5…` (bloco `StartupOptions`): `--no-window`, `--private-ipc`, `--stdin-lease`. Strings do CLI: "private Delta app exited before it was ready", "runner serving must be handled by the application".
- `_misc/command_001faa84.c:1867-1875` (`Command::new("run")` + `eval_run::RunArgs::augment_args`); `_misc/main_001f15f0.c:572-576,1003` (despacho de `"run"` → `eval_run::run`).
- `str@0x9dd20c9-0x9dd2240` (ajuda dos argumentos de `RunArgs`).
- `_misc/_closure_0__017229e4.c` — `trama_headless::run::{closure#0}`: clone, workspace, `wait_for_models`, `create_tool_registry`, `TurnRunner`, `share_thread`.
- `__mut_serde_json/.../Stdout_.../PrettyFormatter___00a876b0.c` — `RunSummary::serialize`. Nomes dos campos em `str@0x95d88c5`.
- `str@0x9dcbd61`, `0x9dcbfa3`, `0x9dc9694`: "headless-clones", "--repo is not supported with --thread-id", "Running .agents/prepare failed", `completed/errored/blocked/invalid_change_guide`.
- `_misc/turn_progressed_02f59c18.c` — o `HeadlessTurnPresenter` só loga e grava erro na thread.
- Símbolos de `trama_app::app::runner_serve::{admit, execute, progress, remove_registration, serve_until_failure}` e `trama_runner::runner::*`.

**Certeza.** Alta para a ajuda e os argumentos de `run`. Alta para `runner serve` ser feito pelo app via IPC. Média para o fluxo interno do `run` headless, reconstruído pelas chamadas. Baixa para `run` estar oculto: não rodei `delta-app run --help`.

---

## 2. Loop do agente

**Comportamento.**

- **Rodadas.** `TurnRunner::run` → `run_rounds`. Cada rodada repete os mesmos passos:
  1. Relata eventos de worktree (edições externas) antes da rodada.
  2. Checa se precisa compactar (seção 10).
  3. Monta o request **a partir do transcript gravado na thread** (`PreparedAgentRequest::with_thread`, `AgentMessage::from_thread_messages`, `thread::request_messages::{ToolResult, ToolResultContent, …}`), não de uma lista em memória.
  4. Faz o streaming, que grava texto e thinking na thread chunk a chunk (seção 6).
- **Tools rodam durante o stream e em paralelo.**
  - Cada `tool_use` cuja entrada termina vira uma future num `FuturesUnordered`. O input JSON é finalizado numa task à parte (`json_task`, `FinalizedToolJson`, `parse_tool_json`).
  - A telemetria mede `input_stream_duration_us`, `post_input_observed_duration_us`, `tool_output_wait_after_stop_us` e `maximum_active_tool_count`: a tool começa antes do `Stop` e o laço espera as saídas depois.
  - O terminal chega a receber o comando enquanto ele ainda está chegando ("Terminal input streaming was canceled", "streamed terminal command changed its previously emitted prefix").
  - O system prompt manda o modelo agrupar chamadas independentes "so they run in parallel". Providers custom têm a flag `custom-model-parallel-tool-calls`.
- **Volta do resultado.** A saída de cada tool é gravada no segmento da tool call na thread (`set_tool_call_output`). Saídas longas ficam retidas localmente em páginas, com handle `out_…`. No request seguinte, o coletor transforma isso em `tool_result`. `ResponseWriter::pause_for_tools` fecha a mensagem do assistente nesse ponto (`insert_assistant_message_boundary`).
- **Limite de iterações: não há número fixo de rodadas.** O freio é o `RepeatedToolTracker`:
  - Se a mesma tool roda com entrada idêntica em **3 rodadas seguidas** sem mudança no filesystem, ou a mesma estratégia falha 3 vezes, o app injeta um aviso ("Repeated tool call: … Change strategy before the next round").
  - Mais **2 rodadas** sem edição bem-sucedida encerram o turno ("Tool call loop stopped: … Autonomous tool use has stopped…").
  - Turnos ACP têm `max_turn_requests` próprio, que vem do agente.
- **Fim do turno.** O turno acaba quando:
  - a rodada termina sem tool call;
  - o tracker encerra o turno;
  - há cancelamento, ou erro fatal depois dos retries (M3 §1);
  - o turno perde a posse da geração (`owns_generation`).
- O prompt pede: "if waiting with no user input needed, end the turn with no text rather than send a progress report".
- `max_tokens` e `refusal` geram um aviso de parada no transcript (`push_stop_notice`). Não achei continuação automática depois de `max_tokens`.

**Evidência.**
- Símbolos `TurnRunner::{run, run_rounds, finish_round, record_unavailable_tool, emit_round_timing}`. `_misc/push_01c90b80.c` (`FuturesUnordered<run_rounds::{closure#0}::{closure#48}::{closure#0}>::push`).
- `_misc/_closure_29__01b47f9c.c`, `_closure_31__01b48098.c` (`push_agent_text` e `finish_agent_text`); `_closure_36/37` (thinking e assinatura); `_closure_45` (`capture_tool_output`).
- `_misc/pause_for_tools_02faa6a0.c`; `_misc/complete_cancelled_tools_02f4bb58.c` (`set_tool_call_output`).
- `str@0xa0186e0-0xa018aad` (mensagens do tracker); `str@0xa0188a4` (campos de "Agent Round Timing"); `str@0xa018bbd` (campos de "Agent Tool Call Completed"); `str@0xa08bc95`.
- `str@0x9ff99e4` (seção "## Tool calls" do system prompt).

**Certeza.** Alta para o paralelismo e para o tracker 3+2. Média para "tool começa antes do Stop", deduzido da telemetria e do terminal com stream. Média para "sem limite fixo", porque o corpo do laço não foi decompilado.

---

## 3. Tools nativas

Os nomes que o modelo vê saem de `visible_tool_names_for_model`, que monta grupos por capacidade.

**Grupos.**
- **Sempre (só leitura)**: `grep`, `read_diff`, `read_file`, `read_tool_output`, `delta_thread`, `skill`, `list_directory`, `read_notes`.
- **Com edição**: `delta_settings`, `add_note`, `remove_note`, `merge_worktrees` (fora de um modo) e **`edit_file` ou `apply_patch`**. `apply_patch` vai para modelos com tool call livre (`model_supports_freeform_tool_calls`, tools "custom" da OpenAI); `edit_file` para os demais.
- **Com web**: `fetch`, `web_search`.
- **Com terminal**: `terminal`.
- **Mensagens entre agentes**: `send_agent_message` (e `send_subagent_message` em subagente).
- **Delegação, quando disponível**: `spawn_subthread`/`spawn_subagent` e `list_subagent_models`.
- **MCP, quando há servidores**: `search_mcp_tools` e `invoke_mcp_tool`. O app não expõe cada tool MCP; expõe uma busca e uma invocação.

| Tool | O que faz | Parâmetros principais | Limites | Só leitura |
|---|---|---|---|---|
| `read_file` | Lê arquivo do worktree com número de linha estilo `cat -n` | `worktree` (UUID), `path` (também `scratch://` e `attachment://`), `start_line`, `end_line`, `tool_output_id` | Arquivo grande devolve outline (símbolos + linhas). Imagem é reduzida. Scratch até 8 MiB. Saída paginada. Anexa automaticamente o `AGENTS.md` aninhado que se aplica | sim |
| `list_directory` | Lista filhos imediatos | `worktree`, `path` | não recursivo | sim |
| `grep` | Regex (sintaxe Rust) em arquivos, páginas `out_…` ou anexos | `pattern`, `globs`, `path`, `max_matches`, `output_mode` (`lines`/`files`), `case_sensitive` (padrão true), `literal`, `output`, `tool_output_id` | 50 resultados por padrão, teto 200. Com ≤5 resultados, expande o símbolo que envolve cada um | sim |
| `read_tool_output` | Lê uma página de saída retida | `output` (`out_…`), `page` | tamanho da página não encontrado | sim |
| `read_diff` | Diff de worktree | não encontrado | — | sim |
| `read_notes` | Lê notas ancoradas em linhas | kind, path | — | sim |
| `delta_thread` | Busca, lê e bifurca threads (subcomandos de `delta thread`) | `commands` | Transcript acima de 16 KiB devolve o resumo em cache | quase (fork, create e tags gravam) |
| `skill` | Carrega uma skill do catálogo | `name`, `worktree` | — | sim |
| `edit_file` | Edições por trecho | `path`, `edits` | input incompleto é rejeitado ("No edits were made.") | não |
| `apply_patch` | Patch livre (formato `*** Begin Patch`) | patch | 3 linhas de contexto, `@@` para desambiguar. Conteúdo velho é rejeitado ("Stale content") | não |
| `add_note` / `remove_note` | Notas versionadas junto ao código | `path`, `kind` (≤64), `payload` (≤16 KiB), linhas | — | não |
| `delta_settings` | get/set/unset de settings por JSON Pointer | operação, path | escopo restrito | não |
| `merge_worktrees` | Puxa mudanças de threads relacionadas | `sources[]`, cada uma com `thread_id` ou `timeline`, mais `worktree` e `version` | `version` ≤16 KiB; não atômico entre worktrees | não |
| `terminal` | Comando num PTY novo (`/bin/sh`) por chamada | `command`, `worktree` ou `home`, `timeout_ms`, `background`, `session_id`, `stop`, `list` | Timeout global `maximum_terminal_timeout_ms` limita os comandos em primeiro plano. Saída paginada, página mais recente primeiro; o prompt proíbe `head`/`tail`. Background sobrevive ao turno (1 h de teto em Cloud Runner) e avisa com `<terminal-notification>`. Há máximo de terminais em background (valor não encontrado). Sandbox opcional | não |
| `fetch` | URL → Markdown | `url` | resposta acima de 512 KiB é rejeitada; paginada | sim (rede) |
| `web_search` | Busca web com snippets e links | `query` | provider de busca da conta | sim (rede) |
| `spawn_subthread` | Abre subthread em background | `prompt`, `title`, `profile` (`worker`/`scout`/`reviewer`/custom), `model` | Volta quando aceita. Concorrência 4 por pai, 8 no total | não |
| `list_subagent_models` | Lista modelos e esforços para subagente | — | — | sim |
| `send_agent_message` | Mensagem para o agente de outra thread | `recipient`, `message` | — | não |
| `search_mcp_tools` / `invoke_mcp_tool` | Descoberta e chamada MCP | consulta / nome + args | — | depende |

**Evidência.**
- `_misc/visible_tool_names_for_model_02ef318c.c` (grupos e nomes; `str@0xa017d30`=`grep`, `0xa015f20`=`read_tool_output`, `0xa017d18`=`add_note`).
- `_misc/create_base_tool_registry_02ef3058.c`; `_misc/turn_tool_definitions_02ef2a08.c`; `symbols/tools-api.txt`.
- Descrições das tools: `str@0xa08dd20-0xa08f0xx` (terminal), `0xa0b1395-0xa0b2b9a` (list_directory, read_tool_output, grep, fetch, read_file), `0xa0a746a-0xa0a8b99` (notas, web_search, spawn_subthread, skill, list_subagent_models), `0xa0b0ba8-0xa0b1315` (delta_thread), `0xa091868-0xa0918fe` (apply_patch).
- `str@0x9ff8f82` (MCP).

**Certeza.** Alta para nomes, grupos, parâmetros e limites citados. Baixa para `read_diff` e para o tamanho da página.

---

## 4. Permissões das tools

**Comportamento.**
- **Tools nativas não pedem aprovação.** Não há pedido de permissão, nem modo "perguntar/permitir sempre", nem regra por tool ou por caminho. O único sistema de permissão (`AllowOnce`/`AllowAlways`/`RejectOnce`/`RejectAlways`, `decided_by`) é o do ACP (M3b §3).
- **No lugar disso, quatro coisas limitam as tools:**
  1. **Instrução no system prompt** ("## Acting on users' machines"): trabalhar livre dentro dos worktrees e pedir confirmação antes de algo irreversível ou fora do workspace (force-push, publicar, apagar fora). Merge ou push em branch compartilhado precisa de autorização explícita. Em Cloud Runner o texto muda: "This is your isolated sandbox… without asking".
  2. **Capacidades por perfil**: `scout` e `reviewer` têm terminal e web, sem tools de edição. Subthreads e o welcome thread recebem conjuntos restritos (`subagent_tool_access`, `restrict_thread_creation`).
  3. **Somente leitura por permissão da thread**: numa thread compartilhada só para visualização, a escrita é recusada (`view_only_refusal`).
  4. **Sandbox de terminal, opcional** ("Terminal Sandbox", vale para a conta): seatbelt no macOS e `bwrap` no Linux. Leitura e rede ficam livres; escrita só nos worktrees, temp, scratch e caches de pacote. Hooks e config do git ficam só leitura. O prompt manda reportar `Operation not permitted` em vez de contornar.
- **Sem UI** (headless, runner): nada muda para tools nativas, porque nunca há pergunta. No ACP, quem responde é a pessoa da máquina que roda o agente, e uma elicitation sem ninguém para responder é cancelada (M3b).

**Evidência.**
- Busca por `permission|approval|confirm` nos crates `tools`, `trama_runner`, `thread` e `agent_profiles`: só aparece `thread::harness::permissions::Acp*` e `tools::direnv::direnv_permission`.
- `str@0x9ffa2e0-0x9ffa7b8` (texto de "Acting on users' machines"); `str@0x9ffc5bd`.
- `str@0xa08cc43` ("## Sandbox"); `str@0x9d52f0c` (setting); `str@0xa0b8e75-0xa0ba386` (perfil seatbelt e `bwrap`).
- `str@0xa0a84d7-0xa0a85fe` (perfis); `_misc/view_only_refusal_08f0c2c8.c`; `_misc/subagent_tool_access_02ef28d0.c`.

**Certeza.** Alta para "sem aprovação em tool nativa". Alta para o sandbox existir e para o que ele cobre. Média para os detalhes de cada perfil.

---

## 5. System prompt e contexto

**Comportamento.**

**Montagem** (`SystemPrompt::new`). O prompt é uma lista de seções, nesta ordem. A mesma ordem serve de chave do fingerprint de cache: `system.base`, `.model`, `.profile`, `.comments`, `.agent_comment_replies`, `.user_mentions`, `.patch_editor`, `.subagent_delegation`, `.attached_subagent`, `.subthread`, `.worktrees`, `.external_edits`, `.skills`, `.mcp_servers`, `.rules`.

1. **Base** (~9,4 KB fixos, a menos que o perfil traga um texto próprio). Contém:
   - papel ("You are the Delta agent in a multiplayer environment…");
   - "Working in the codebase", "Tool calls", "Environment" (worktrees, CDPATH, Git e o remote `local`), "Acting on users' machines";
   - "Communication" (resultado primeiro; dizer o que foi e o que não foi verificado), Markdown/Mermaid, "Message senders" (prefixo `[name]: `).
2. **Model**: "## Model Information — You are powered by the model named {nome}."
3. **Profile**: texto do perfil, quando há.
4. **Comments e replies**: como ler `<comments>` e responder com blocos.
5. **User mentions**: links `delta://user/<id>`.
6. **apply_patch**: só se o modelo usa patch.
7. **Subagentes**: política de delegação ("Only When Asked"); subagente anexado; isolated × shared.
8. **"## Delta worktrees"**: lista "- {label} ({id})" e como linkar `worktree://`.
9. **External edits**: formato do bloco `<external-edits>`.
10. **Skills**: `<available_skills>` com nome, descrição, origem e worktree.
11. **MCP servers**: lista ou "No MCP servers are currently available".
12. **Rules**: "## User's Custom Instructions" (regras globais) e depois "There are project rules that apply to these root directories:" (regras por worktree).

**Arquivos de instrução.**
- **Projeto**, na raiz de cada worktree: o primeiro arquivo não vazio desta lista vence: `.rules`, `.cursorrules`, `.windsurfrules`, `.clinerules`, `.github/copilot-instructions.md`, `AGENT.md`, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`. É a mesma lista e a mesma ordem do Zed.
- **Pessoal ("Personal AGENTS.md")**:
  - Diretórios: `$DELTA_CONFIG_DIR` (se definido e absoluto, só ele). Senão, `~/.config/delta` e depois `dirs::config_dir()/delta` (no macOS, `~/Library/Application Support/delta`), sem repetir.
  - Em cada diretório, `AGENT.md` antes de `AGENTS.md`; vale o primeiro não vazio.
  - É relido no início de todo turno e entra antes das regras do projeto; o projeto vence em conflito.
- **Aninhados**: não entram no prompt. `read_file` e as tools de edição anexam o `AGENT.md`/`AGENTS.md` do diretório tocado e dos ancestrais ("Further instruction files may apply in the touched directories."; "Read the applicable AGENTS.md files before continuing.").
- `CLAUDE.md`, `CLAUDE.local.md` e `.claude/CLAUDE.md` só são tratados à parte no ACP, como exclusões no `_meta` do Claude (M3b §10).

**O que mais entra no contexto.**
- `<thread-context>`: link de compartilhamento e regras de PR, ou "No share link is available…".
- `<execution-environment>`: "local" ou "Cloud Runner… isolated sandbox". Entra pelo `request_context` do presenter e diz "supersedes earlier", ou seja, é reinjetado quando muda.
- Bloco "External changes:" com `<external-edits>`, inserido antes de cada rodada quando houve edição de fora.
- Notificações `<terminal-notification>`.
- **Não encontrado**: data ou hora, sistema operacional, `git status`, árvore de arquivos. Procurei "current date", "today", "operating system", "%Y-%m-%d" perto do prompt. O formato de data que existe é de UI.

**Evidência.**
- `_misc/new_02cfd9d4.c` (`SystemPrompt::new`: blocos em `str@0x9ff8fe1` (0x24f3 B), `0x9ff7539`, `0x9ff7db6`, `0x9ffb4d4`, `0x9ffb797`, `0x9ffb980`, `0x9ffbc36`, `0x9ff8efa`, `0x9ffbe61`, skills e MCP).
- `str@0xa0181f5` (ordem das seções); `_misc/set_model_name_02cfd77c.c` (`str@0xb6788ab`); `_misc/initial_prompt_message_06fc53d0.c` (`str@0xb38d2bd`).
- `_misc/poll_02ec8968.c` (`load_rules_file_for_worktree`, tabela `RULES_FILE_NAMES` lida em `0x10b9a1d80`: 9 entradas na ordem acima).
- `_misc/resolve_global_rules_directories_02eb8414.c` e `_misc/global_rules_directories_02698b08.c` (`DELTA_CONFIG_DIR`, `.config` + "delta", `config_dir`).
- `str@0x958fc1f` ("Personal AGENTS.md… re-reads the file at the start of each turn and places it before project rules; project rules win on conflict"); `str@0xb63109e` ("checks AGENT.md before AGENTS.md").
- `str@0x9ff91e4`, `0xa09125d`, `0xa091093`.
- `_misc/thread_request_context_02d088d8.c`; `_misc/request_context_02f5df7c.c`.
- Skills: `.agents/skills/<name>/SKILL.md` no projeto, com `.delta/skills` sobrescrevendo, e `~/.agents/skills` global (`str@0x959b0f4-0x959b251`).

**Certeza.** Alta para a ordem das seções, a lista e a ordem dos arquivos de regra e os diretórios pessoais. Média para "primeiro não vazio vence" nos arquivos de projeto: está explícito só para os pessoais. Média para "sem data e sem git no prompt".

---

## 6. Persistência durante o stream

**Comportamento.**
- **Cada chunk vai para a thread na hora.** Texto e thinking são escritos no documento replicado (CRDT do tramadb) a cada chunk de stream:
  - texto: `Thread::push_agent_text`, depois de redigir segredos com `SecretSet::redact_chunk`;
  - thinking: `ThinkingWriter::push_text` e `push_signature`.
  - Não há buffer por bloco nem gravação só no fim. A tool call ganha uma região reservada no transcript antes de rodar (`reserve_tool_call_region`, `insert_tool_call`), e a saída é gravada quando chega.
- **Do documento para o disco** o tramadb grava os deltas em lote (`save_history_tramas_batch`, `finish_local_trama_save`) e depois os replica para a nuvem (outbox). Não achei o intervalo nem o tamanho do lote.
- **Estado do turno**: não existem os nomes `pending/streaming/waiting/completed`. O estado é um registro replicado por thread, `GenerationState`, com contador de geração e ator dono. As transições, pelos métodos:
  - `request_generation` → pedido;
  - `claim_requested_generation(_locally)` → ativo e dono;
  - `mark_own_generation_started` e `mark_own_generation_round` → em execução, com rodada;
  - `mark_own_generation_awaiting_retry` → esperando retry;
  - `checkpoint_generation_progress` → progresso salvo para retomar;
  - `finish_completed_generation` e `settle_completed_generation` → concluído;
  - `stop_active_generation` e `clear_own_generation` → ocioso.
  - O estado de admissão de um turno usa outros nomes (`StartedTurn`, `ActiveTurn`, `Queued`, `WaitingForModel`, `PreparationPending`, `CompactionRunning`, `NoModel`…).
- **Turno cancelado**:
  - o parcial fica;
  - as tools pendentes recebem saída de cancelamento (o terminal grava o que estava visível e "Command was interrupted by the user");
  - compactações inacabadas são removidas;
  - o estado é marcado como cancelado (M3 §6).
- **Turno com falha**: o parcial fica, a mensagem de erro é gravada na thread (`set_error_message`, `ErrorReport`), e o retry segue M3 §1/§5.
- **App que fechou no meio**: a thread aparece como "Delta quit while this thread was still running". Na recuperação, o app retoma o turno interrompido ou o cancela. Para retomar, descarta a rodada parcial (`discard_interrupted_round`) e oferece retry.

**Evidência.**
- `_misc/push_agent_text_06fc85bc.c`; `_misc/_closure_29__01b47f9c.c`; `_misc/flush_02fb1e18.c`; `_misc/finish_02fb2258.c`; `_misc/reserve_tool_call_02fab90c.c`.
- Símbolos `tramadb::client::Client::{save_history_tramas_batch, finish_local_trama_save, emit_history_local_save}`.
- Símbolos `thread::generation::*` e `Thread::{mark_*, claim_*, checkpoint_generation_progress, …}`; `str@0x9ffcf78` (estados de admissão).
- `_misc/on_cancel_041351d4.c` (`TerminalTool::on_cancel`); `str@0xa08cb3b`; `_misc/cancel_own_turn_state_02f4a25c.c`.
- `str@…450248` ("Delta quit while this thread was still running"); `str@0xb63ae3f-0xb63bb81` (retomar ou cancelar o interrompido).

**Certeza.** Alta para "por chunk no documento". Baixa para a cadência de gravação no disco. Média para a sequência de estados, deduzida dos nomes de método (não achei os nomes das variantes).

---

## 7. Fila

**Comportamento.**
- **Mensagens do usuário não vão para uma fila.** Enviar com turno ativo interrompe e substitui: `stop_active_generation` e depois um turno novo (M1 §2). Não achei fila de prompts do usuário nem envio "depois deste turno".
- **Entrada de agentes** (relatório de subthread, `send_agent_message`, `thread send`) não entra no meio do turno. Ela fica pendente e é atendida **depois que o turno termina**: `finish_turn` chama `deliver_saved_subthread_reports` e depois `answer_pending_agent_input`, o que abre um turno novo. Um turno iniciado por agente com o slot ocupado vai para uma fila de um lugar ("dropping an earlier queued turn the agent began on its own").
- **Entre rodadas, só entra contexto gerado pelo app**: edições externas (`report_worktree_events_before_round`) e os blocos `<execution-environment>`/`<thread-context>` quando mudam.
- O headless sela todas as mensagens de usuário pendentes no fim da thread antes de enviar (`commit_and_seal_trailing_user_messages`; "the thread has no trailing user messages to send").

**Evidência.**
- `_misc/finish_turn_02cfffc8.c:711,1702,2187,2192`.
- Grafo: os callers de `answer_pending_agent_input` incluem `finish_turn`; os de `report_worktree_events_before_round` são closures da rodada.
- `str@0xb678c12`; `_misc/commit_and_seal_trailing_user_messages_0203b0a0.c`.
- M1 §2 (`send_with_model_load_grace`).

**Certeza.** Alta para "entrada de agente só depois do turno". Média para "sem fila de usuário": a busca foi por strings e símbolos.

---

## 8. Título da thread

**Comportamento.**
- **É automático.** `ThreadView::summarize` roda a cada envio, logo depois de despachar o turno, em paralelo com ele. Também dá para pedir de novo ("Regenerate Thread Title").
- **Um pedido só gera quatro campos.** O modelo responde um JSON com:
  - `title`: estilo assunto de commit, no imperativo, até 7 palavras, sentence case, sem pontuação final;
  - `summary` (2-3 frases), `keywords` (8-20) e `intents` (1-6).
- **O que vai no pedido**: o transcript (USER/AGENT, com tool output omitido), os nomes dos repositórios e os títulos das irmãs. Tudo marcado como dado não confiável, e o título precisa se distinguir das irmãs.
- **Modelo usado**: o próprio modelo da thread via `model_for_auxiliary_request`. Se o provider não aceita requests auxiliares (ex.: assinatura ChatGPT, custom), cai no modelo default do registro. Em thread ACP, só gera se a setting "Summarize Claude Agent and Other Agent Threads" estiver ligada.
- **Resumo por troca**: há um segundo prompt, "one factual sentence of at most 35 words", para resumir cada par pergunta/resposta.

**Evidência.**
- `_misc/send_with_model_load_grace_03559f7c.c:1240-1262` (`dispatch_assistant_turn` seguido de `summarize`).
- `_misc/summary_model_03567f30.c` (`model_key` → `resolve_model` → `model_for_auxiliary_request`; `delta_models_on_acp_threads`); `_misc/model_for_auxiliary_request_04f0aa68.c`; `_misc/supports_auxiliary_requests_*.c`.
- `str@0xa051ae7-0xa052933` (prompts); `thread_view::summary::{ThreadMetadataRequest, parse_generated_search_summary}`.

**Certeza.** Alta para o prompt e os campos. Média para o modelo e o momento. Não decompilei a condição que pula a geração quando a thread já tem nome.

---

## 9. Escolha de modelo

**Comportamento.**
- **Default.** O catálogo de modelos vem da nuvem por provider (`anthropic`, `open_ai`, `google`, `x_ai`), com campos `models`, `default_model`, `default_fast_model` e `recommended_models`.
  - `LanguageModelRegistry::default_model` ordena os providers disponíveis por prioridade e pega o default do primeiro.
  - Há defaults por papel (`default_model_id_for_role`). Não há id default fixo no código.
- **Onde fica a escolha**:
  - na thread: `model_key` = provider_id + model_id, replicado no documento;
  - por modelo, em `model_preferences`, que identifica o modelo por `provider_id` + `model_id`;
  - no seletor: `model_picker.favorites` e `hidden_models`.
- **Formato aceito pelo CLI e pelas tools**: `model-id` ou `provider/model-id`, com sufixo opcional `[effort=LEVEL]`. Níveis: `minimal`, `low`, `medium`, `high`, `xhigh`, `max`.
- **Parâmetros do request** (detalhe em M3 §9):
  - `max_tokens` = máximo de saída do catálogo, ou um override menor;
  - thinking/effort pela seleção da thread (`thinking_request_settings`; adaptativo, budget ou nível);
  - marcadores de cache de prompt;
  - betas Anthropic presentes no binário: `fast-mode-2026-02-01`, `compact-2026-01-12`, `thinking-binding-controls-2026-08-01`.
- **Provider custom**: a pessoa declara janela, máximo de saída e opções de thinking ("The first option is the default").

**Evidência.**
- `str@0x9fcf89e` (`default_model`, `default_fast_model`, `recommended_models`).
- `_misc/default_model_04f0928c.c`; `_misc/default_model_id_for_role_04f05e80.c`; `_misc/summary_model_03567f30.c`.
- `cli-sub-help.txt` (`--model`); `str@0x9fd5be3` (níveis); `str@0xb395d26` (betas); `str@0xa909c3a` (`model_preferences`); `str@…321988` (campos do custom provider).

**Certeza.** Alta para o formato, o armazenamento e "default vem do catálogo remoto". Média para a regra de prioridade entre providers, que não foi decodificada.

---

## 10. Janela de contexto

**Comportamento.**
- **Compacta, não corta.** Há três caminhos:
  1. **Compactação nativa do provider** para `anthropic`, `openai` e `openai-subscribed` quando o modelo suporta: beta `compact-2026-01-12` e context management no Anthropic; compaction da Responses API na OpenAI.
  2. **Compactação por resumo (soft)** para os outros. O prompt é: "Summarize the conversation into standalone context for continuing the work in a fresh session…". O resumo fica limitado a 64 KiB (128.000 B num caso de subthread).
  3. **Compactação na troca de modelo**, ao mudar para um modelo com janela menor.
- Também dá para compactar à mão ("Compact the conversation so far."). A setting `default_compaction_method` escolhe o método.
- **Gatilho padrão** (`default_compact_at_tokens`), aplicado à janela útil (janela de contexto menos a saída máxima, quando o modelo conta a saída na janela):
  - ~75% da janela útil, arredondado para 10k tokens;
  - com piso de min(janela, 50k);
  - e no máximo a janela menos 10k.
  - Exemplos: janela útil de 200k compacta em 150k; de 1M, em 750k.
- **Por rodada** (`compact_at_tokens_for_round`): compacta dentro do turno quando a estimativa projetada de input chega ao gatilho, ou quando o request passa de 4 MiB.
- **Estimativa**: local, de ~len/4 (M3 §8); a contagem remota tem timeout de 20 s.
- Imagens acima do orçamento são substituídas por marcador (`elide_images_over_budget`).

**Evidência.**
- `_misc/default_compact_at_tokens_02e1a3f0.c` (constantes 0,75, 10000, 50000); `_misc/compact_at_tokens_for_round_02f4ce0c.c` (0x400000).
- `_misc/uses_native_compaction_02d07210.c` (provider ids lidos em `0x10b997ca8`, `0x10b997cc0`, `0x10b998d08`); `_misc/soft_compaction_maximum_bytes_0388edec.c`.
- `str@0xa018bbd` (prompt de resumo); `str@0xa0181f5` / settings (`default_compaction_method`); símbolos `TurnRunner::{soft_compact_inside_turn, run_model_switch_compaction, run_manual_compaction}`.

**Certeza.** Alta para a fórmula e os providers nativos. Média para o gatilho por rodada: os nomes dos parâmetros foram inferidos.

---

## 11. Cancelamento e saída do processo

**Comportamento.**
- **Como cancelar**: botão Stop na GUI, `delta thread stop` de qualquer máquina (escreve no estado replicado), ou um envio novo, que interrompe.
- **Lado do modelo**: o sinal `watch` derruba o stream, sem abort no provider (M3 §6).
- **Tool rodando**:
  - recebe `on_cancel` e a saída de cancelamento é gravada;
  - o terminal em primeiro plano grava a saída visível com "Command was interrupted by the user", e o processo é liberado pelo drop do holder do PTY;
  - terminais em **background não são mortos**: seguem depois do turno, por desenho, e só param por `stop`, timeout ou ação da pessoa.
- **Ctrl-C** no `runner serve` encerra o serviço ("serve turns until interrupted") e remove o registro, a menos que ele esteja salvo em Settings. Um turno que ficou sem dono pode ser retomado por outro host (`resume_abandoned_turn`, `claim_abandoned_generation`).
- **Fim de processo no meio do turno**: na próxima abertura, a thread aparece como interrompida e é retomada ou cancelada (§6).
- **Headless**: não achei código de saída por desfecho. O desfecho vai no `outcome` do `RunSummary`.

**Evidência.**
- `_misc/cancel_turn_02cff8a0.c`; `_misc/complete_cancelled_tools_02f4bb58.c`; `_misc/on_cancel_041351d4.c`.
- `str@0xa08cb3b`, `0xa08eb57` (background sobrevive ao turno); `tools::terminal::ProcessResourceHolder` ("dropped before reap completed").
- `str@0x91dba1b`; símbolos `runner::{resume_abandoned_turn, TurnLease::revocation}`; `cli-sub-help.txt` (`thread stop`).

**Certeza.** Alta para a saída de cancelamento e o background sobreviver. Média para a morte do processo em primeiro plano. Baixa para o comportamento do runner com turno em andamento no Ctrl-C.

---

## Diferenças relevantes para um CLI local (sem nuvem nem conta)

1. Na referência, quem roda turno pelo terminal é o `delta-app run`, e ele exige conta, organização e publicação na nuvem. O `trama run` precisa do mesmo fluxo (clonar ou anexar, preparar, um turno, resumo JSON) sem nada disso.
2. Não há catálogo remoto: o modelo default por provider e os limites (janela, saída) têm de vir de uma tabela local ou de flag.
3. `web_search` e as tools MCP dependem de serviços da conta. Num CLI local, ficam fora ou exigem chave própria.
4. Sem UI e sem aprovação: a referência também não aprova tool nativa. Decidir se o `trama run` aceita isso, com sandbox opcional e prompt cauteloso, ou se introduz regras.
5. O estado da referência é um CRDT replicado com dono, por causa do multi-máquina. No Trama local, uma coluna de status com transições atômicas no SQLite basta.
6. Os deltas vão para o documento a cada chunk. No SQLite do Trama, decidir a granularidade: por chunk, ou em lote com flush no fim do bloco.
7. A entrada de agentes só entra depois do turno e o envio do usuário interrompe. A fila do Trama precisa de uma política explícita de quando ler: entre rodadas ou só no fim.
8. O system prompt da referência fala de multiplayer, worktrees virtuais, comentários e menções. Para um CLI local basta a base, o modelo, a lista de diretórios, as skills e as regras (mesma lista de 9 arquivos e regras pessoais em `~/.config/<app>`).
9. O streaming no terminal não existe na referência, porque o headless só loga e imprime o resumo no fim. Para o `trama run`, imprimir os deltas é decisão nova.
10. O título usa o modelo da thread, em paralelo com o envio. Num CLI, isso custa um request a mais por turno; decidir se é opcional.
