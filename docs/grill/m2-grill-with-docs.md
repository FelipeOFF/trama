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
| E14 `source-after-merge` | A linha do tempo de origem continua viva depois do merge. Arquivar é explícito e só vale para linha do tempo não montada; enquanto ela estiver viva e diferente das outras, a compactação espera. Conferido: na referência a origem segue viva e só se arquiva o que não tem diretório montado (`docs/research/m2-reference-merge.md`). |

## Rodada 3 (com a pesquisa em `docs/research/m2-reference-workspace.md`)

| Id | Decisão |
|---|---|
| E15 `checkouts-without-git` | Emenda a D03: o workspace pode ter mais de um checkout mesmo sem git; cada diretório onde uma linha do tempo é montada vira outro checkout, com marcador próprio. |
| E16 `gc-shared-trees` | Na fase 1, uma árvore que já trocou pacote com outra instância não compacta; árvores só locais compactam normalmente. Sem servidor não há quem arbitre o corte, como na referência. Reaplicar pacotes antigos fica para o sync entre dispositivos. |
| E17 `read-only-checkout` | Checkout sem permissão de escrita: o sync importa do disco, não exporta e avisa por quê; o que vier de um merge espera na linha do tempo até o diretório aceitar escrita. |
| E18 `m2-vocabulary` | Termos do M2 no glossário: árvore, linha do tempo, linha do tempo montada, sync do checkout, epoch, instância e pacote de mudanças. |
| E19 `workspace-repositories` | O workspace é o diretório aberto, com git ou sem; um repositório é um repositório git do workspace (a raiz, quando tem git, ou um encontrado dentro dela); um checkout pode pertencer a um repositório. |

## Rodada 4 (com a pesquisa em `docs/research/m2-reference-merge.md`)

| Id | Decisão |
|---|---|
| E20 `workspace-marker-action` | Uma opção "abrir ou criar workspace" grava a pasta `.trama/` no diretório e o identifica como workspace, que pode ter N repositórios internos. A busca de repositórios parte do workspace, não de a raiz ter git. (Detalhes na rodada 5.) |
| E21 `repo-rescan` | A busca de repositórios roda a cada abertura do workspace e por uma ação explícita. Repositório cuja pasta sumiu fica indisponível, com as threads visíveis. |
| E22 `thread-scope` | Thread aberta na raiz do workspace aponta para o checkout da raiz e enxerga todos os repositórios; thread aberta num repositório enxerga só ele. Repositório principal por thread fica para depois. |
| E23 `inner-repo-open` | Abrir direto um repositório que já pertence a um workspace (pelo git common dir) abre nesse workspace, com o checkout do repositório. Abrir um workspace que contém um repositório que tinha workspace próprio adota o repositório com threads e checkouts; o workspace antigo, vazio, deixa de existir. |
| E24 `open-create` | Abrir: diretório existente, com detecção dos repositórios. Criar: diretório novo e vazio, onde os repositórios postos depois aparecem na próxima busca. Workspace "virtual" com repositórios de lugares diferentes fica fora. (Revisto na rodada 5.) |
| E25 `repo-markers` | Cada checkout de repositório tem o próprio marcador em `.trama/`, como na D04; mover um repositório interno mantém a identidade. |
| E26 `trees-in-workspace` | A árvore do checkout da raiz exclui as pastas dos repositórios internos; cada checkout de repositório tem árvore própria e segue o próprio `.gitignore`; o sync do checkout da raiz sincroniza também os checkouts dos repositórios internos. |
| E27 `m1b` | O workspace com repositórios vira o marco M1b, com spec e tickets próprios, antes do M2. |
| E28 `merge-imports-both` | Emenda a E13: antes de mesclar, o Trama importa as edições pendentes do disco dos checkouts das duas linhas do tempo; depois mescla e escreve o resultado no checkout do destino. |
| E29 `merge-guards` | Mesclar uma linha do tempo nela mesma ou numa linha do tempo de outra árvore fica indisponível com o motivo. Destino sem escrita: o merge acontece na linha do tempo e espera para ir ao disco (E17). |
| E30 `mount-availability` | Confirma a E12: antes de montar, o Trama diz se o diretório serve; com arquivos, a montagem fica indisponível com o motivo e quem mostra a ação a desabilita; chamada mesmo assim, nada é gravado e volta o motivo. Adotar diretório ocupado fica fora do M2. |

## Rodada 5

| Id | Decisão |
|---|---|
| E31 `single-action` | "Abrir ou criar workspace" é uma ação só: a pessoa escolhe um diretório; se não existe, o Trama cria; se não tem `.trama/`, grava o marcador de workspace; depois procura os repositórios dentro. Substitui as duas ações da E24. |
| E32 `no-nested-workspace` | Usar a ação num subdiretório de um workspace existente, que não é repositório dele, abre o workspace de cima; criar workspace dentro de outro fica indisponível com o motivo. Num repositório interno vale a E23. |
| E33 `submodules` | Submódulos não contam como repositórios do workspace: pertencem ao repositório que os declara. |
| E36 `mount-overlap` | Como no app de referência, montar uma linha do tempo num diretório igual, dentro ou em volta de outro checkout fica indisponível com o motivo. |

O Felipe respondeu na R5-Q2 que bastam os repositórios que estão dentro do workspace, sem busca "um dentro do outro", e que a IDE, quando tiver árvore de arquivos, pode deixar a pessoa definir o que é repositório. Isso conflita com a parte da R5-Q3 sobre repositórios aninhados: vai para a rodada 6.

## Rodada 6

| Id | Decisão |
|---|---|
| E34 `repo-detection` | Segue o app de referência (`docs/research/m2-reference-repositories.md`): uma pasta é repositório quando tem `.git` direto nela, em pasta ou arquivo (worktree git ligado conta); a raiz do repositório é a própria pasta; repositório bare não conta; subpasta de repositório não é repositório. A adição do Trama é a opção de workspace: dentro dele, são repositórios a raiz, se tiver `.git`, e toda pasta com `.git` que não fica dentro de outro repositório. A busca pula pastas ocultas e não desce dentro de um repositório, então submódulos e repositórios aninhados ficam de fora (substitui a parte de aninhados da R5-Q3, como o Felipe pediu na R5-Q2). Usar a ação numa subpasta de um repositório que não é de nenhum workspace fica indisponível com o motivo e indica a raiz do repositório. Dois diretórios do mesmo repositório continuam reconhecidos pelo git common dir (ADR 0003), porque o Trama não exige remote, ao contrário da referência. |
| E35 `worktree-term` | "Worktree" fica reservado ao sentido git; "workspace" é o diretório que a pessoa abriu ou criou. |

O Felipe confirmou o fechamento do grill (R6-Q4), condicionado à validação da E34 no app de referência.

## Durante a implementação

| Id | Decisão |
|---|---|
| E37 `inside-repo-unavailable` | Na implementação do #20 apareceu o caso de um repositório git na home (dotfiles), que deixaria indisponível toda pasta abaixo dela. O Felipe escolheu manter a regra da E34: usar a ação numa subpasta de um repositório que não é de nenhum workspace continua indisponível, com o motivo e a raiz do repositório. |
| E38 `git-root-workspace` | Um workspace com git na raiz também pode ter repositórios com git dentro (workspace com git → repositório com git). A busca sempre parte da raiz e desce por ela, tenha ela `.git` ou não; a raiz com `.git` é um repositório, e toda pasta com `.git` dentro dela também é, menos as que ficam dentro de um repositório interno e os submódulos (declarados no `.gitmodules` do repositório que os contém, ou com `.git` apontando para dentro de `.git/modules` dele). Emenda a E34, onde a raiz com git era o único repositório. |
| E39 `adoption-scope` | Um repositório de outro workspace só é adotado quando é a raiz do workspace antigo, ou quando a raiz do workspace antigo também vai junto. Senão ele fica onde está, para as threads não mudarem de lugar a cada abertura (caso de um workspace `acme/clientes` dentro de `acme`). |
| E40 `adoption-whole-workspace` | Quando o repositório adotado é a raiz do workspace antigo, o workspace antigo vem inteiro: os checkouts que não viram repositório do workspace que abre (como um repositório interno de um repositório interno, E38) entram como checkouts comuns, com as threads, e o workspace antigo é apagado. |
| E41 `merge-missing-checkout` | Se o diretório de um checkout envolvido no merge sumiu, o merge acontece sem ele e devolve um aviso, em vez de dar erro. |

## Revisão de código

| Id | Decisão |
|---|---|
| E42 `pack-validation` | Um pacote vindo de outra instância é conferido inteiro antes de gravar e recusado sem gravar nada quando traz caminho com `..`, absoluto, vazio ou com parte `.`, `.git` ou o marcador em qualquer nível (sem diferenciar maiúsculas), blob cujo hash não bate, blob citado que falta, ou dependência que não está no pacote nem na árvore. Emenda a E19, que só recusava epoch diferente. |
| E43 `no-write-through-link` | O sync nunca escreve nem apaga um arquivo através de uma pasta que é symlink no disco: o arquivo fica para o próximo sync, com o motivo. |
| E44 `extra-unavailability` | Além dos motivos já decididos, ficam indisponíveis com o motivo: compactar enquanto o disco de algum checkout espera um merge (senão o sync seguinte desfaria o merge); compactar uma árvore sem nenhuma linha do tempo viva; montar uma linha do tempo arquivada (senão a compactação apagaria uma linha do tempo montada). |
| E45 `build-extras` | Ficam a dependência `sha2`, que já vinha pelo Automerge, para os hashes de conteúdo, e o `opt-level = 3` só para as dependências no perfil dev, porque sem ele 1 MiB de texto leva até 21 s nos testes. |
| E46 `case-insensitive-collision` | Dois caminhos que só diferem em maiúsculas e minúsculas contam como colisão em qualquer sistema, com o sufixo ` (conflito …)` da E05, para o resultado ser igual em toda instância (o disco padrão do macOS não diferencia). Num repositório Linux com `README` e `readme`, um dos dois ganha o sufixo no Trama. |
| E47 `foreign-checkout-excluded` | A árvore de um checkout deixa de fora toda pasta dentro dele que já é checkout de qualquer workspace, inclusive um repositório que a E39 deixou em outro workspace (como `acme/clientes/web` dentro de `acme`), para duas árvores nunca cobrirem os mesmos arquivos. |
| E48 `case-insensitive-folder-join` | Pastas cujos caminhos só diferem em maiúsculas e minúsculas viram uma pasta só na leitura da árvore, em qualquer sistema: cada nível da pasta fica com a grafia do arquivo de menor id que passa por ele, e a colisão da E46 vale depois dessa junção. Depois de um merge com `Docs/x.md` e `docs/y.md`, toda instância vê `Docs/x.md` e `Docs/y.md` quando `x.md` tem o menor id, e o sync seguinte num disco que não diferencia maiúsculas não muda a árvore. Completa a E46, que só comparava o caminho inteiro. |

## Em aberto

- Nada. O grill fechou com a E34 validada no app de referência.
