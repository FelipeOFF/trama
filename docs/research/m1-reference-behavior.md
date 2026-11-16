# Pesquisa M1 — comportamento do app de referência

Coletado em 2026-11-16 do código decompilado e dos símbolos, só como referência de comportamento.

## 1. Identidade do workspace
- Resposta: No app de referência, "workspace" não é criado por diretório. É um contêiner único por conta/sessão (usuário, org em cache, sidebar, ordem de projetos) que contém um `RepositoryStore`. Abrir ou adicionar um diretório resolve um *projeto*, ou seja, um repositório local com `LocalRepositoryId` gerado. O app localiza o checkout Git que contém o caminho, pega o git common dir (se o nome é `.git`, a raiz é o pai) e faz "find or assign": reaproveita o repositório já ligado àquele common dir ou à mesma identidade remota normalizada, e só gera e persiste um id novo quando não acha nenhum. Reabrir o mesmo diretório, ou outro worktree do mesmo repo, cai no mesmo projeto, e o registro do checkout é idempotente.
- Confiança: média. O contêiner por conta e a chave pelo git common dir aparecem bem nos símbolos e na drop glue. A ordem exata da busca dentro de `find_or_assign_local_repository` não aparece, porque só a drop glue da future foi decompilada. O critério remoto (`RepositoryDiscoveryTarget::matches`) compara IDs de 16 bytes sem nome legível.
- Evidência:
  - `tramadb-schema.sql:141` — `app_workspaces (id, state)` — só id + blob; `app_threads.workspace_id` (`:115`) aponta para ele, e os projetos ficam em `app_repositories` (`:90`)
  - `decompiled/_misc/new_0225bc58.c:1425` — `StoredUser::into_user` — `Workspace::new` carrega usuário, org em cache (`:1443`, "invalid cached organization ID") e cria `RepositoryStore::new` (`:1679`)
  - `decompiled/_misc/refresh_sidebar_projects_0222f104.c:172` — `RepositoryStore::repository_ids` — os projetos da sidebar são os repositórios (`LocalRepositoryId`)
  - `decompiled/__trama_app/repository_store/RepositoryStore_/find_or_assign_local_repository/_closure_0___025a8d94.c:27` — `persisted_git_common_dir` — a future espera o common dir persistido, trava um mutex de `HashSet<LocalRepositoryId>` (`:38`) e persiste `StoredRepository` (`:36`)
  - `decompiled/_misc/checkout_root_for_git_common_dir_080dd18c.c:14` — `checkout_root_for_git_common_dir` — se o common dir se chama `.git`, usa o pai como raiz
  - `…/find_or_assign_local_repository/_closure_0_/_closure_1___026c8374.c:79` — `RepositoryDiscoveryTarget::matches` — separa os repositórios conhecidos que casam com o alvo; o match (`decompiled/_misc/matches_025eaf28.c:6`) compara IDs, não caminhos
  - `symbols/tramadb-api.txt:892` — `NormalizedGitRemote::canonical_https_url` — identidade remota normalizada; ver também `same_remote_repository_ids` (`:1064`)
  - `decompiled/_misc/record_user_checkout_07db7590.c:28` — `record_user_checkout` — insere o id num set e só emite evento quando ele é novo
  - `decompiled/_misc/follow_moved_checkout_033ce980.c:3` — `follow_moved_checkout` — checkout movido é seguido, a identidade não é só o caminho

## 2. Turnos abertos por thread
- Resposta: Não. Cada thread tem um único `GenerationState` replicado, um `Register` CRDT com contador de geração e um actor dono. Um turno só começa quando reivindica um estado "requested" e só segue enquanto `owns_generation` é verdadeiro. Se o usuário manda um prompt com turno ativo, o envio padrão chama `stop_active_generation` (grava ocioso e incrementa o contador) e depois inicia uma geração nova, ou seja, interrompe e substitui, sem rejeitar nem enfileirar. Um turno iniciado por agente (mensagem de outra thread ou de subagente) com turno ativo vai para uma fila de um slot, e o mais novo descarta o anterior. `thread stop` usa a mesma escrita replicada, por isso encerra o turno de qualquer máquina ou runner.
- Confiança: alta para "um turno por thread" e para parar e reenviar na GUI; média para os detalhes do runner remoto (lanes, `TurnLease`). Não existe erro do tipo "turn already running".
- Evidência:
  - `decompiled/_misc/establish_generation_state_06dce60c.c:122` — `Register<GenerationState>::set` — um registro de estado por thread, sobrescrito a cada geração
  - `decompiled/_misc/owns_generation_02d02610.c:25` — `is_streaming_generation` — o turno só é dono se actor e geração batem com o registro
  - `…/Thread_/request_generation/_closure_0__/_closure_0___06d1e7e8.c:115` — `Register<u64>::set` — incrementa o contador e grava o estado "requested" (`:163`)
  - `decompiled/_misc/start_requested_turn_locally_0358cf5c.c:256` — `claim_requested_generation_locally` — só reivindica com o estado "requested"
  - `decompiled/_misc/send_0356065c.c:13` — `send_with_model_load_grace(…, 2)` — o envio padrão usa o modo 2
  - `decompiled/_misc/send_with_model_load_grace_03559f7c.c:1291` — `stop_active_generation` — chamado quando o estado não está ocioso (`:551`), antes de `begin_own_generation` (`:797`) ou `request_generation` (`:820`)
  - `…/Thread_/stop_active_generation/_closure_0__/_closure_0___06d180c4.c:77` — estado 0 + contador++ — o stop é uma escrita no estado replicado
  - `decompiled/_misc/_closure_0__02caada0.c:63` — `begin_agent_turn` — só roda se o slot de turno está livre; senão "queueing a turn the agent began" (`:79`) e "dropping an earlier queued turn" (`:107`)
  - `decompiled/_misc/begin_turn_02cff5ec.c:70` — o slot de turno atual em `ThreadTurns` é substituído, e depois vem `run_turn` (`:183`)
  - `cli-help.txt:209` — "End a thread's current turn, whoever runs it"
  - `decompiled/_misc/share_0124eb38.c:36` — `CheckoutLeases` chaveado por `PathBuf` — lease de diretório de checkout entre threads, não lock de turno
  - `decompiled/_misc/spawn_lane_02fbde58.c:33` — `RunnerRequest<StartTurn>` — o runner remoto consome os pedidos de início por um canal, em sequência
