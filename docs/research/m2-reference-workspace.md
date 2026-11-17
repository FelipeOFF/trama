# M2: referência de workspace, diretórios, GC e permissão

Fonte: `~/Projects/delta`. Só comportamento. Caminhos sob `decompiled/`.

## 1. Abrir diretório: git e remote

Exige conta logada com organização ativa ("Couldn't open project: finish signing in or select an organization before opening a Git repository."), repositório Git e remote. O erro de abertura tem quatro casos: sem repositório, sem remote, remote ambíguo, falha genérica. Sem remote: "<nome da pasta> has no Git remote. Trama needs…" (resto não recuperado). Remote: um só é usado; vários, prefere `origin`; vários sem `origin`, erro listando os nomes. O repo é achado por `git rev-parse` (saída "not a git repository" = sem repo). Sem fluxo "git init": a alternativa é "Add Project" (clonar ou escolher no GitHub). WSL é recusado; clone raso pede `git fetch --unshallow`. Sem remote também não se compartilha ("Cannot share thread: no remote configured") nem se entra em thread alheia. Um caminho interno cria worktree vazio para repo sem remote nem commits; a GUI recusa antes.

Evidência: `_misc/open_directory_0083343c.c`, `handle_open_project_0083c404.c`, `fmt_0087c778.c` (OpenDirectoryError), `fmt_07bd49e8.c`, `_closure_0__025c0bec.c` (`RepositoryStore::open_git_worktree_for_target`), `select_default_remote_07c8b394.c`, `resolve_git_dirs_07c86210.c`, `share_thread_inner_0083a21c.c`.
Confiança: alta. Texto do caso "sem repositório" não recuperado.

## 2. Modelo de workspace

- Workspace é o contêiner das threads no app (sidebar, ordem e ocultação de projetos, tags), via `app_threads.workspace_id`. Não achei "criar/abrir workspace"; o usuário adiciona projects (repositórios).
- Vários repositórios por workspace: sim (`app_repositories`, filtro por projeto).
- Vários worktrees por thread: sim. `primary_repository_id` marca o principal; tools: "Omit for the main project"; "Open in Jamal needs a local checkout of every project in this thread"; `worktree attach/detach`. Um por repositório: não confirmado.
- Pasta com vários repos: sem varredura. O rev-parse sobe até o repo que contém a pasta; pasta-mãe sem `.git` cai em "sem repositório" (inferência). `ensure_no_directory_mount_overlap` impede mounts sobrepostos.

Evidência: schema; métodos `Workspace::*` em `_trama_app/workspace/`; `catalogs/catalog-settings-descriptions.txt` l.10 e 55.
Confiança: média.

## 3. Vários diretórios do mesmo worktree

- Worktree = history por repositório (`app_worktrees`). Mount = diretório sincronizado com uma timeline (`app_worktree_mounts`, chave namespace+worktree; namespace = nome de diretório sob a raiz gerenciada). Checkout = diretório Git do usuário adotado. Owner = quem mantém a thread montada (`app_thread_mount_owners`: app, `trama thread mount`).
- `worktree mount` põe um worktree num diretório novo ou adota checkout; `separate` dá worktree próprio a um checkout que dividia worktree com outro diretório. O IPC lista cada worktree com seus diretórios e o estado de cada um.
- Por repositório: checkout existente ou cópia isolada (`use_existing_checkout`; setting `new_thread_checkouts` Local/Isolated).
- Threads no mesmo checkout: permitido, com aviso "…use the same checkout, so their changes might conflict."; o checkout fica preso a uma timeline; mount temporário não toma checkout persistente.
- Checkout que deixou de ser repo ou virou outro: indisponível. Checkout movido é seguido.

Evidência: `cli-help.txt`; `_misc/fmt_0342dd7c.c`, `fmt_0066b198.c`, `fmt_080e1570.c`, `render_checkout_threads_00bfd1ec.c`, `write_checkout_preference_033cbd1c.c`; métodos `WorktreeMountStore::*`.
Confiança: alta nas relações, média em namespace.

## 4. Compactação e réplicas

- Epochs por timeline (`history_epochs`). O servidor anuncia um concurrency cutoff; ao aplicar estado remoto, o cliente avança o cutoff e abre epoch novo.
- Trama com pai anterior ao cutoff não entra: "history trama exceeds the remote concurrency interval"; o push recusado traz o id rejeitado.
- A recusa não apaga dados: a timeline fica `requires_reload` (trama rejeitado, causa, data, diagnóstico). Causas: `push_rejected`, `checkpoint_would_orphan_local_tramas`.
- Antes de adotar checkpoint do servidor, o sync calcula os tramas locais que ficariam órfãos e marca a timeline em vez de descartar. Não enviados: `history_timeline_unpushed_trama_ids`.
- O usuário decide: "this data has local changes that could not be synced", "Discard Changes", `thread discard`. O descarte exige versão aceita pelo remoto ("…vouched for by the remote; reconnect and retry"). A recuperação preserva a timeline original.
- GC de nós e histories é local; o reclaim de worktree espera a reconciliação e o de thread olha rejeições.
- Rebase automático e espera pelas réplicas: não encontrados.

Evidência: `_misc/update_remote_07f574f0.c`, `advance_concurrency_cutoff_07f60078.c`, `fmt_07f890e0.c`, `fmt_0735479c.c`, `checkpoint_orphaned_trama_ids_07f6621c.c`, `_closure_13__07b2a7b0.c`; `_trama_app/workspace/{reclaim_expired_worktrees,thread_reclamation_requires_reload}/`.
Confiança: média.

## 5. Diretório sem escrita

Sem tratamento dedicado: nenhum mount só-leitura de FS nem mensagem própria ao abrir ou montar. As mensagens de `DirectoryMountError` não foram recuperadas. Existe:
- view-only de compartilhamento, não de FS: "You have view-only access and can't make changes." (escrita recusada, leitura segue);
- `io_permission_denied` na abertura de arquivo;
- aviso do sandbox do terminal para worktrees não preparados ("Operation not permitted");
- "not a writable directory" só no SQLite.

Evidência: `_misc/fmt_07bce240.c`, `file_open_failure_kind_03c75dbc.c`, `unwritable_worktrees_notice_0447b780.c`, `fmt_03467478.c`.
Confiança: baixa.

## Não encontrado

Texto de "sem repositório"; estados de diretório além de "Mounted"; limite de um worktree por repositório; criar/abrir workspace; mount em FS read-only.
