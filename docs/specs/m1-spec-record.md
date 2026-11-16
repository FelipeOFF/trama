# Spec M1 — registro

Run do grill: `90832cf11e2745eab104ca871008a1e5`. Rascunho: `docs/specs/m1-spec-draft.json`. Pesquisa: `docs/research/m1-reference-app.md`, `docs/research/m1-public-docs.md`, `docs/research/m1-reference-behavior.md`. Vocabulário: `CONTEXT.md`.

## Tentativa 1 (2026-11-16) — recusada no cliente

`SpecClient.synthesize` sobre a revisão 18 do run devolveu `wording_rejected` antes do `spec_submit`: 15 das 25 decisões passaram de 0,80 em `beyond_sources`, `outside_grill`, `compound` ou `ambiguous`, porque traziam detalhes que o grill não decidiu. Nada foi gravado no host, então nenhuma decisão tinha original: as correções voltam como decisões novas, sem `decision_lineage`.

| Decisão recusada | next_actions | Ação | Motivo |
|---|---|---|---|
| `workspace_vcs_detection` | reformulate, split | reformulate → `workspace_git_detection` | texto preso à opção aprovada em `workspace-open` |
| `workspace_unique_root` | new_grill_question | new_grill_question → `workspace-identity` | regra de identidade que o grill não decidiu; a pessoa pediu a referência do app analisado |
| `ids_uuidv7` | new_grill_question | removida da spec | detalhe de implementação; fica no plano |
| `schema_migrations` | reformulate, split | split → `schema_version`, `migrations_on_open` | `compound` e fora das fontes |
| `schema_too_new` | reformulate, split | new_grill_question → `schema-newer-db`, decisão `schema_newer_refused` | comportamento visível que o grill não decidiu |
| `essential_tables` | reformulate, split | reformulate → `persisted_entities` | texto do objetivo do run |
| `thread_record` | reformulate, split | removida da spec | lista de campos é detalhe de implementação |
| `turn_states` | reformulate, split | new_grill_question → `turn-lifecycle`; split → `turn_states_set`, `turn_transitions`, `turn_terminal` | ciclo de vida que o grill não decidiu; opção composta |
| `one_open_turn` | reformulate, split | new_grill_question → `open-turns-per-thread` | a pessoa pediu a referência do app analisado |
| `turn_record` | reformulate, split | removida da spec | detalhe de implementação |
| `immediate_transactions` | reformulate, split | removida da spec | detalhe de implementação; a atomicidade segue de `optimistic_writes` |
| `sqlite_pragmas` | reformulate, split | removida da spec | detalhe de implementação |
| `evolution_errors` | reformulate, split | removida da spec | detalhe de implementação |
| `local_runner` | reformulate, split | removida da spec | coberta por `persisted_entities` |
| `delivery_branch` | reformulate, split | reformulate → `delivery_destination` | texto da opção aprovada em `code-destination` |

## Decisões novas do grill (mesmo run, reaberto)

| Pergunta | Opção | Origem |
|---|---|---|
| `schema-newer-db` | `refuse-untouched` | human (Jev: mesma opção, 1,00) |
| `turn-lifecycle` | `five-states` | human (Jev: mesma opção, 0,99) |

## Tentativas 2 a 6 (2026-11-16)

| Tentativa | Resultado | Ação |
|---|---|---|
| 2 | `wording_rejected` em 5 decisões (`schema_newer_refused`, `transcript_relational`, `prompt_preempts_turn`, `mutation_version_per_thread`, `delivery_destination`) | reformulate nas quatro primeiras; `delivery_destination` foi para as notas, porque não é decisão de implementação |
| 3 | `wording_rejected` em 4 (`schema_newer_refused`, `transcript_relational`, `message_blocks`, `snapshot_evolution`) | reformulate; `snapshot_evolution` dividida em `snapshot_evolution` e `snapshot_rewrite`; termo "banco mais novo" definido no CONTEXT.md |
| 4 | `wording_rejected` em 2 (`sqlite_rusqlite`, `message_blocks`) | reformulate pelo texto das opções do grill |
| 5 | `decision_mismatch` no host | `decision_ids` passou a citar os ids de turno das decisões ativas |
| 6 | spec gravada: `spec_review`, revisão do run 28, spec `079e503d…` | — |

A checagem de formulação oscila perto do corte: decisões que passaram numa tentativa cruzaram 0,80 na seguinte sem mudança de texto.

## Pesquisa

- `fidelity:problem`: ciclo reservado com a fonte `docs/research/m1-repo-state.md` (listagem da main publicada). Parou em `topic_selection_required`: a escolha do tema ficou para uma pessoa. O reparo previsto tira `cargo fmt` da solução, porque nenhuma fonte o cita.
- `fidelity:solution`: ciclo ainda não aberto.

## Estado em 2026-11-16 (fim da invocação)

- Spec `079e503d…` em `spec_review`, revisão do run 34, não publicada.
- A pessoa escolheu o tema "estado do repositório" e aceitou os resíduos. O aceite ainda não foi registrado no host porque não cobriria todas as lacunas.
- `fidelity:problem`: ciclos encerrados (`evidence_gate_closed`), agora `verified` aceitável como resíduo.
- `fidelity:solution`: pesquisa terminou em `contradiction` (a listagem atual sem crates foi lida como desmentido de "o M1 vai entregar dois crates"). Saída `human_decision`: claim contradita não entra como resíduo.
- Exceção para a pessoa: reprovar a spec (`spec_reject`) para reenviá-la com a solução reescrita (o workspace Cargo será criado; sem `cargo fmt`), ou trazer uma fonte nova que sustente a solução para outro ciclo.
