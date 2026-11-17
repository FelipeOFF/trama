# Pesquisa M2: merge, mount e destino ocupado no app de referência

2026-11-17, fonte `~/Projects/delta`. `d/` = `decompiled/`, `m/` = `decompiled/_misc/`.
Limite: sem o binário, as strings por endereço (`DAT_…`) ficam sem texto, e o async aparece quase só como drop glue (mostra as etapas aguardadas, não os ramos de erro).

## 1. Merge escreve no diretório do destino? Importa o disco antes?
- Resposta: o merge grava só na timeline de destino, no banco. Antes, faz "fence" nos mounts ativos da origem e do destino: pede uma passada ao loop do mount e espera a versão resultante, então as edições pendentes do disco entram antes. Depois espera a versão local e a persistência. Nenhuma escrita em disco: o mount do destino, já rodando, materializa a timeline sozinho, sem `sync` manual.
- Confiança: alta para o fence antes do merge. Média para "o disco muda pelo mount, não pelo merge".
- Evidência:
  - `m/poll_012aa654.c` (poll de `merge_replicas`): fase 2, `fence_running_mounts` sobre 2 réplicas, fase 4, escrita no destino (`ViewOnlyTimelineError` se só leitura), `wait_for_local_version`, `wait_until_current_version_persisted`.
  - `m/with_worktree_merge_failure_04f0c0bc.c`: nomes das fases (plan, synchronize_versions, preflight, merge, persist, publish).
  - `m/_closure_0__007dc9dc.c` (`WorktreeMount::fence`), `m/acknowledge_082931d4.c`: `FencedPass` com versão e caminhos.
  - `m/poll_08399e50.c` (`worktree::materialize`): a escrita em disco é do mount.
  - `d/__mut_serde_json/ser/…/Vec_u8____0219d02c.c`: o resultado `merged` não tem campo de diretório.

## 2. O que acontece com a origem; arquivar, remover e reclaim
- Resposta: a origem continua viva. O resultado do merge devolve a origem e a versão dela, e o `diff` reporta `edits_left_in_source`. Não existe comando de arquivar ou apagar timeline, só de thread: `thread archive` e `thread delete` (dados que só ela possui). `worktree detach` não para mounts nem apaga arquivos. Guardas:
  - O merge exige o mesmo worktree, senão dá `merge_identity_mismatch`, e timelines diferentes, senão dá `same_timeline`. A escrita num destino só leitura é recusada.
  - Arquivar a thread arquiva o namespace de mount dela, sob exclusão, depois de checar que ele não tem mounts de diretório. Se tiver, devolve erro em texto.
  - Reclaim de namespace ocioso exige zero consumidores ativos (pedido ou slot de mount) e um claim. Liberar worktree expirado é UPDATE condicional. History em reclaim dá `HistoryReclaimingError`.
  - `worktree separate` num checkout ainda montado dá `directory_in_use`.
- Confiança: média.
- Evidência: `m/check_merge_pair_00452b40.c`, `d/_serde_json/error/Error__011ba638.c` (25 kinds de `WorktreeFailure`), `m/_closure_0__01570898.c` (`ensure_namespace_has_no_directory_mounts`), `m/idle_namespace_has_active_consumers_033cff9c.c`, `m/release_expired_worktree_033fc4dc.c`, `m/ensure_not_reclaiming_033fc030.c`, `m/separate_failure_00452d30.c`, `cli-help.txt:198-200,227`.
- Não encontrado: `ReclaimingVersionMovedOffTimeline` e `InvalidTimelineMerge` (só aparecem em `TRAMADB.md:58`). Os parentes encontrados são `InvalidWorktreeMerge` (`m/fmt_07084d64.c`) e os kinds `history_reclaiming`/`history_version_moved` (`m/file_open_failure_kind_03c75dbc.c`).

## 3. Montar num diretório com arquivos
- Resposta: o padrão é diretório novo, e a adoção é explícita (CLI: "into a new directory or explicitly adopt a checkout"). São duas rotas e quatro modos de mount (reconstruir, adotar disco, checkout existente, preservar diretório). Sem adoção, ao materializar, o app recusa sobrescrever o que não conhece ("an unrecorded local entry blocks the latest contents", "replacing a directory would remove unrecorded local contents"). Na adoção, ele aborta se a timeline avançou no meio ("the worktree advanced during directory adoption"). Também recusa sobreposição com outro mount de diretório. A GUI pede confirmação antes de substituir as mudanças da thread. Quando o checkout está indisponível, ela mostra o motivo ("is no longer a Git repository", "now contains a different Git repository").
- `DestinationOccupied`/`DestinationClaimed`: não aparecem no decompilado nem nos símbolos, só em `TRAMADB.md:58`. Hipótese: são variantes de `DirectoryMountError` (quatro viram o kind `conflict` em `directory_failure`): diretório com conteúdo e diretório já de outro mount.
- Confiança: alta para recusa e adoção explícita. Baixa para o significado dos dois nomes.
- Evidência: `cli-help.txt:232`, `d/__trama_app/app/worktree_commands/WorktreeCommands_/mount/_closure_0___01330084.c` e `_00e7296c.c`, `m/mount_{rebuilding_directory,adopting_disk,preserving_directory,existing_checkout_with_configuration}_07bb7*.c`, `m/verify_refresh_destination_082a94e0.c`, `m/ensure_current_08291388.c`, `m/directory_diverged_0829a2e8.c`, `m/directory_failure_00452d50.c`, `m/fmt_080e3730.c`. GUI só pelo nome: `confirm_replacing_thread_changes`.
- Não encontrado: o texto de `DirectoryMountError`; se a GUI desabilita a ação ou recusa após o clique.
