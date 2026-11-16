# Registro do grafo de tickets do M1

Run `3f841e05cd3947dfbf32ad34713d4d40`, spec publicada como issue #1 de `FelipeOFF/trama` (revisão `9c7c35a8…`).

## Tentativa 1 (`trama-m1-v3-tickets-1`)

`wording_rejected` antes do `jev_verify`, por `compound`:

| Critério | Probabilidade | Ação |
|---|---|---|
| `T01:ac-4` (WAL, foreign_keys e BEGIN IMMEDIATE) | 0,83 | split em dois critérios |
| `T02:ac-7` (nome padrão, renomear, ordem) | 0,81 | split em três critérios |
| `T03:ac-2` (persistência e lista padrão) | 0,84 | split em dois critérios |
| `T06:ac-3` (retomada desligada e padrão) | 0,81 | split em dois critérios |

Também foram divididos, por juntarem duas regras, `T01:ac-5` (ids e instantes) e `T03:ac-3` (`mutation_version` e
escrita recusada). O grafo não tinha sido gravado, então os critérios entram como novos, sem `criteria_lineage`.

## Tentativa 2 (`trama-m1-v3-tickets-2`): grafo gravado

`tickets_review`, revisão 69 do run, grafo `4829f09f…`, 8 tickets e 44 critérios. 137 `jev_check` e 10 `jev_verify`
(lotes de 20, com a confirmação simétrica). O `tickets_submit` teve 98 KB e passou.

72 lacunas bloqueiam:

- 44 resíduos de formulação dos critérios (`wording:<ticket>:ac-N`), saída humana.
- 5 claims `unsupported`, que pedem reparo: `coverage:29:1` (rusqlite), `coverage:37:1`, `coverage:38:1` e
  `coverage:39:1` (as três decisões de teste) e `coverage:88:1` (excluir thread e fork fora do M1).
- 23 claims `verified` abaixo do corte, com `research`: solução, prior art de testes, CRDT fora de escopo (0,80
  cravado), destino git e PRs draft, threads de checkout indisponível, sync fora da fase 1, a nota final sobre os
  documentos, `verticality` de T01, T05, T06, T07 e T08, `blockers` de T01 a T08 e `order`.

Orçamento: 12 ciclos por run, 4 gastos na spec, restam 8. Contador de rejeições do grafo: 0 de 3.

## Reparo planejado (grafo v2, `m1-graph-v2.json`)

Aplicado pelo `repair` do primeiro ciclo, sobre `coverage:29:1`. Só acrescenta critérios no fim das listas, para não
mudar a posição dos gravados:

- T01: critério do rusqlite (bundled, API síncrona); comportamento com trama-core sem I/O, base de testes (sem prior
  art), destino git local e `FelipeOFF/trama` por PRs draft, decisões do grill, plano e ADRs, e o nome "Trama" nos
  documentos de referência.
- T02 a T08: o motivo de cada bloqueio e os testes de cada ticket no comportamento.
- T02, T03 e T04: as exclusões de escopo (CRDT e merge para o M2; excluir e fork fora do M1; sync fora da fase 1).
- T04: dois critérios novos sobre as threads de um checkout indisponível.

A escolha do tema de cada ciclo fica com a pessoa: o Jev escolheu o tema certo na spec, mas com confiança 0,49, em
revisão.

## Decisões da pessoa (2026-11-16)

- Tema de todos os ciclos de pesquisa deste grafo: "decisões da pessoa no grill consolidado do M1", com o registro
  do grill como fonte.
- Aceite de resíduos dos tickets: os resíduos de formulação dos critérios e as claims `verified` abaixo do corte cujos
  ciclos terminaram. Claim `unsupported` ou contradita volta para a pessoa.

## Ciclo 1 (`trama-m1-v3-tickets-research-1`)

Claim `coverage:29:1` (rusqlite), fonte `docs/grill/m1-grill-with-docs.md`, reparo pelo grafo v2.

Resultado: fonte admitida, grafo v2 aplicado, grafo `4d8005d3…` (revisão 72 do run). Das 28 claims fracas sobraram 12,
todas `verified` e nenhuma `unsupported`: `coverage:110:1` e `coverage:110:2` (nota final sobre os documentos),
`verticality` de T01, T06, T07 e T08, `blockers` de T04 a T08 e `order`. Rejeições: 1 de 3. Ciclos usados no run: 5 de 12.

## Ciclo 2 (`trama-m1-v3-tickets-research-2`)

Claim `verticality:T08` (0,07), fonte `docs/plan-m1.md` (refeito a partir do grill consolidado), reparo pelo grafo v3
(`m1-graph-v3.json`):

- T08 (eventos de hook) entra no T01, que cria o trama-core; T07 (evolução de payload) entra no T04, que lê o transcript.
  Os critérios mudam de ticket com o mesmo texto, no fim das listas.
- T04 passa a declarar T02 como bloqueador, porque usa o checkout indisponível.
- Cada ticket ganha no comportamento o teste que demonstra o resultado de ponta a ponta; T06 explica que a retomada é uma
  operação do trama-db que o agendador do runtime vai chamar.

Resultado do ciclo 2: o filtro rejeitou o plano como fonte (`stagnation`), e o reparo v3 não entrou.

## Ciclos 3 a 10 (`research_tickets`, chave `trama-m1-v3-tickets-loop`)

Fontes por claim, no tema da pessoa: glossário para `verticality:T01` (e T08); ADR 0001 para `coverage:110:2`;
registro do grill para as demais. Os oito ciclos terminaram em `stagnation`, e o orçamento do run se esgotou. As
claims `blockers:T07`, `blockers:T08` e `order` tiveram os ciclos encerrados pelo orçamento.

## Aceite e publicação

- Revisão de origem humana com 59 resíduos (47 de formulação e 12 claims `verified`), decomposição aprovada e
  publicação delegada: `tickets_ready`, revisão 91.
- Publicação pelo cliente do Specgate: `tickets_published`, revisão 107, grafo `4d8005d3…` (versão v2, 8 tickets).

| Ticket | Issue | Bloqueado por |
|---|---|---|
| T01 Banco local versionado | #2 | — |
| T02 Abrir qualquer diretório como workspace | #3 | T01 |
| T08 Eventos de hook do Claude Code | #4 | T01 |
| T03 Threads de um workspace | #5 | T02 |
| T04 Turnos e transcript persistidos | #6 | T03 |
| T05 Fila de mensagens e enviar agora | #7 | T04 |
| T06 Turno em waiting por limite de uso | #8 | T04 |
| T07 Evolução de payload versionado na leitura | #9 | T04 |

Os bloqueios são links nativos de blocked-by do GitHub.

## Correção do T03:ac-4 (2026-11-16)

Na implementação, o T03:ac-4 saiu `unsupported`: ele pede que mutações de turnos e mensagens subam a
`mutation_version`, e turnos e mensagens só existem no T04. A pessoa escolheu corrigir o grafo dividindo o
critério (grafo v4, `m1-graph-v4.json`): T03:ac-4 fica com a mutação da thread, e T04 ganha o ac-11 com turnos
e mensagens, as duas partes declaradas como `split` do original.

- A pessoa autorizou 1 ciclo de continuação para `blockers:T04`, com a fonte `docs/research/m1-t03-ac4-dependency.md`.
  O host recusou com `continuation_scope_mismatch`: o grafo já foi publicado, e a continuação só reabre ciclos antes
  da publicação.
- Um reenvio do grafo pelo `synthesize` precisa registrar uma ação para as claims fracas da última avaliação. Para
  as 12 claims, a única ação é `research`, e o orçamento de pesquisa do run (12 ciclos) acabou.
