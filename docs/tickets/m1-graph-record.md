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
