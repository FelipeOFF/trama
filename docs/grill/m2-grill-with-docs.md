# Grill do M2 (trama-sync)

Decisões do Felipe para o M2. As do M1 estão em `m1-grill-with-docs.md`.

## Base (sintetizadas e aprovadas)

| Id | Decisão |
|---|---|
| E01 `automerge` | O CRDT da árvore é o Automerge: fork, merge e diff entre heads são nativos, e cada mudança leva mensagem. O yrs faz GC automático, mas perde o histórico que o diff e o merge entre linhas do tempo pedem. |
| E02 `tree-timeline` | Cada checkout ganha uma árvore no primeiro sync. Uma linha do tempo é um conjunto de heads sobre o histórico da árvore; o checkout monta uma linha do tempo por vez. Um fork pode ser montado num diretório novo. |
| E03 `file-identity` | Cada arquivo tem id estável; renomear mantém a identidade. No disco, arquivo que some e outro com o mesmo conteúdo que aparece no mesmo sync contam como renomeação. |
| E04 `text-binary` | Texto UTF-8 de até 1 MiB faz merge por caractere. O resto vira blob endereçado por hash, com vencedor determinístico. |
| E05 `merge-rules` | Edições concorrentes no mesmo texto se mesclam sem marcadores. Edição vence exclusão. Renomeações concorrentes: vence uma, de forma determinística. Dois arquivos diferentes no mesmo caminho: o de menor id fica com o caminho, o outro ganha o sufixo ` (conflito <8 hex do id>)`. |
| E06 `disk-sync` | O sync é explícito: importa do disco, depois exporta. Segue o `.gitignore` mesmo sem git e ignora `.git/` e o marcador. Nunca sobrescreve edição do disco não importada. Grava de forma atômica, guarda o bit de execução; symlink vira entrada e não é seguido. O watcher fica com o runtime. |
| E07 `tombstone-gc` | GC explícito: compacta num epoch novo, de forma determinística, quando todas as linhas do tempo vivas estão no mesmo estado; arquivadas são descartadas. Pacote de epoch anterior é recusado com erro tipado. |
| E08 `instances` | Instâncias trocam pacotes de mudanças em bytes, sem rede. O sync entre dispositivos continua fora da fase 1 (ADR 0002). |
| E09 `git-interop` | Uma árvore pode nascer de uma revisão git, com o `git` CLI isolado, e guarda a revisão base. Commits, branches e blame ficam fora. |
| E10 `persistence` | O trama-db guarda as mudanças da árvore, as linhas do tempo, os blobs, as montagens e um índice de arquivos por montagem. |

Seams de teste: a API pública do `Db` (inclusive duas instâncias trocando pacotes) e a API `Tree` do `trama-sync` em memória, para as regras de merge.

## Rodada 1

| Id | Decisão |
|---|---|
| E11 `merge-scope` | O merge do M2 é entre linhas do tempo da mesma árvore. Dois worktrees git do mesmo repositório têm árvores separadas, e quem os mescla é o git. |
| E12 `mount-target` | Montar uma linha do tempo só vale para diretório inexistente ou vazio. Para os outros, a ação fica indisponível e informa o motivo, sem erro. |
| E13 `merge-syncs-destination` | Mesclar uma linha do tempo em outra roda o sync do checkout de destino: importa o disco e escreve o resultado. (Conferir no app de referência.) |
| E14 `source-after-merge` | A linha do tempo de origem continua viva depois do merge. Arquivar é explícito e só vale para linha do tempo não montada; enquanto ela estiver viva e diferente das outras, a compactação espera. (Conferir no app de referência.) |

## Rodada 3 (com a pesquisa em `docs/research/m2-reference-workspace.md`)

| Id | Decisão |
|---|---|
| E15 `checkouts-without-git` | Emenda a D03: o workspace pode ter mais de um checkout mesmo sem git; cada diretório onde uma linha do tempo é montada vira outro checkout, com marcador próprio. |
| E16 `gc-shared-trees` | Na fase 1, uma árvore que já trocou pacote com outra instância não compacta; árvores só locais compactam normalmente. Sem servidor não há quem arbitre o corte, como na referência. Reaplicar pacotes antigos fica para o sync entre dispositivos. |
| E17 `read-only-checkout` | Checkout sem permissão de escrita: o sync importa do disco, não exporta e avisa por quê; o que vier de um merge espera na linha do tempo até o diretório aceitar escrita. |
| E18 `m2-vocabulary` | Termos do M2 no glossário: árvore, linha do tempo, linha do tempo montada, sync do checkout, epoch, instância e pacote de mudanças. |
| E19 `workspace-repositories` | O workspace é o diretório aberto, com git ou sem; um repositório é um repositório git do workspace (a raiz, quando tem git, ou um encontrado dentro dela); um checkout pode pertencer a um repositório. |

## Em aberto

- R2-Q5 (montagem indisponível), E13 e E14: esperando a pesquisa de merge e montagem no app de referência.
- Pedido novo do Felipe: poder iniciar num diretório sem git que contém repositórios dentro; o Trama reconhece os repositórios e trata o diretório como um workspace, com opções de abrir workspace e criar workspace. Segundo ele, o app de referência só abre diretório com git e remote. Mexe em D02–D04 e no ADR 0003.
