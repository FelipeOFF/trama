## Problem Statement

Os agentes do Trama editam os arquivos do checkout da pessoa, mas o núcleo entregue no M1 não sabe nada sobre o conteúdo desses arquivos. Não dá para um agente trabalhar numa cópia separada e trazer o resultado de volta mesclado com o que a pessoa editou no meio do caminho, nem saber o que mudou entre dois momentos. Hoje, juntar dois conjuntos de edições concorrentes no mesmo diretório depende de a pessoa resolver tudo à mão, com risco de perder trabalho.

## Solution

O M2 cria o `trama-sync`. Os arquivos de cada checkout passam a ter uma árvore: um documento versionado que se mescla sem conflito. A pessoa sincroniza o checkout com a árvore, cria uma linha do tempo nova a partir de outra, monta essa linha do tempo num diretório novo para um agente trabalhar isolado e depois mescla o resultado de volta. Edições concorrentes no mesmo arquivo se juntam sozinhas, de forma determinística, e nenhuma edição feita no disco é sobrescrita antes de entrar na árvore. O histórico antigo pode ser compactado quando todas as linhas do tempo estão no mesmo estado. Duas instâncias do Trama trocam pacotes de mudanças e convergem para o mesmo conteúdo. Uma árvore pode nascer de uma revisão git.

## User Stories

1. Como pessoa usando o Trama, quero que os arquivos do meu checkout tenham uma árvore, para que o Trama saiba o conteúdo e o histórico do que os agentes editam.
2. Como pessoa, quero que o primeiro sync de um checkout crie a árvore a partir do que está no disco, para começar sem preparar nada.
3. Como pessoa, quero sincronizar o checkout com a linha do tempo montada, para que o que mudou no disco entre na árvore e o que mudou na árvore apareça no disco.
4. Como pessoa, quero que o sync siga o `.gitignore` mesmo num diretório sem git, para que dependências e artefatos de build fiquem fora da árvore.
5. Como pessoa, quero que `.git/` e o marcador do checkout nunca entrem na árvore, para não versionar o estado interno do git nem a identidade local.
6. Como pessoa, quero que o sync nunca sobrescreva uma edição minha no disco que ainda não entrou na árvore, para não perder trabalho.
7. Como pessoa, quero que o Trama grave os arquivos no disco de forma atômica, para nunca ver um arquivo pela metade.
8. Como pessoa, quero que o bit de execução de um arquivo seja mantido, para que scripts continuem executáveis.
9. Como pessoa, quero que um symlink seja guardado como link e não seguido, para não puxar para a árvore o que está fora do checkout.
10. Como pessoa, quero que renomear um arquivo mantenha a identidade dele, para que uma edição concorrente no mesmo arquivo não se perca.
11. Como pessoa, quero que um arquivo que some e outro com o mesmo conteúdo que aparece no mesmo sync contem como renomeação, para que renomear pelo editor ou pelo terminal mantenha a identidade.
12. Como pessoa, quero que arquivos de texto UTF-8 de até 1 MiB se mesclem por caractere, para que duas edições em partes diferentes do mesmo arquivo convivam.
13. Como pessoa, quero que arquivos binários ou grandes sejam guardados inteiros, com um vencedor determinístico em edições concorrentes, para que o resultado seja o mesmo em qualquer instância.
14. Como pessoa, quero criar uma linha do tempo nova a partir de outra, para deixar um agente trabalhar sem mexer na minha.
15. Como pessoa, quero montar uma linha do tempo num diretório novo, para que o agente trabalhe numa cópia separada dos meus arquivos.
16. Como pessoa, quero saber antes se um diretório serve para montar uma linha do tempo, com o motivo quando não serve, para que a interface desabilite a ação em vez de falhar.
17. Como pessoa, quero que um diretório com arquivos, ou que fique dentro ou em volta de outro checkout, não sirva para montagem, para nunca misturar a linha do tempo com arquivos que o Trama não conhece.
18. Como pessoa, quero que o diretório onde montei uma linha do tempo vire outro checkout do mesmo workspace, com marcador próprio, para que as threads de lá trabalhem nele.
19. Como pessoa, quero mesclar uma linha do tempo em outra da mesma árvore, para trazer o trabalho do agente de volta.
20. Como pessoa, quero que o merge importe antes as edições pendentes do disco dos dois checkouts envolvidos, para que nada que esteja só no disco fique de fora.
21. Como pessoa, quero que o merge escreva o resultado no checkout de destino na hora, para ver o merge no diretório.
22. Como pessoa, quero que edições concorrentes no mesmo texto se mesclem sem marcadores de conflito, para não ter que limpar o arquivo depois.
23. Como pessoa, quero que uma edição vença uma exclusão concorrente, para que trabalho feito num arquivo não desapareça porque outra linha do tempo o apagou.
24. Como pessoa, quero que renomeações concorrentes do mesmo arquivo terminem num nome só, escolhido de forma determinística, para que todas as instâncias cheguem ao mesmo resultado.
25. Como pessoa, quero que dois arquivos diferentes criados no mesmo caminho fiquem os dois, um com o caminho e o outro com o sufixo ` (conflito <8 hex do id>)`, para não perder nenhum.
26. Como pessoa, quero que mesclar uma linha do tempo nela mesma, ou numa linha do tempo de outra árvore, fique indisponível com o motivo, para que a interface desabilite a ação.
27. Como pessoa, quero que a linha do tempo de origem continue viva depois do merge, para que o agente possa seguir trabalhando nela.
28. Como pessoa, quero arquivar uma linha do tempo que não está montada, para que ela deixe de segurar a compactação.
29. Como pessoa, quero que arquivar uma linha do tempo montada fique indisponível com o motivo, para não tirar uma linha do tempo de um diretório em uso.
30. Como pessoa, quero compactar o histórico de uma árvore quando todas as linhas do tempo vivas estão no mesmo estado, para que tombstones de arquivos e trechos apagados não ocupem espaço para sempre.
31. Como pessoa, quero que a compactação seja determinística, para que duas instâncias com o mesmo estado gerem o mesmo epoch.
32. Como pessoa, quero que uma árvore que já trocou pacote com outra instância não compacte na fase 1, para que as mudanças da outra instância nunca se percam.
33. Como pessoa, quero exportar um pacote de mudanças de uma árvore e importá-lo noutra instância, para que as duas cheguem ao mesmo conteúdo sem rede.
34. Como pessoa, quero que duas instâncias com edições concorrentes, depois de trocar pacotes e sincronizar, tenham o mesmo conteúdo em disco, byte a byte.
35. Como pessoa, quero que um pacote de um epoch anterior seja recusado com erro tipado, sem gravar nada, para que um pacote velho não corrompa a árvore.
36. Como pessoa, quero que um checkout sem permissão de escrita só importe do disco, com um aviso do motivo, para que o Trama não tente gravar onde não pode.
37. Como pessoa, quero que o resultado de um merge num checkout sem escrita espere na linha do tempo, para ir ao disco quando o diretório voltar a aceitar escrita.
38. Como pessoa, quero criar uma árvore a partir de uma revisão git, para começar a linha do tempo de um commit conhecido.
39. Como pessoa, quero que a árvore guarde a revisão git de onde nasceu, para que o diff e o blame futuros tenham a base.
40. Como pessoa num workspace com repositórios internos, quero que a árvore do checkout da raiz não inclua as pastas dos repositórios, e que cada repositório tenha a sua árvore e o seu `.gitignore`, para que cada repositório seja versionado do jeito do git dele.
41. Como pessoa num workspace com repositórios internos, quero que o sync do checkout da raiz sincronize também os checkouts dos repositórios, para que uma thread na raiz que edita um repositório veja a edição na árvore dele.
42. Como pessoa, quero que a árvore, as linhas do tempo e as montagens sobrevivam a reabrir o banco, para continuar de onde parei.

## Implementation Decisions

- **Crate novo `trama-sync`**, puro em relação ao banco: o modelo da árvore em memória, a leitura e a escrita no disco e a leitura de revisões git. O `trama-db` depende dele, guarda tudo e expõe as operações no `Db`, como no M1. O `trama-core` continua sem I/O.
- **Automerge 0.12 no CRDT** (ADR 0004, E01). Uma árvore é o histórico de mudanças de um documento Automerge. Uma linha do tempo é um conjunto de heads sobre esse histórico: fork copia os heads, editar acrescenta mudanças a partir dos heads da linha do tempo, e mesclar une os heads das duas linhas do tempo (E02).
- **Arquivo com id estável** na árvore, com caminho relativo à raiz do checkout, tipo (texto, binário ou link), bit de execução e conteúdo. Texto é UTF-8 de até 1 MiB, guardado como texto do Automerge. O resto é blob endereçado por hash, guardado fora do documento, e o documento guarda só o hash. Link guarda o alvo (E03, E04).
- **Regras de merge** (E05), aplicadas na leitura da árvore para que o resultado seja o mesmo em qualquer instância:
  - edições concorrentes no mesmo texto se mesclam por caractere, sem marcadores;
  - a edição vence a exclusão concorrente;
  - nas renomeações concorrentes, vence o valor que o Automerge escolhe para o caminho;
  - dois arquivos com ids diferentes no mesmo caminho: o de menor id fica com o caminho, o outro é materializado com ` (conflito <8 hex do id>)` antes da extensão.
- **Sync do checkout** (E06): primeiro importa, depois exporta.
  - A importação lê o disco seguindo o `.gitignore` (crate `ignore`, com `require_git(false)`), sem `.git/` e sem o marcador. Ela compara com o índice de arquivos da montagem (tamanho, mtime e hash) e grava uma mudança com as diferenças. Arquivo que some e outro com o mesmo hash que aparece no mesmo sync é renomeação.
  - A exportação escreve só os arquivos que mudaram na linha do tempo, de forma atômica (arquivo temporário e rename). Antes de substituir, confere que o arquivo do disco ainda é o que o índice registra; se não for, pula e deixa para o próximo sync.
  - Checkout sem escrita só importa e devolve um aviso (E17).
- **Montagem** (E12, E30): `mount_availability` diz se um diretório serve, com o motivo: diretório inexistente ou vazio serve; com arquivos, não; igual, dentro ou em volta de outro checkout, também não (E36). `mount_timeline` cria o diretório, se preciso, grava o marcador de um checkout novo no mesmo workspace (E15) e exporta a linha do tempo. Chamada num diretório que não serve, não grava nada e devolve o mesmo motivo.
- **Merge** (E11, E28, E29, E14): `merge_availability` diz se o merge pode acontecer, com o motivo. Origem igual ao destino, ou de árvores diferentes, não pode. `merge_timeline` importa o disco dos checkouts que montam a origem e o destino, une os heads no destino e roda a exportação do checkout que monta o destino. A origem continua viva.
- **Arquivar linha do tempo**: explícito, indisponível com o motivo se a linha do tempo está montada em algum checkout.
- **Compactação** (E07, E16): `compact_tree` só roda quando todas as linhas do tempo vivas da árvore têm o mesmo estado e a árvore nunca trocou pacote com outra instância; senão, fica indisponível com o motivo. Ela gera um documento novo com o estado atual, com actor id derivado de forma determinística do id da árvore e do número do epoch (UUID v5, D20), tempo zero e caminhos em ordem. Esse documento vira o epoch seguinte, e as linhas do tempo arquivadas e as mudanças do epoch anterior são descartadas.
- **Pacotes de mudanças** (E08): `export_changes` gera os bytes com o id da árvore, o epoch e as mudanças que o outro lado não tem (ou todas). `import_changes` aplica o pacote: cria a árvore e uma linha do tempo que espelha a de origem quando a árvore ainda não existe; recusa com erro tipado, sem gravar nada, um pacote de outro epoch. A árvore passa a constar como compartilhada.
- **Git** (E09): `tree_from_git_revision` lê os arquivos de uma revisão com o `git` CLI, num ambiente isolado (sem hooks, sem prompt de terminal), cria a árvore e guarda a revisão base.
- **Workspace com repositórios** (E26, depende do M1b): a importação do checkout da raiz pula as pastas dos repositórios do workspace; o sync do checkout da raiz roda também o sync dos checkouts desses repositórios.
- **Persistência** (E10): a primeira migration do M2 no `trama-db`, depois das do M1b, cria as tabelas de árvores (com epoch, revisão base e se já foi compartilhada), mudanças, linhas do tempo (heads, linha do tempo de origem, arquivada), blobs, montagens (checkout e linha do tempo) e o índice de arquivos de cada montagem. Toda mutação segue em `BEGIN IMMEDIATE` (D07). Mudanças entram em lote, sem query por item.
- **Dependências novas**: `automerge` (o CRDT) e `ignore` (regras do `.gitignore` também fora de um repositório git).

## Testing Decisions

- Um bom teste exercita o comportamento visível pela API pública e nunca o formato interno do Automerge, as tabelas ou os nomes privados.
- **Seam 1, API pública do `Db`**, já usada por todos os testes do M1. Os testes de integração rodam em diretórios temporários e reaproveitam os helpers de `tests/common` e o relógio da feature `test-support`. Cobrem:
  - sync de ida e volta;
  - `.gitignore`, `.git/` e o marcador fora;
  - edição do disco não importada que não é sobrescrita;
  - fork, montagem e indisponibilidade;
  - merge com importação dos dois lados;
  - arquivar e compactar;
  - checkout sem escrita;
  - árvore a partir de revisão git (com repositório criado no teste pelo `git` CLI);
  - reabrir o banco.
- **Duas instâncias**: um teste de integração com dois bancos e dois diretórios edita os dois de forma concorrente, troca pacotes nos dois sentidos, sincroniza e compara os diretórios byte a byte.
- **Seam 2, API `Tree` do `trama-sync` em memória**, sem disco nem SQLite. Cobre as regras de merge:
  - texto concorrente;
  - edição contra exclusão;
  - renomeação contra edição;
  - renomeação contra renomeação;
  - colisão de caminho;
  - binário concorrente;
  - compactação determinística: duas árvores com o mesmo estado geram bytes iguais.

## Out of Scope

- Watcher de arquivos e montagem contínua: o sync é explícito; o runtime (M3/M4) passa a chamá-lo.
- Sync entre dispositivos e rede; reaplicar um pacote de epoch anterior como edição nova.
- Adotar um diretório com arquivos como montagem.
- Commits, branches, blame e merge-base do git.
- Linha do tempo por thread e worktree isolado de subagente.
- Interface gráfica e CLI (M4 e M6).
- Ajuste de desempenho para repositórios muito grandes.

## Further Notes

- Decisões do grill em `docs/grill/m2-grill-with-docs.md` (E01–E30 e E36); pesquisas do app de referência em `docs/research/m2-reference-merge.md` e `docs/research/m2-reference-workspace.md`; ADR 0004.
- Equivalência com o app de referência: árvore = worktree (o documento), linha do tempo = timeline, linha do tempo montada = mount, pacote de mudanças = pack.
- Depende do M1b para a parte de workspace com repositórios internos (história 40 e 41).
