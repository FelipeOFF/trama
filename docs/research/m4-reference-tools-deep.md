# M4 — Referência: permissões, sandbox e ciclo de vida das tools (aprofundamento)

Data: 2026-11-18

Escopo: o que o binário em `~/Projects/delta/` faz, só como referência de comportamento (ADR 0001). Nada aqui transcreve código. Complementa `docs/research/m4-reference-runtime.md` §2, §3, §4, §6 e §11, e `m3-reference-llm.md` §1 e §5.

Convenções (as mesmas do documento do M4):

- Evidência relativa a `~/Projects/delta/decompiled/`, no formato `arquivo — símbolo`. Os crates aparecem como `trama_*` no corpus e `delta_*` no binário.
- `str@0x…` é offset no `delta-app` (`offset = addr − 0x100000000`). Li strings e constantes direto do binário, só leitura.
- O corpo de `TurnRunner::run_rounds::{closure#0}` continua sem decompilação. O que digo sobre ele sai das closures internas, da drop glue dos tipos, das strings e da telemetria. Sinalizo isso caso a caso.
- O `jg` devolveu "0 relevant files" (orçamento estourado) no corpus inteiro. A busca saiu do índice de nomes do scratchpad, de `rg` nos arquivos decompilados, do grafo e de leituras pontuais do binário.

---

## A. Permissões e sandbox

### A1. Aprovação nas tools nativas

**Comportamento.**
- **Confirmado: nenhuma tool nativa pede aprovação.** Isso vale para `terminal`, `edit_file`, `apply_patch` e `fetch`. Não há diálogo, nem lista de comandos perigosos, nem regra por caminho ou por comando.
  - O terminal só recusa erros de forma da requisição: comando vazio, `home` junto com `worktree`, `stop` sem `session_id`, `session_id` junto com outros campos, `list` com outros campos.
  - Comandos como `rm -rf` ou `git push --force` não passam por nenhuma checagem. O único freio é o texto do system prompt ("Get explicit confirmation before anything irreversible or outside the workspace: deleting files outside the Delta worktrees, force-pushes, history rewrites on shared branches, publishing packages…"). Esse freio depende do modelo obedecer, não do código.
  - Caminho fora do worktree no terminal: sem recusa. Com o sandbox desligado (o padrão, ver A2), o terminal escreve em qualquer lugar.
- **Única aprovação real: ACP.** `AllowOnce`/`AllowAlways`/`RejectOnce`/`RejectAlways` são só do ACP (M3b §3). O status de thread "Needs approval" é esse fluxo.
- **Aprovação de host de rede: existe no crate de sandbox do Zed, mas a referência não chega nela.** O proxy do sandbox responde "Request blocked by the Zed sandbox network policy… To proceed, ask the user to approve the host on the next terminal call." Esse caminho só roda no modo allowlist de rede, e a política do terminal da referência deixa a rede livre (A2).
- **`direnv_permission` não é aprovação do usuário. O app aprova o `.envrc` sozinho.** Ao preparar o shell, o app roda `direnv status --json` e confere que o `foundRC` é o do worktree. Depois age conforme o estado:
  - `.envrc` ainda não permitido: o app roda `direnv allow <arquivo>` sem perguntar a ninguém;
  - `.envrc` negado: o app respeita;
  - `.envrc` permitido: o app usa `direnv exec`.

  Ou seja, o app pula a confirmação de confiança do próprio direnv para arquivos que ainda não foram permitidos.

**Evidência.**
- `_misc/fmt_0442a280.c` — `TerminalRequestError` Display (as cinco mensagens de validação e uma variante livre).
- `str@0x9ffa39a`, `0x9ffa41a` ("Acting on users' machines"). Busquei `rm -rf`, `force-push`, `dangerous`, `destructive`, `requires approval`, `Always allow`, `Deny` e `confirm` nas strings. Só achei prompt, scripts internos de instalação e UI do ACP.
- `str@0xa0ba851`, `0xa0ba8ef` (mensagem de bloqueio do proxy); `str@0xb69e1fc` ("is not in this conversation's network allowlist").
- `_misc/_closure_0__00ad5b90.c` — `shell_warmer::spawn_shell_command_for_shell::{closure#1}`: estado do `direnv status`, `Command::new(direnv).arg("allow").arg(path)` (`str@0x997cfad` = `allow`), `direnv_exec_command`. Strings `str@0x997ce63` ("starting direnv allow"), `str@0xb63f29e`, `0xb63f303` ("direnv allow failed:"); `str@0xa08b8ba` ("failed to prepare direnv:") na região do `tools::terminal`.

**Certeza.** Alta para "sem aprovação" e "sem lista de comandos". Média para o `direnv allow` automático: li o desvio por estado, mas o mapeamento 0/1/2 → allowed/not allowed/denied vem do formato do direnv. Média para o mesmo fluxo valer no terminal do agente: a string está na região do `tools::terminal`, mas a closure lida é a do shell warmer.

### A2. Sandbox do terminal

**Nome e valor padrão.**
- **A setting é `sandbox.enabled`.** O struct é `SandboxSettings { enabled: bool }`. Na UI ela aparece como "Terminal Sandbox" (`thread.terminal-sandbox`, id `terminal-sandbox-enabled`, ação `toggle-terminal-sandbox`), com o texto "Run agent terminal commands inside an OS sandbox that limits where they can write. Applies to every Mac signed in to this account."
- **São dois portões.** `feature_flags::terminal_sandbox_enabled(cx)` só devolve verdadeiro se:
  1. a feature flag `terminal_sandbox` estiver ligada nas flags vindas do servidor, com fallback para `DEFAULT_FEATURE_FLAGS`;
  2. **e** `sandbox.enabled` estiver ligado nas settings.
- **Padrão: desligado.**
  - `DEFAULT_FEATURE_FLAGS` tem 0x30 bytes, todos zero, então a flag começa desligada.
  - No caminho de fallback do `decode_settings`, o byte de `sandbox.enabled` é gravado como 0.
  - Sem a flag do servidor, o sandbox não liga, mesmo com a setting marcada.

**Abrangência.**
- **Só o terminal.**
  - `describe_terminal_sandbox` acrescenta o bloco "## Sandbox" apenas à definição da tool `terminal`, e só quando o portão está aberto. Ela é chamada em `prepare_turn`.
  - O empacotamento do comando (`tools::terminal::sandbox::sandbox_command`) existe só no crate do terminal.
  - `fetch` roda no cliente HTTP do app e as edições rodam no worktree virtual (A3). Nenhum dos dois passa pelo sandbox.
- **Sem opção por thread nem por perfil.** É uma setting da conta. Cloud Runner é outro isolamento (uma VM inteira) e tem outro texto de prompt ("This is your isolated sandbox…").

**Perfil no macOS (seatbelt).** O perfil base tem 0xee4 bytes e o app acrescenta trechos:
- **Base:**
  - `deny default`;
  - leitura liberada no filesystem inteiro (`file-read*`);
  - `process-exec*`, `process-fork`, `signal`, `sysctl-read`;
  - `mach-lookup` só por allowlist: opendirectoryd/DirectoryService, `bsd.dirhelper`, cfprefsd, logd/diagnosticd/notification_center, analyticsd, PowerManagement, `dt.automationmode`. Fica de fora, de propósito, LaunchServices/launchd (o comentário diz que `open -a Terminal` seria uma fuga), além do pasteboard e do áudio;
  - PTY: `/dev/ptmx`, `/dev/ttysN` e ioctl nos ttys;
  - escrita em `/dev/null`, `/dev/zero`, `/dev/tty`, `/dev/std*` e `/dev/fd`.
- **Escrita.** Pode ser irrestrita (`(allow file-write*)`) ou uma lista de `subpath`, seguida de `deny file-write*` nos caminhos protegidos e de uma regex de "nomes protegidos". O terminal usa a lista. Ela é montada em `sandbox_policy`:
  1. os worktrees, com caminho absoluto obrigatório e canonicalizado (folha ausente é aceita);
  2. dois caminhos opcionais, temp e scratch do turno (o prompt diz "temporary and scratch directories");
  3. com HOME conhecido: `Library/Caches`, `.cache`, `.cargo/registry`, `.cargo/git`, `.npm`, `Library/pnpm/store`, `.yarn/berry/cache`, `.bun/install/cache`, `go/pkg/mod`, `.gradle/caches`, `.m2/repository`;
  4. o diretório git real de cada worktree, resolvido por `.git` → `gitdir:` e por `commondir`, para que `git commit` funcione.
- **Protegidos (só leitura) dentro do git:**
  - `config`, `config.worktree`, `hooks`, `info/attributes`;
  - os `config` de submódulos em `modules/…` (`submodule_git_configs`);
  - os configs globais do git (`global_git_config_paths`).

  Se um caminho gravável cobrir um protegido, o resultado é o erro "writable sandbox path … overlaps protected path …".
- **Rede.** O crate tem três modos:
  1. livre: `(allow network*)` mais os serviços Mach de DNS/TLS (configd, DNSConfiguration, networkd, SecurityServer, trustd, ocspd);
  2. só o proxy local: `network-outbound` para `localhost:<porta>`. O proxy em processo aplica a allowlist por conversa, recusa IP literal e hosts que resolvem só para loopback/privado/link-local, e responde 511;
  3. sem rede.

  **A referência usa o modo 1.** A política montada grava o discriminante "irrestrito" no campo de rede, e `Sandbox::new`/`wrap_macos` traduzem esse valor para `(allow network*)`. O texto do prompt confirma: "Commands can read files and use the network". O proxy e as variáveis `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` só entram no modo 2.
- **Sockets Unix:** só os herdados e listados podem receber `connect`. A política do terminal passa a lista vazia (baixa certeza sobre o conteúdo).

**Linux (bwrap): correção do M4 §4.** O binário de macOS só tem `Sandbox::wrap_macos` e `macos_seatbelt::*`. Não há implementação `bwrap` compilada. O bwrap aparece só nas variantes de erro do crate do Zed: `BwrapNotFound` ("no usable `bwrap` binary was found on PATH"), `BwrapSetuidRejected` ("the only available `bwrap` is setuid-root, which Zed refuses to run"), `SandboxProbeFailed`, `BridgeExecutableUnavailable`, `WslUnavailable` e `UnsupportedPolicy`. O perfil Linux não pode ser lido deste binário. O texto da setting fala só de Mac.

**Plataforma sem sandbox.** `SandboxError::UnsupportedPlatform` ("sandboxing is not supported on this platform"). O terminal **falha fechado**: "could not set up the terminal sandbox, so the command did not run". Se algum worktree não pôde ser preparado, o comando roda e recebe o aviso "This command could not write to the worktrees above, because they could not be prepared… not because of the sandbox's rules" (`unwritable_worktrees_notice`).

**Evidência.**
- `_misc/terminal_sandbox_enabled_04ee5868.c` (os dois portões); `DEFAULT_FEATURE_FLAGS` em `0x10a4ad3c0` (nm), com 0x30 bytes zero; `_misc/decode_settings_0603fedc.c:365`.
- Serialização de `SandboxSettings` com o único campo `enabled`: `__mut_serde_json/.../PrettyFormatter___060a5d88.c`. Strings: `str@0x9d52f0c`, `str@0xa908a0c` (chave `sandbox`), `str@0x9591100` ("Terminal Sandbox [agent-spawned]").
- `_misc/describe_terminal_sandbox_0412d5b8.c` (anexa 400 B de `str@0xa08cc41` à tool `terminal`); `_misc/prepare_turn_02c5de2c.c:174`.
- `_misc/sandbox_policy_0447a620.c` (caches em `str@0xa0b458f…0xa0b4609`; protegidos git em `str@0xa0b4331…0xa0b4355`; `.git`, `gitdir:`, `commondir`; fim da função grava rede = irrestrito); `_misc/submodule_git_configs_0447b3d4.c`; `_tools/terminal/sandbox/sandbox_command/_closure_0_/_closure_1___0443dbc0.c` (configs globais).
- `_misc/_closure_3__0444ad70.c` — `sandbox_command::{closure#0}::{closure#3}`: `sandbox_policy` → `Sandbox::new` → `wrap_macos`, erro vira `SandboxError`.
- `_misc/new_0452ba9c.c` (`Sandbox::new`, leitura do enum de rede); `_misc/wrap_macos_0452abc8.c` (proxy só no modo allowlist, variáveis de proxy); `_misc/wrap_invocation_045279c8.c` (montagem do perfil: base em `str@0xa0b8cf1`, ramo irrestrito × lista, três modos de rede, sockets Unix).
- Perfil e comentários: `str@0xa0b8cfe…0xa0ba2a6`; fragmentos `str@0xb69d107…0xb69d359`; proxy `str@0xb69dfd8`, `0xb69e1fc`, `0xb69e239`, `0xb69e285`.
- Erros de plataforma: `str@0xa0ba386`; nomes das variantes no bloco `str@0xa08f3da`; `str@0xa08c868` (falha fechada); `str@0xa0b4628` (aviso de worktree).

**Certeza.**
- Alta: os dois portões, a flag desligada por padrão, "só terminal", a montagem do perfil, os caminhos graváveis e protegidos, e a rede livre.
- Média: o padrão de `sandbox.enabled` (offset lido num ramo de fallback).
- Média: a falha fechada (string encontrada, caminho de código não decompilado).
- Alta: "sem bwrap compilado no macOS".

### A3. Limites das tools de edição e do fetch

**Comportamento.**
- **Escrita fora do worktree: impossível pelas tools de edição.** Elas operam no worktree virtual replicado (tramadb), com caminho relativo ao worktree. O texto da tool diz: "files outside every Delta worktree (`/tmp`, `$HOME`, ...) are out of reach here, so read those with the terminal instead." Na resolução de caminho (`tramadb::worktree::PathError`), o app recusa:
  - "symlink … target … escapes the worktree";
  - "too many levels of symbolic links";
  - "invalid path component … after …";
  - "is a file, not a directory" e "is a directory, not a file";
  - "no such file".
- **`.git` e `.jj`: recusados.** `ensure_not_vcs_metadata` rejeita qualquer componente igual a `.git` ou `.jj`, sem diferenciar maiúsculas. A mensagem é "cannot create …: version-control metadata can't be edited through the worktree". Vale para criar arquivo, criar diretório (simples e recursivo) e renomear. O próprio `.git` não faz parte da árvore virtual.
- **Arquivos ignorados pelo git: nenhuma recusa encontrada.** Há um limite estrutural: um diretório só em disco, sem nenhum arquivo rastreado pelo Git ou pelo Delta, não é copiado para o worktree replicado (`<skipped-untracked-directory path="…"/>`). Sobre arquivo ignorado avulso dentro de diretório rastreado, não achei regra. Procurei `gitignore`, `ignored file|path` e `untracked` nas regiões de tools.
- **Segredos: nada é recusado, mas o app redige.** `redaction::SecretSet` mascara valores conhecidos:
  - no texto do agente (`redact_chunk`);
  - na saída do terminal (`redact_terminal_from_update`);
  - nas saídas de tool (`redact_secrets_from`, closure #50 de `run_rounds`).

  As fontes são arquivos de credencial globais (AWS, Claude, Codex, Docker, Gemini, Fly, Firebase, mkcert e outros, em `global_secrets::*`), um watcher de segredos do checkout (`checkout_secrets::watch_checkout_secrets`) e padrões conhecidos. `Thread::unredact_values` existe para devolver os valores quando necessário. Ler um `.env` não é bloqueado.
- **Terminal × edição.** Com o sandbox desligado (padrão), o terminal escreve em qualquer caminho. O cercado de caminho existe só para as tools de arquivo.
- **`fetch`: sem proteção contra SSRF.**
  - O fluxo encontrado: espera o input completo, recusa URL vazia, aceita `http://` e `https://` como vierem e acrescenta `https://` quando não há esquema;
  - faz o GET com User-Agent de navegador (Chrome/macOS) e segue redirects;
  - num 403 com `cf-mitigated: challenge`, tenta de novo com outro User-Agent;
  - recusa corpo acima de 512 KiB e exige `Content-Type`.
  - Não achei checagem de IP privado, loopback ou link-local, nem allowlist. Ele roda no processo do app, fora do sandbox. A proteção anti-SSRF que existe (no proxy do Zed) vale só para o terminal no modo allowlist, que a referência não usa.

**Evidência.**
- `str@0xa0b2240` (path do `read_file`); `_misc/fmt_082ae378.c` — `tramadb::worktree::PathError` Display, mensagens em `str@0xb7595df…`.
- `_misc/ensure_not_vcs_metadata_082a5c74.c`; mensagem em `str@0xb7599f4`. Callers no grafo: `create_text_file_as_actor`, `create_dir_as_actor`, `create_dir_all_as_actor` e `rename_as_actor`.
- `str@0x9ffc435`, `str@0xb676e56` (`skipped-untracked-directory`).
- Símbolos `redaction::SecretSet::{redact_chunk, redact_terminal_from_update, redact_secrets_from, unredact}`, `redaction::global_secrets::*`, `redaction::checkout_secrets::*`; `str@0xb3ab188`, `0xb3ac08f` (lista de arquivos de credencial).
- `_misc/_closure_0__043fd0fc.c` — `FetchTool::run::{closure#2}` (input completo, URL vazia, prefixo `https://` em `str@0xb65d114`); `_misc/_closure_2__04406a2c.c` (User-Agent, `cf-mitigated`, "missing Content-Type header", limite de tamanho); `_misc/_closure_0__04413e3c.c` — `fetch::send_get` (`follow_redirects`); `str@0xa0b20e5` (512 KiB).

**Certeza.**
- Alta: worktree relativo, symlink de fuga recusado, `.git`/`.jj` recusados ao criar ou renomear.
- Média: editar arquivo já existente dentro de `.git` (deduzido da árvore virtual).
- Média: "nada de ignorados", por ausência.
- Alta: o fetch sem anti-SSRF no caminho decompilado. Não descarto uma política no cliente HTTP do app, que não inspecionei.

### A4. Outros limites de execução do terminal

**Comportamento.**
- **Timeout por chamada.** `timeout_ms` é opcional; omitido ou 0, vale só o limite global.
- **Timeout global.** A setting é `portable.maximum_terminal_timeout_ms`, do tipo `Option<NonZeroU32>`, descrita como "Maximum runtime for each terminal or PowerShell tool invocation, locally and on Cloud Runners. Agents may request a shorter timeout. Zero means no global limit."
  - **Padrão: sem limite** (`None`). O `example-settings.json` nem tem a chave.
  - O global corta os comandos em primeiro plano; o `timeout_ms` da chamada só pode encurtar.
  - Background não obedece ao global, só ao `timeout_ms`. No Cloud Runner, background tem teto de 1 h.
  - Ao estourar: "Command timed out after N ms and was forcibly killed. Cleanup may not have run, so locks, temporary files, or partial changes from this command may remain…".
- **Shell:** `/bin/sh -c <command>` (Git Bash no Windows), um PTY novo por chamada. O PTY é interativo: um comando que espera input trava até Ctrl+C ou timeout.
- **Diretório de trabalho:**
  - por padrão, o primeiro worktree;
  - `worktree` (UUID) escolhe outro; `home` usa o HOME, e os dois se excluem;
  - sem worktree, usa o HOME;
  - `worktree` vazio conta como omitido, com aviso;
  - `CDPATH` inclui os diretórios pai dos worktrees montados.
- **Ambiente:**
  - adicionadas: `DELTA_SCRATCH_DIR` (por turno, apagado no fim), `DELTA_CURRENT_THREAD_ID` e `DELTA_CLI_INTEGRATION=delta_agent`;
  - pager desligado (`GIT_PAGER`; o prompt diz "Pagers are already disabled");
  - mais o ambiente do `.envrc` via direnv (A1);
  - **remoção ou limpeza de variáveis: não encontrada.** Procurei `env_clear` e `env_remove` nos símbolos do terminal e listas de variáveis perto do código da tool. A lista em `str@0xb3ae8db` (PATH, HOME, SHELL, TERM, …) fica junto do código de detecção de segredos, não do spawn.

**Evidência.**
- `str@0xa08e04b…0xa08e287` e `0xa08ea5f` (descrição da tool); `str@0xa49796a` (setting); `_core/option/Option_core_663bb9e1522ba5ef_/num/nonzero/NonZero_u32____0603ee68.c` (tipo do campo); `str@0xa08cb5f` (mensagem de timeout).
- `_misc/posix_shell_invocation_0412ce64.c` (`/bin/sh`, `-c`); `_misc/join_cdpath_0412bad8.c`; `str@0xa08cb00` (aviso do worktree vazio).
- `str@0xa08b877`, `0xa08b882` (`GIT_PAGER`, `DELTA_CLI_INTEGRATION`, `delta_agent`, `DELTA_CURRENT_THREAD_ID`); `str@0xa08cfef` (`DELTA_SCRATCH_DIR`); `_misc/add_scratch_environment_entry_0412d684.c`.

**Certeza.** Alta para shell, cwd, `timeout_ms` e o tipo da setting. Média para o padrão "sem limite global". Média para a lista de variáveis: são strings, sem o spawn decompilado.

---

## B. Quando as tools começam e o que acontece no retry

### B1. A tool começa durante o stream?

**Comportamento.**
- **A tarefa de cada tool nasce durante o stream, no começo do bloco `tool_use`.** O laço guarda um `HashMap<tool_use id, ActiveTool>`. Cada `ActiveTool` tem:
  - o canal de input da tool (`UnboundedSender<Result<AnyToolInput>>`);
  - o buffer JSON com `IncrementalJsonFixer`;
  - a `Task` já disparada que roda a tool.

  Cada `input_json_delta` vai para o `ActiveTool` do id (closure #23), e o parse final roda numa task de JSON à parte (`json_task`, `FinalizedToolJson`). O input tem dois tipos: `Text` (patch livre) e `Json`.
- **Mas toda tool espera o input completo antes de agir.** As tarefas de `read_file`, `list_directory`, `read_tool_output`, `fetch`, `web_search`, `delta_thread`, `delta_settings`, `skill`, notas e `send_agent_message` leem o canal até o input final. Se o canal fecha antes, a tarefa falha com "Stream ended without complete input".
- **A tool age assim que o input dela fecha, o que pode ser antes do `message_stop`.** Por exemplo: o primeiro de vários `tool_use`, ou texto que continua depois do bloco. A telemetria confirma o desenho: por tool, `input_stream_duration_us` e `post_input_observed_duration_us`; por rodada, `tool_output_wait_after_stop_us` e `maximum_active_tool_count`.
- **Por tipo de tool:**
  - **Edição** (`edit_file`, `apply_patch`): só aplica com o input completo. Input incompleto dá "edit_file input ended before it was complete" e "No edits were made."
  - **Terminal**: recebe o input parcial para **mostrar** o comando enquanto chega ("streamed terminal command changed its previously emitted prefix", "Terminal input streaming was canceled"). A execução precisa do comando inteiro, porque roda `/bin/sh -c <command>` com o comando como argumento. Então o processo só começa depois que o input fecha.
  - **O streaming de input depende do modelo e da tool.** A definição tem `use_input_streaming`, que no Anthropic vira `eager_input_streaming`. O catálogo tem `supports_streaming_tools` e `supports_parallel_tool_calls`. Sem streaming de input, o JSON chega inteiro no `content_block_stop`, que ainda vem antes do `message_stop`.
- **Depois do `Stop`**, as tools que restam no mapa viram um `FuturesUnordered` (closure #48 sobre `active_tools.into_values()`). O laço espera todas as saídas e só então abre a rodada seguinte.

**Evidência.**
- `_core/option/Option_trama_runner_cce9064366e077ae_/turn/ActiveTool___02c6ce28.c` (drop glue do `ActiveTool`: canal de `AnyToolInput`, `Task<ToolOutputSource>` e o receiver de rendezvous).
- `_misc/_closure_23__02cb3644.c` (delta de input → `ActiveTool` → `IncrementalJsonFixer`; "Tool input kind mismatch").
- `.../run_rounds/_closure_0_/_closure_48____02f26128.c` (`FuturesUnordered` a partir de `IntoValues<Arc<str>, ActiveTool>`).
- `_misc/json_task_02f4f3d4.c`; `_misc/fmt_017f77d8.c` (`ToolInputKind`: `Text`/`Json`).
- Tarefas que exigem input completo, todas referenciando "Stream ended without complete input" (`str@0xa08bbf6`, `0xa095220`, `0xa0af7dd`, `0xa0b5001`): `_misc/_closure_0__043fd0fc.c` (fetch), `_closure_0__043fad80.c` (list_directory), `_i32__043d2110.c` (read_file), `_closure_0__043fc64c.c` (read_tool_output), `_closure_0__042679d4.c` (web_search), `_closure_0__043fa174.c` (thread), `_i32__044861a4.c` (settings), `_closure_0__04268398.c` (skill), `_closure_0__04261520.c`/`04263e5c.c`/`042658fc.c` (notas), `_closure_0__040fb40c.c` (send_agent_message).
- `str@0xa0aa97e`, `0xa0aaa28` (edit_file); `str@0xa08bc95`, `0xa08bcba` (terminal).
- `str@0x998b867` (`use_input_streaming`), `str@0x9fd5be3` (`eager_input_streaming`), `str@0x9fcf98f` (flags do catálogo); `str@0xa0188a4`, `0xa018bbd` (telemetria).

**Certeza.**
- Alta: tarefa criada durante o stream, espera do input completo e edição só com input completo.
- Média-alta: o terminal executa só depois do input completo. É inferência pelo `/bin/sh -c`; o `process_streaming_input` não foi decompilado.
- Alta: espera das saídas depois do `Stop`.

### B2. Stream que falha no meio e request refeito

**Comportamento.**
- **O retry roda o turno de novo, com um request novo montado do transcript gravado.** A falha sobe até `finish_turn`, que segue um de dois caminhos:
  - se o turno ainda é dono da geração: `retry_turn` → `mark_*_generation_awaiting_retry` (grava `retry_at`) → `arm_retry_timer`, e depois o turno roda com `attempt + 1` (M3 §1 e §5);
  - se o turno perdeu a posse: `cancel_turn`.

  Um stream que termina sem evento de parada também vira retry: "model stream ended without a stop event; scheduling a reconnecting retry".
- **Tool ainda ativa quando a rodada aborta: cancelada pelo drop, não aguardada.**
  - `record_aborted_agent_tools` percorre o mapa de `ActiveTool` e emite, para cada uma, "Agent Tool Call Completed" com desfecho `aborted`.
  - O `ActiveTool` é dono da `Task`, e o drop de uma `Task` cancela a tarefa no próximo ponto de espera.
  - Não achei espera por essas tools nem `complete_cancelled_tools` no caminho de retry: esta última só aparece em `cancel_turn` e `cancel_own_turn_state`.
  - Num terminal em primeiro plano, o drop libera o holder do PTY (há o aviso "process resource holder was dropped before reap completed"). O que o comando já fez fica feito.
- **Tool que já terminou: a saída fica no transcript.** Cada tool call tem região reservada no transcript desde o início (`reserve_tool_call_region`), e a saída é gravada nela (`capture_tool_output`, `set_tool_call_output`).
- **A tentativa nova herda o que ficou no transcript.**
  - O retry automático não descarta nada: no caminho de `finish_turn` até o timer não há `discard_interrupted_round`, `delete_range` nem `complete_*`.
  - `ResponseWriter::abandon` só fecha o item aberto, descarta o buffer pendente de redação e encerra o thinking em streaming. Não apaga o que já foi escrito. Não existe método de reset no `ResponseWriter`.
  - Ao montar o request, uma tool call sem saída vira `tool_result` com o texto **"Tool call did not complete."**.
  - Então a tentativa nova recebe o `tool_use` anterior com o resultado real (se terminou) ou com "did not complete" (se foi abortada), mais o texto parcial que já tinha sido gravado.
- **Rollback e checkpoint existem, mas não no retry automático.**
  - O estado da geração guarda `GenerationProgress { insert_anchor, round_start, attempt }`. `mark_own_generation_round` grava `round_start` a cada rodada (`record_execution_progress`). `checkpoint_generation_progress` grava a âncora de inserção; também é chamado na compactação dentro do turno.
  - `discard_interrupted_round` resolve três âncoras, remove compactações inacabadas, completa as tool calls interrompidas e apaga um intervalo do transcript (a rodada parcial). Ele só é chamado na retomada de turno interrompido ou abandonado (`park_interrupted_turn_for_resume`, `claim_abandoned_generation`), ou seja, quando o app fechou ou o runner largou o turno.
  - Nesse caminho, e em `end_unrecoverable_turn`, a tool interrompida recebe a saída "Tool execution was interrupted. Its outcome is unknown and its effects were not undone. Check the current state before continuing or retrying.\n\nPartial output: …".

**Evidência.**
- `_misc/finish_turn_02cfffc8.c:1102-1180` (`own_generation_attempt` → `cancel_turn` ou `retry_turn`), `:1368-1450` (`mark_runner_generation_awaiting_retry`, `arm_retry_timer`); `_misc/retry_turn_02f48ccc.c`; `str@0x9ff5a9e` (retry por stream sem fim).
- `_misc/record_aborted_agent_tools_02f4cc8c.c` (+ `_trama_runner/turn/record_aborted_agent_tools/_closure_0___02c48cf4.c`); desfechos `success/failure/aborted` em `str@0xa018bbd`.
- Drop glue do `ActiveTool` (cancelamento e detach da task).
- Grafo: os callers de `complete_cancelled_tools` são só `cancel_turn` e `cancel_own_turn_state`.
- `_misc/abandon_02fb24a8.c`, `_misc/finish_02fb2258.c`, `_misc/interrupt_02fb2890.c` (`ResponseWriter`); `_misc/reserve_tool_call_02fab90c.c`; `_misc/_closure_45__02cb3634.c` (`capture_tool_output`).
- `_misc/message_content_from_thread_content_04771e4c.c:1008-1024`; texto em `str@0xa0dc32c` e `0xb38580e`.
- Campos `insert_anchor`/`round_start`/`attempt`/`retry_at` em `str@0xb721cb6`. `_misc/checkpoint_generation_progress_06fbb9f8.c`. `_misc/discard_interrupted_round_06fbaf5c.c:98-128`.
- Grafo: os callers de `discard_interrupted_round` são só `park_interrupted_turn_for_resume` e `claim_abandoned_generation`. `complete_interrupted_tool_calls` é chamado por `end_unrecoverable_turn`.
- `_misc/complete_interrupted_tool_calls_for_actor_06fbcba8.c`; texto em `str@0xb38d081`.

**Certeza.**
- Média: "cancelada pelo drop, não aguardada". O corpo de `run_rounds` não foi decompilado; isso sai da posse da `Task`, da telemetria `aborted` e da ausência de espera no caminho de retry.
- Média: "o retry herda o parcial e vê 'Tool call did not complete.'". A projeção está provada; a ausência de descarte no retry é por busca.
- Alta: o rollback só existe na retomada.

### B3. Proteção contra efeito duplicado

**Comportamento.**
- **Não encontrado:**
  - idempotência por `tool_use` id;
  - deduplicação de tool já executada;
  - marca de "rodada que não pode ser refeita".

  Procurei `idempot`, `already ran|executed|applied`, `dedup`, `replay` e `tool_call_id … seen`. Só achei replay de histórico do tramadb.
- **O que reduz o risco na prática:**
  1. Nenhuma tool age com input parcial (B1). Um stream cortado no meio de um `tool_use` não dispara a ação.
  2. O retry não reexecuta tool que já terminou, porque o request novo sai do transcript, onde a saída dela está. Quem decide repetir é o modelo.
  3. Tool cortada fica marcada no request: "Tool call did not complete." no retry automático, ou "outcome is unknown… effects were not undone. Check the current state…" na retomada. A instrução ao modelo é conferir o estado antes de repetir.
  4. Efeito colateral das próprias edições: `apply_patch` recusa conteúdo velho ("Stale content") e `edit_file` exige trecho único (`AmbiguousMatch`). Uma edição reaplicada tende a falhar em vez de duplicar. Isso não foi desenhado para o retry.
  5. O `RepeatedToolTracker` (3+2 rodadas) freia chamadas idênticas em sequência. Não é mecanismo de retry.
- **Risco que sobra:** um terminal que já tinha começado e foi cortado pelo drop pode ter feito parte do trabalho. O modelo recebe "did not complete" e pode rodar de novo.

**Certeza.** Média para a ausência de idempotência (busca). Alta para os textos. Média-baixa para o item 4 como proteção.

### B4. Concorrência e ordem dos resultados

**Comportamento.**
- **Limite de concorrência das tools numa rodada: não encontrado.**
  - Todas as tools ativas viram futures no mesmo `FuturesUnordered`, sem semáforo.
  - `maximum_active_tool_count` é só telemetria do pico.
  - Existem outros limites: `parallel_tool_calls` por modelo (catálogo e providers custom), subagentes com 4 por pai e 8 no total, e um máximo de terminais em background cujo valor não encontrei.
- **Ordem no request seguinte: a do `tool_use` no stream, não a de término.** O request é remontado do transcript, onde cada tool call recebe a região reservada quando aparece no stream, e a saída é gravada nessa região.

**Evidência.** `push_01c90b80.c` e o `from_iter` da closure #48; telemetria em `str@0xa0188a4`; `reserve_tool_call_region_02f4c884.c`; `PreparedAgentRequest::with_thread` (M4 §2). Busquei `too many tool`, `maximum … tool` e `concurrent tool`: só apareceram flags de `parallel_tool_calls`.

**Certeza.** Média para "sem limite" (busca). Média para a ordem (deduzida da reserva de região e do request montado do transcript).

---

## Correções ao `m4-reference-runtime.md`

- **§4 (sandbox):**
  - "bwrap no Linux" não se verifica neste binário: só há seatbelt, e o bwrap aparece em mensagens de erro do crate do Zed;
  - o sandbox depende de uma feature flag do servidor além da setting, e o padrão é desligado;
  - a rede fica livre por escolha da política, embora o crate suporte allowlist com proxy e bloqueio de endereço privado;
  - o terminal falha fechado quando o sandbox não sobe.
- **§4 (busca de permissão):** `direnv_permission` é o app rodando `direnv allow` sozinho, não um pedido ao usuário.
- **§2 (tools durante o stream):** a tarefa nasce no começo do `tool_use`, mas a ação espera o input completo. "Começa antes do `Stop`" vale por tool, assim que o input dela fecha.

---

## Resumo

- (A) A referência não pede aprovação para nenhuma tool nativa. O freio é o texto do prompt, mais as recusas estruturais das tools de arquivo: caminho relativo ao worktree, symlink de fuga, `.git`/`.jj`. O terminal e o `fetch` não têm lista de comandos, cercado de caminho nem anti-SSRF.
- (A) O sandbox vale só para o terminal e vem desligado: exige a feature flag `terminal_sandbox` do servidor e `sandbox.enabled`. Ligado no macOS, o seatbelt bloqueia escrita fora dos worktrees, do temp/scratch e dos caches de pacote, deixa o config e os hooks do git só leitura e deixa leitura e rede livres. Sem sandbox na plataforma, o comando não roda.
- (B) Toda tool nasce como tarefa no início do `tool_use` e age quando o input dela fecha, o que pode ser antes do `message_stop`. Edição e terminal só agem com o input completo.
- (B) Quando o stream falha e o turno é refeito, as tools ainda ativas são canceladas pelo drop da tarefa. Ninguém espera por elas e o único registro é a telemetria `aborted`. O que já tinha terminado fica no transcript.
- (B) A tentativa nova monta o request do transcript sem descartar a rodada parcial. O modelo vê o `tool_use` antigo com o resultado, ou com "Tool call did not complete." se a tool foi cortada.
- (B) Não há idempotência por `tool_use` id. O rollback da rodada (`discard_interrupted_round`, com "outcome is unknown… Check the current state") só existe na retomada depois que o app fechou.
