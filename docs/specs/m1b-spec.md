## Problem Statement

Muita gente trabalha numa pasta que agrupa vários repositórios, como `~/Projects/acme/` com `acme-api/` e `acme-web/` dentro, sem git na pasta de cima. Hoje o Trama abre essa pasta como um workspace comum. Ele não sabe que ali existem repositórios, e um agente aberto na pasta de cima não tem como tratar cada repositório com o git e o `.gitignore` dele. Além disso, a detecção do M1 sobe pelos diretórios-pai procurando `.git`. Assim, uma subpasta de um repositório vira parte dele, o que não acontece no app de referência.

## Solution

O M1b cria a ação "abrir ou criar workspace". A pessoa escolhe um diretório. O Trama cria o diretório se ele não existe, grava o marcador de workspace em `.trama/` e procura os repositórios dentro dele.

O que conta como repositório segue o app de referência: uma pasta com `.git` direto nela. Dentro do workspace, são repositórios a própria raiz, se tiver `.git`, e toda pasta com `.git` que não fica dentro de outro repositório. Cada repositório tem checkouts com marcador próprio. Uma thread aberta na raiz enxerga todos os repositórios.

Abrir direto um repositório que já pertence a um workspace leva a esse workspace. Abrir um workspace que contém um repositório que já tinha workspace próprio adota esse repositório, com as threads e os checkouts dele.

## User Stories

1. Como pessoa, quero uma ação "abrir ou criar workspace", para começar a trabalhar numa pasta minha, exista ela ou não.
2. Como pessoa, quero que a ação crie o diretório quando ele ainda não existe, para começar um workspace novo do zero.
3. Como pessoa, quero que a ação grave `.trama/` no diretório e o reconheça como workspace, para que o Trama o identifique da próxima vez, mesmo depois de movido.
4. Como pessoa, quero que um workspace possa ter git na raiz ou não ter, para usar tanto um repositório quanto uma pasta que agrupa repositórios.
5. Como pessoa, quero que a raiz do workspace conte como repositório quando tiver `.git`, para que um workspace de um repositório só continue funcionando como antes.
6. Como pessoa, quero que toda pasta com `.git` dentro do workspace, fora de outro repositório, vire um repositório do workspace, para não precisar cadastrar cada um.
7. Como pessoa, quero que repositórios em pastas de agrupamento, como `acme/clients/web/`, sejam encontrados, para que a organização das minhas pastas não importe.
8. Como pessoa, quero que submódulos e repositórios dentro de outro repositório não virem repositórios do workspace, para que cada pasta pertença a um repositório só.
9. Como pessoa, quero que a busca pule pastas ocultas, para não varrer caches e configurações.
10. Como pessoa, quero que um worktree git ligado (pasta com arquivo `.git`) conte como repositório, para usar worktrees que já tenho.
11. Como pessoa, quero que dois diretórios do mesmo repositório (worktrees git) sejam reconhecidos como o mesmo repositório, para que as threads deles fiquem juntas.
12. Como pessoa, quero que uma pasta sem `.git` direto nela não conte como repositório, mesmo que esteja dentro de um, como no app de referência.
13. Como pessoa, quero que usar a ação numa subpasta de um repositório que não é de nenhum workspace fique indisponível, com o motivo e a raiz do repositório, para que a interface me leve ao lugar certo em vez de falhar.
14. Como pessoa, quero que usar a ação numa subpasta de um workspace existente abra o workspace de cima, para não criar um workspace dentro de outro.
15. Como pessoa, quero que criar um workspace dentro de outro fique indisponível, com o motivo, para que a interface desabilite a ação.
16. Como pessoa, quero que cada checkout de repositório tenha o próprio marcador, para que mover um repositório interno mantenha a identidade dele.
17. Como pessoa, quero que a busca de repositórios rode toda vez que o workspace é aberto, para que um repositório clonado depois apareça.
18. Como pessoa, quero procurar repositórios de novo por uma ação explícita, para atualizar a lista sem reabrir o workspace.
19. Como pessoa, quero que um repositório cuja pasta sumiu fique indisponível, com as threads visíveis, para não perder o histórico.
20. Como pessoa, quero que abrir direto um repositório que já pertence a um workspace abra esse workspace, com o checkout do repositório, para não criar um workspace duplicado.
21. Como pessoa, quero que abrir um workspace que contém um repositório que já tinha workspace próprio adote esse repositório, com as threads e os checkouts, para juntar tudo sem perder nada.
22. Como pessoa, quero que o workspace antigo, vazio depois da adoção, deixe de existir, para não ficar com um workspace fantasma na lista.
23. Como pessoa, quero que uma thread aberta na raiz do workspace enxergue todos os repositórios, para que o agente trabalhe entre eles.
24. Como pessoa, quero que uma thread aberta num repositório enxergue só esse repositório, para limitar o agente quando eu quiser.
25. Como pessoa, quero ver os repositórios de um workspace com o caminho e a disponibilidade de cada um, para saber o que o Trama reconheceu.
26. Como pessoa, quero que o workspace e os repositórios sobrevivam a reabrir o banco, para continuar de onde parei.

## Implementation Decisions

- **Repositório no `trama-core`**: entidade nova com id (UUID v4, D20), workspace a que pertence, caminho da raiz relativo à raiz do workspace (D04) e git common dir. Um checkout pode apontar para um repositório.
- **Detecção de repositório** (E34): uma pasta é repositório quando tem `.git` direto nela, em pasta ou arquivo. Um arquivo `.git` (worktree ligado) aponta para o git dir, e o `commondir` dele leva ao common dir compartilhado. Repositório bare não conta. A detecção do M1, que sobe pelos ancestrais, passa a olhar só a própria pasta.
- **Busca no workspace** (E34, E21): percorre o workspace a partir da raiz. Pula pastas ocultas e não desce dentro de uma pasta que já é repositório. Roda a cada abertura e por uma ação explícita. Repositório já registrado cuja pasta sumiu fica indisponível.
- **Marcadores** (E20, E25, E31): a raiz do workspace ganha um marcador que diz que ela é a raiz de um workspace, com os ids do workspace e do checkout da raiz. Cada checkout de repositório ganha o próprio marcador, de checkout. O formato do marcador do M1 ganha uma versão nova e continua sendo lido. Diretório sem escrita continua identificado pelo caminho canônico, com aviso (D04).
- **Ação "abrir ou criar workspace"** (E31, E32):
  - A consulta de disponibilidade diz o que vai acontecer num diretório: abrir o workspace dele, abrir o workspace de cima, criar um workspace, ou indisponível com o motivo (dentro de um repositório sem workspace, ou workspace dentro de workspace).
  - A ação faz o que a consulta disse. Num caso indisponível, não grava nada e devolve o mesmo motivo.
  - Ela substitui o `open_dir` do M1 como porta de entrada, e o resultado diz o workspace, o checkout aberto, os repositórios e os avisos.
- **Repositório de dentro aberto direto** (E23): o Trama acha o repositório pelo marcador ou pelo git common dir e abre o workspace dele com o checkout do repositório.
- **Adoção** (E23): ao abrir um workspace, um repositório encontrado que pertence a outro workspace vai para o workspace que está abrindo, com os checkouts e as threads. O workspace antigo, que fica vazio, é apagado. Tudo numa transação `BEGIN IMMEDIATE` (D07). A `mutation_version` de cada thread movida sobe (D18).
- **Thread** (E22): continua apontando para um checkout. Na raiz, ela enxerga o workspace inteiro; num repositório, só ele.
- **Persistência**: uma migration nova (a 0006) cria a tabela de repositórios e liga os checkouts a eles.
- **Sem dependência nova**: a busca usa a biblioteca padrão.

## Testing Decisions

- Um bom teste exercita o comportamento visível pela API pública do `Db` e nunca as tabelas nem o formato do marcador.
- **Seam: API pública do `Db`**, a mesma do M1. Os testes de integração rodam em diretórios temporários e criam repositórios, worktrees e submódulos reais com o `git` CLI, como os testes de workspace do M1. Reaproveitam os helpers de `tests/common`.
- Cenários:
  - criar workspace em diretório inexistente;
  - abrir pasta sem git com repositórios em níveis diferentes;
  - raiz com git;
  - repositório aninhado e submódulo fora;
  - pasta oculta pulada;
  - worktree ligado reconhecido como o mesmo repositório;
  - subpasta de repositório indisponível com a raiz no motivo;
  - subpasta de workspace abre o de cima;
  - workspace dentro de workspace indisponível;
  - repositório aberto direto cai no workspace dele;
  - adoção com threads e checkouts;
  - repositório sumido indisponível;
  - mover um repositório interno mantém a identidade;
  - reabrir o banco.
- Os testes do M1 que dependem de subir pelos diretórios-pai mudam para a regra nova.

## Out of Scope

- Marcar uma pasta como repositório à mão.
- Workspace "virtual" com repositórios de lugares diferentes.
- Identidade de repositório pelo remote normalizado, como no app de referência: o Trama não exige remote.
- Repositório principal por thread e threads com vários checkouts.
- Interface gráfica e CLI da ação (M4 e M6).

## Further Notes

- Decisões do grill em `docs/grill/m2-grill-with-docs.md` (E15, E20–E25, E31–E35); pesquisas em `docs/research/m2-reference-workspace.md` e `docs/research/m2-reference-repositories.md`; ADR 0005.
- Vem antes do M2: as árvores do M2 num workspace com repositórios dependem dele.
