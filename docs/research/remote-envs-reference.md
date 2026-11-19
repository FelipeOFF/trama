# Ambientes remotos no app de referência

Data: 2026-11-18

Escopo: o que o binário em `~/Projects/delta/` faz quando o agente trabalha em outra máquina. Serve como referência de comportamento (ADR 0001) e não transcreve código. Complementa `docs/research/m4-reference-runtime.md` (§1 `runner serve`, §4 sandbox e prompt do Cloud Runner, §11 Ctrl-C e turno abandonado) e `m3-reference-auth-transports.md` (§1, credenciais de modelo no Cloud). O que já está nessas notas aparece aqui só como referência cruzada.

Convenções:

- Os símbolos estão como no corpus (`trama_remote`, `trama_runner`, `thread_view`). As strings estão como no binário (`delta_remote`, `delta-runner`, `DELTA_*`).
- `str@0x…` é o offset de arquivo do bloco de string que contém o texto citado, tirado de `strings -t x` sobre `/Applications/Delta.app/Contents/MacOS/delta-app` (só leitura). `cli@0x…` é o mesmo dump do binário `delta`.
- Os símbolos de função saíram dos nomes de arquivo em `decompiled/` e do grafo de chamadas (`.code-review-graph/graph.db`, só leitura, com igualdade exata).
- O `jg` respondeu "0 relevant files; discovery incomplete" (resource_limit) na raiz. Numa subárvore (`_trama_runner/runner`) trouxe só três closures, com localização e sem trecho. A busca foi feita com strings, nomes de arquivo e o grafo.
- Não rodei o app nem abri o banco real.

---

## 1. O que é um ambiente remoto

**Resposta.** A referência tem três lugares onde um turno pode rodar. A UI os chama de "Where Turns Run". Nenhum deles é SSH.

| Lugar | Rótulo na UI | O que é |
|---|---|---|
| Esta máquina | "Current Machine" / "Local Machine" | O app aberto, rodando o turno no checkout local. |
| Outra máquina da conta | o nome da máquina; "Other machine (Offline)" quando ela está desconectada | Outro desktop da mesma pessoa, registrado na conta como runner ("Local Machine Runner"). |
| Cloud Runner | "Cloud", "Cloud (Shared)" e os tamanhos Small, Medium e Large | Um sandbox na nuvem da Jamal, provisionado por thread, que roda um processo `delta-runner`. |

**Outra máquina da conta (Local Machine Runner).**
- Há dois jeitos de registrar a máquina. Na GUI, o toggle "Run Turns on This Machine" ("Allow your other desktops and web clients to send turns here while Delta is connected") vem com um campo "Machine Name" ("This name appears in the runner picker on your other devices"). No terminal, existe `delta runner serve [--name]`.
- O nome padrão é o hostname. Se o hostname não servir, o CLI pede `--name`. Nome inválido ou proibido dá erro (`invalid_runner_name`, "local machine runner registration forbidden for name"), e um runner pode ser renomeado ("Renamed runner … to …").
- O registro fica na conta, não na máquina. Nas settings sincronizadas existe `local_machine_runners`, um mapa de id → `LocalMachineRunnerSettings` com dois campos. Pelo `runner serve`, a máquina aparece online enquanto o comando roda e offline quando ele para. Para removê-la, a pessoa usa Settings em outro dispositivo.
- **Listagem.** A nuvem empurra a presença das máquinas pelo canal de settings do usuário. A mensagem `UserSettingsServerMessage::MachinePresence` leva uma lista de `LocalMachinePresence`, com `actor_id`, `name`, `online` e `disabled`.

**Cloud Runner.**
- É um sandbox E2B. O prompt manda não devolver "a raw E2B URL" e usar `delta-runner preview url <port>`. Também proíbe a porta de gerência `49983`. Existe "sandbox replacement".
- Há um Cloud Runner por thread e por pessoa: apagar a thread "deletes your Cloud Runner for it. A shared thread and other participants' Cloud Runners remain available". As threads filhas usam o Cloud Runner da mãe ("This thread shares its Cloud Runner with its parent. Size can't be changed here.").
- Tamanhos: Small (2 CPU / 4 GB), Medium (4 CPU / 8 GB) e Large (8 CPU / 16 GB). O enum `CloudRunnerSize` tem os valores `small`, `medium` e `large`.
- O produto vende o Cloud Runner assim: "Move a thread to the cloud and let the agent continue while your laptop is closed."
- O uso depende de plano e de organização: "Cloud Runners aren't available on your plan", "Select an organization to use Cloud Runners", "Outstanding invoices…".

**SSH.** Não existe ambiente SSH. Em todo o binário, "ssh" aparece só como transporte do Git: `ssh -G` para descobrir o host do remote, `SSH_ASKPASS` e a mensagem "could not authenticate with the remote. Check your Git credentials or SSH access". Nenhum crate de SSH aparece entre os 1.980 crates linkados (`rust-crates-all.txt`).

**Evidência.**
- `str@0x958fc1f` (toggle e "Machine Name"), `str@0xa0666d0` ("Local Machine", "Cloud", "Where Turns Run", "Change Where Turns Run"), `str@0xa053dee` ("Other machine (Offline)"), `str@0xa06624b` ("Small 2 CPU / 4GB RAM … Cloud (Shared) … Current Machine"), `str@0xa050680` ("8 CPU / 16GB RAM").
- `cli@0xa27663` (ajuda de `runner serve`: "The registration is saved to your account … online while this command runs, offline after it stops. Remove it from Settings on another device."). `cli@0xa223ab` ("could not use this machine's host name as a runner name; pass --name").
- `str@0xa90d1ac` (`LocalMachinePresence` com `actor_id`, `name`, `online` e `disabled`), `str@0xa90dbf8` (`UserSettingsServerMessage::MachinePresence`), `str@0xa90a065` e `str@0xa90a600` (`LocalMachineRunnerSettings with 2 elements`), `str@0xa9088ba` (lista de campos com `cloud_runner_size` e `local_machine_runners`).
- `str@0x95a91ab-0x95a94ca` (skill embutida `cloud-runner-preview`), `str@0x9ffc5b8` ("localCloud Runner." e "This is your isolated sandbox…").
- Símbolos `trama_app::app::runner_serve::{admit, execute, serve_until_failure, remove_registration}` e `trama_app::runner_settings::{LocalMachineSettingsPage, RunnerEnvironmentSettingsPage}`.

**Certeza.** Alta para os três lugares, os nomes e a listagem por presença. Alta para a ausência de SSH. Média para E2B como provedor do sandbox, porque a evidência é só o texto do prompt. Média para os dois campos de `LocalMachineRunnerSettings`; o provável é `enabled` e o nome.

---

## 2. Como a pessoa escolhe o ambiente

**Resposta.** A escolha é feita num seletor e vale por thread e por pessoa. Não há menção no prompt.

- **Seletor.** O `thread_view::runner_selector::RunnerSelector` fica na barra inferior do composer e no sheet mobile ("mobile-runner-trigger"). Ele tem três ações: `select_machine`, `select_cloud_size` e `select_runner`, que convergem em `select_host`. O seletor emite `ThreadRunnerSelectedEvent` para a telemetria e mostra o status de atividade do runner (`watch_runner_activity_status`).
- **Onde a escolha fica.** A thread replicada guarda `preferred_next_hosts`, um `Map<UserId, PreferredNextHost>`: cada participante escolhe onde rodam os turnos que ele envia. O enum tem uma variante `Host` (id 1) e uma `LocalMachineRunner` (id 2); a variante 0 provavelmente é a máquina atual. O comentário do system prompt confirma o efeito: "different turns of a thread may run on different participants' machines".
- **Default.** A setting `portable.cloud_runner_size` ("Preferred Runner Size: The size selected in the runner menu for new Cloud Runners") sincroniza entre dispositivos. Não achei default de host por workspace. O tamanho não muda numa thread filha.
- **Menção.** Não existe `#máquina` nem `@máquina`. O `MentionPicker` só tem slash commands, símbolos/arquivos, threads e usuários. `@` serve para pessoa (`[@](delta://user/<id>)`).
- **Despacho.** `ThreadView::dispatch_assistant_turn` escolhe entre `begin_remote_turn` (Cloud Runner) e `begin_local_machine_turn` (outra máquina); o resto roda no próprio app. `ThreadView::turn_runner` e `start_requested_turn_locally` leem `selected_runner`, `selected_machine_runner` e `selected_harness_capabilities`.
- **Restrições.** Agente ACP não vai para outra máquina ("forwarded turns require the Delta harness") nem para o Cloud Runner ("This thread's agent cannot run on a Cloud Runner"). Os clientes web e mobile podem não ter execução em outra máquina ("Other machine execution is unavailable in this client").
- **O agente sabe onde está.** Cada turno recebe um bloco `<execution-environment>` com "Execution environment: local" ou "…Cloud Runner.", e o bloco "supersedes earlier execution-environment notices". No Cloud Runner o prompt troca o texto de cautela por "This is your isolated sandbox…" (m4 §4).
- **Modelos por ambiente.** O seletor de modelo mostra fontes por lugar: "Cloud", "Other machine (offline)" e "Other Agents". A outra máquina manda o catálogo dela (`DiscoverLocalMachineModels` → `CompleteLocalMachineModelDiscovery`; "Couldn't send this machine's model catalog"), e o Cloud Runner responde a `DiscoverRunnerModels`.

**Evidência.**
- Nomes de arquivo `_misc/select_runner_03b40a60.c`, `select_machine_03b40ba4.c` e `select_cloud_size_03b40ea4.c` (os três chamam `select_host`, pelo grafo). `_misc/dispatch_assistant_turn_035556f8.c` chama `begin_local_machine_turn` e `begin_remote_turn`. Callees de `turn_runner_03552c98.c` e `start_requested_turn_locally_0358cf5c.c` pelo grafo.
- `_misc/preferred_next_host_06fca434.c` (`Thread::preferred_next_host` lê a réplica da thread). `str@0xb38ed0c` (`MapStub<user_id::UserId, thread::PreferredNextHostStub>`), `str@0xb71fa07` e `str@0xb71fa59` (variantes `LocalMachineRunner` id 2 e `Host` id 1).
- `str@0x9ffc766-0x9ffc7d0` (`<execution-environment>`), `str@0x9ffa2e0` ("Acting on users' machines"), `str@0xa0669b1` e `str@0xa079dd2` (fontes do seletor de modelo e "Other machine execution is unavailable…"), `str@0x9dcbb4e`, `str@0x95cbdd0`.
- `str@0xa50d5a3` (telemetria: `execution_location`, `runner_host`, `requested_execution_location`, `requested_runner_host`, `requested_machine` e `requested_runner_size`).
- `_trama_common/thread_view/mention_picker/*` (`for_slash_commands`, `for_symbols`, `ThreadListing`), `str@0x9ffb4e7` (menção de usuário).

**Certeza.** Alta para o seletor, o despacho e a ausência de menção. Alta para a escolha ser por thread e por pessoa. Média para o sentido exato de cada variante de `PreferredNextHost`.

---

## 3. Credenciais de acesso às máquinas

**Resposta.** A referência não guarda credencial por máquina: nem chave SSH, nem senha, nem token por runner do lado de quem envia. Todo o acesso passa pela conta Delta.

- **Outra máquina.** Usa a sessão da conta logada nos dois lados. O token da conta fica no keychain (m3 §1b). Sem sessão o turno não roda: "no authenticated Cloud connection for the machine turn", "account session ended during machine turn". A máquina só aceita turnos da própria pessoa ("the selected laptop does not belong to this user"). Desligar o toggle corta na hora ("this machine is no longer opted in to running turns").
- **Cloud Runner.**
  - O processo no sandbox recebe `DELTA_RUNNER_INSTANCE_ID` e troca esse id por um token em `/delta/cloud_runners/token`. O `RunnerTokenProvider::fetch` guarda o resultado em cache (`CachedRunnerToken`) e trata erro de emissão (`MintErrorBody`).
  - `RunnerUserAccess` diz em nome de quem o runner age.
  - As credenciais de modelo por assinatura vêm do Cloud (`/delta/model_credentials/token`, m3 §1c).
- **Segredos do ambiente.** As variáveis do Cloud Runner ficam em `native.runners.env`, dentro das settings cifradas que sincronizam com a conta.
  - A tela "Environment Variables" importa de um `.env`: "Pull variables from a .env file into encrypted user settings. Values are never shown again. Cloud Runners read these settings."
  - A tool de settings também aceita `{"op":"import","path":"/runners/env","from_file":".env"}`, e os valores saem redigidos na leitura.
  - Cifra local com a chave `settings-key-v1` no keychain (m3 §1a).
- **Git no ambiente.** Para push e fetch, o token vai por variável de ambiente (`DELTA_GIT_TOKEN`, `DELTA_GIT_PROTOCOL`, `DELTA_GIT_HOST`), lido por um credential helper inline que só responde para aquele host. O token não é gravado em disco.
  - Hooks ficam desligados (`core.hooksPath=/dev/null`), `http.followRedirects=false`, e o askpass encaminha prompts de git/ssh para o processo principal.
  - Push a partir do Cloud Runner exige uma conexão GitHub ("Pushing from a Cloud Runner needs a GitHub connection").

**Evidência.**
- `str@0x9dcbb4e` e `str@0x9dce696` (mensagens de sessão e opt-in), `str@0x958a7a2` (laptop de outra pessoa).
- `str@0x9ff3aae` (`/delta/cloud_runners/token` ao lado de `DELTA_RUNNER_INSTANCE_ID`). Símbolos `trama_runner::runner_auth::{RunnerTokenProvider::fetch, CachedRunnerToken, RunnerUserAccess}` e `runner_api_types::{RunnerTokenResponse, ModelCredentialTokenResponse, ListModelCredentialsResponse}`.
- `str@0x95b93df`, `str@0xa0b698b-0xa0b6fd9` e `str@0x9589669` (settings `/runners/env`, import e redação). `str@0x958dcdc` ("Import Variables from File…").
- `str@0xb4b8a58` (credential helper inline e flags do git), `str@0x95cba9b` (GitHub), `str@0x957f554` ("Run as the askpass helper for a git/ssh subprocess…").

**Certeza.** Alta para não haver credencial por máquina. Alta para o token por instância do runner e para as variáveis cifradas. Média para quem decifra `runners.env` dentro do sandbox, que não segui.

---

## 4. O que roda do lado remoto, protocolo e transporte

**Resposta.** No lado remoto roda o agente inteiro, e o motor é o mesmo da GUI: o loop do turno, as tools nativas e os terminais. O cliente não roda tools à distância: ele pede o turno e acompanha a thread replicada.

- **Outra máquina.**
  1. O cliente manda `SendLocalMachineTurn` à nuvem. As respostas possíveis são `Offline`, `BufferFull`, `Failed`, `ThreadUnavailable` e `UnsupportedVersion`.
  2. A máquina alvo assina `subscribe_local_machine_turns` e `subscribe_local_machine_requests`. Ao receber, roda `UserSession::receive_local_machine_turn` (`local_machine_receiver::receive_turn` e `load_forwarded_thread`) e confirma com `AcknowledgeLocalMachineTurn` (`Acknowledged` ou `NotCurrent`).
  3. Se o turno falhar, a falha vai para `GetLocalMachineTurnFailure` e `subscribe_local_machine_turn_failures`, e o cliente mostra "Couldn't run the assigned turn".
  4. `SetLocalMachineRunner` (`Updated` ou `Forbidden`) registra e desregistra a máquina.
- **Cloud Runner.**
  - O runner atende um protocolo próprio (`trama_remote_protocol::runner::Request`): `SendTerminalControl` (0), `StartTurn` (1), `OpenInteractiveShell` (2), `ProvideBackgroundTerminalOutput` (3), `DiscoverRunnerModels` (4), `ImportRunnerRepository` (5), `MoveTerminalToBackground` (6) e `Error` (255).
  - Do lado do cliente, `trama_remote::runner_session::RunnerSession` tem `start_turn`, `open_shell`, `move_terminal_to_background` e `import_repository`. O `RunnerSessionRuntime::run_until_ready` espera o runner subir.
  - Do lado do runner, `trama_runner::runner::Runner::{serve_start_turns, serve_one_start_turn}` abre uma lane por turno com lease (m4 §1).
  - A inicialização tem estágios ("Starting Cloud Runner", "Cloning on Cloud Runner", "Registering imported worktree", "Synchronizing imported project", "Preparing thread") e erros tipados (`CloudRunnerStartupError`: `SetupFailed{exit_code, logs_available}`, `SetupTimedOut`, `RunnerFailedToStart`, `RunnerDidNotConnect`, `UnsupportedSize`, `PaymentRequired`, `PlanNot…`, `TemporarilyUnavailable{retry_after_ms}`).
  - Os logs do runner (`runner::stdout` e `runner::stderr`) chegam ao cliente por uma conexão própria.
  - A pessoa pode abrir um terminal interativo no runner (`thread_view::remote_terminal`, `interactive_shells`).
- **Transporte.** Tudo passa pela nuvem da Jamal, sem conexão direta entre máquinas.
  - O cliente mantém um WebSocket com a nuvem (`CloudTramaRemote::new_with_websocket_url_and_heartbeat_interval`, `history_websocket_path`, header `x-delta-connection-id` e heartbeat `delta-heartbeat`).
  - As mensagens são binárias, num formato versionado com ids de campo e de variante. As requests da nuvem são um enum único: até a variante 51 é sync de histórico e de threads compartilhadas, e de 51 a 58 vem `SetLocalMachineRunner` … `CompleteLocalMachineProject`.
  - A conexão ao Cloud Runner é outra, também binária ("cloud Runner message was not binary").
  - O módulo `trama_remote::proxy` serve para proxy HTTP/SOCKS do usuário, não para relay entre máquinas.
- **Fim de turno.** O resultado não volta numa resposta: o runner escreve na thread replicada e todos os clientes veem a mudança pelo sync. Quando outra thread manda mensagem a esta, a nuvem acorda o host dela (`WakeSharedThread`, `AcknowledgeThreadWake`; "the destination thread has no Cloud Runner to wake").

**Evidência.**
- `symbols/trama_remote_protocol-api.txt` (lista de requests).
- `str@0xb3b8bf6` (variantes do protocolo de runner, `x-delta-connection-id`, mensagens do WebSocket), `str@0xb6ad7ea-0xb6ada3b` (ids das variantes), `str@0xb7307f4-0xb730ab6` (ids 51 a 58), `str@0xa49a883` (`delta-heartbeat`).
- `str@0x997d336-0x997d3a9` (estágios), `str@0x9fc751a` (`SetupFailed…PaymentRequired`), `str@0x95ca040` ("No cloud Runner is provisioned for this thread.", `runner_logs`).
- Símbolos `trama_remote::remote::CloudTramaRemote::{set_local_machine_runner, acknowledge_local_machine_turn, subscribe_local_machine_turns, subscribe_local_machine_requests, subscribe_local_machine_turn_failures, release_local_machine_request, wake_shared_thread}`, `thread_view::LocalMachineTurnHost::{send_turn, get_failure}`, `thread_view::CloudLocalMachineTurnHost` e `trama_remote::runner_session::*`.
- Grafo: `receive_local_machine_turn` é chamado de `_misc/_closure_0__01695ecc.c`.

**Certeza.** Alta para o agente inteiro rodar do lado remoto, para não haver conexão direta e para a lista de mensagens. Média para os detalhes do WebSocket do runner (URL, se passa pelo mesmo host), porque o corpo das funções de conexão não está legível.

---

## 5. Arquivos, checkout e linhas do tempo no remoto

**Resposta.** O trabalho é replicado pela árvore da thread na nuvem. Cada máquina tem o próprio checkout, e o que volta é a história da árvore, não os arquivos copiados.

- **Árvore replicada.** Os worktrees da thread são histórias do TramaDB, com linhas do tempo e merge. O onboarding avisa: "Delta stores your repository and thread history … on our servers and your machine". A máquina que roda o turno grava as edições na linha do tempo montada, e os outros clientes recebem os deltas pelo sync. Para ter os arquivos no disco de outra máquina, ela monta o worktree (`thread mount`, `worktree mount`) ou faz merge.
- **Outra máquina.** Ela precisa de um checkout local do mesmo repositório.
  - O cliente pede `AddLocalMachineProject`, que pode voltar `Pending`, `Added`, `Unsupported` ou `InvalidRemote`. A máquina procura o projeto pelo remote Git (`local_machine_project_receiver::{matching_project, add_project}`) e anexa o worktree.
  - As falhas possíveis são `NotAccepting`, `GitFailed`, `SeveralProjectsMatch`, `DifferentOrganization` e `AttachFailed`.
  - Se não acha o checkout, pede à pessoa: "Delta doesn't know where R is checked out on this machine. Choose the checkout folder to work in it instead."
  - O modo de checkout padrão é "Isolated Delta Worktree" (um clone com remote `local` que aponta para a origem). As alternativas são "Local Checkout" e "Git Worktree".
- **Cloud Runner.**
  - O repositório é clonado no sandbox (`ImportRunnerRepository`, `runner_repository_import::import_repository_on_runner`, com askpass que recusa prompt). Depois o worktree é registrado e sincronizado com a thread, e `.agents/prepare` roda se existir ("Running .agents/prepare failed").
  - Se o sandbox for substituído, os serviços precisam subir de novo.
  - Publicar no GitHub exige conexão GitHub.
- **O que fica só na máquina que rodou.**
  - Saída de tool e páginas extras: "is unavailable on this machine; it may have been produced on another machine or evicted from the local cache".
  - Saída completa de terminal em background: "This terminal's output isn't available on this machine…". O cliente pede o trecho com `ProvideBackgroundTerminalOutput` ou `ReadBackgroundTerminalOutput`, e um terminal em primeiro plano pode ser mandado para o background remotamente.
  - Logs ACP ("Logs stay in memory on this machine").
  - Arquivos fora do Git que não foram copiados para o worktree replicado (`<skipped-untracked-directory>`).
- **Divergência.** Se o sync com a nuvem falha, a thread pode divergir ("This thread has diverged from the server", "exist only on this machine and can't be merged … issues with delta.dev"). A saída é descartar as mudanças locais ou atualizar o app.

**Evidência.**
- `str@0xa4d6df1` (onboarding), `str@0x9ffc435` (diretório não rastreado), `str@0xb63ef52-0xb63ef6c` (checkout desconhecido), `str@0x9596907` (opções de checkout), `str@0x9ffa162` (remote `local`).
- `str@0xb3b2102` e `str@0x9d36cb2` (variantes de `AddLocalMachineProject` e `CompleteLocalMachineProject`; `delta_common::runner_repository_import` com askpass).
- `str@0xa093698-0xa0936d3`, `str@0xa08cac8`, `str@0xb38b28a` (saídas locais à máquina), `str@0x9d34004` (logs ACP), `str@0xa068178-0xa068229` (divergência).
- Símbolos `trama_app::app::local_machine_project_receiver::{add_project, matching_project, receive_local_machine_project}` e `trama_app::thread_upload::ThreadUpload::attach_worktree`.

**Certeza.** Alta para a árvore replicada ser o canal de volta e para a necessidade de checkout próprio na outra máquina. Média para a ordem exata de clone, registro e sync no Cloud Runner. Baixa para o que acontece com edições feitas fora da tool enquanto o turno roda remotamente; o mecanismo é o de external edits, que não segui aqui.

---

## 6. O que depende da nuvem ou da conta

Não teria equivalente num Trama local-first:

1. **Rendezvous e transporte.** Toda entrega de turno, a presença das máquinas, o wake e as falhas passam pelo WebSocket da nuvem. Não há P2P, LAN nem SSH.
2. **Identidade.** A conta e a organização autorizam tudo: quem pode mandar turno para qual máquina e a qual org a thread pertence ("DifferentOrganization").
3. **Registro de máquinas.** A lista de runners e o nome de cada máquina ficam nas settings da conta, e a presença é calculada pela nuvem.
4. **Árvore replicada.** O conteúdo do repositório e as linhas do tempo sobem para os servidores. É isso que permite o resultado aparecer nos outros clientes sem copiar arquivos.
5. **Cloud Runner.** Provisionamento do sandbox E2B, tamanhos, plano e cobrança, token por instância, URL de preview HTTPS e logs.
6. **Segredos do ambiente.** `runners.env` e as credenciais de modelo por assinatura ficam no Cloud.
7. **Git do runner.** O push a partir do Cloud Runner depende da conexão GitHub (app GitHub da Jamal).
8. **Telemetria.** `execution_location` e `runner_host` vão para a telemetria da Jamal.

---

## Recorte mínimo sugerido para o Trama local-first

1. Um **ambiente** é um destino nomeado onde o turno roda. `#localmachine` é o embutido, que não pode ser removido, e cada outro ambiente é uma máquina alcançada por SSH (a referência não tem isso; seria divergência deliberada).
2. Guarde os ambientes no banco da instância: nome único, host, porta, usuário e caminho do checkout remoto. A credencial fica fora do banco.
3. A credencial vem do `ssh-agent` ou de `~/.ssh/config` sempre que possível. Chave ou senha própria vai cifrada, como a **Credencial** de provider, nunca em texto puro e nunca em log.
4. A escolha é por thread, como o `preferred_next_hosts`. A menção `#nome` no prompt troca o ambiente do próximo turno, e o seletor mostra qual é o atual. O ambiente padrão do workspace é `#localmachine`.
5. Primeiro corte: só as tools e o terminal rodam no remoto, por SSH. O loop do agente e as credenciais de modelo ficam locais, e não se instala servidor do outro lado. A referência roda o agente inteiro no remoto porque tem nuvem; aqui isso viria depois.
6. O checkout remoto é declarado pela pessoa (repositório e caminho). Antes do turno, o Trama confere o remote Git e o HEAD, como o `matching_project`. Sem sync de árvore no primeiro corte.
7. O system prompt recebe a linha "Execution environment: <nome>" a cada turno, como na referência. O turno grava o ambiente em que rodou.
8. Ficam fora: presença e registro pela conta, Cloud Runner, wake entre máquinas e envio de turno para outra instância do Trama.
