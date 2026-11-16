# Registro da implementação do M1

Delivery `trama-m1-delivery`, run `3f841e05cd3947dfbf32ad34713d4d40`, repositório `FelipeOFF/trama`, base `main`.

Checks declarados no manifesto da entrega:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`

## T01 — Banco local versionado do Trama (#2)

- Reservado com `implementation_begin` antes do trabalho (implementação `9f341726…`).
- Branch `feat/versioned_local_db`, worktree `../trama-wt/feat/versioned_local_db`, commits `3c063bd` (T01) e
  `17b2b35` (restaura `.DS_Store` no `.gitignore`, que o primeiro commit tinha sobrescrito).
- Checks: os três passaram no commit `17b2b35`; 18 testes (8 do trama-core, 3 unitários e 7 de integração do
  trama-db).
- Verificação (`jev_verify`, base `confidence_policy`, sem calibração): os 9 critérios `verified`, nenhum
  `unsupported` ou contradito.

| Critério | Confiança | Acima do corte |
|---|---|---|
| ac-1 banco novo cria o schema e grava a versão | 0,77 | não |
| ac-2 banco antigo migra e preserva dados | 0,72 | não |
| ac-3 schema mais novo recusado, arquivo intacto | 0,89 | sim |
| ac-4 WAL e foreign_keys | 0,85 | sim |
| ac-5 mutação em BEGIN IMMEDIATE | 0,88 | sim |
| ac-6 ids UUID v4 em BLOB de 16 bytes | 0,89 | sim |
| ac-7 instantes em ms UTC | 0,94 | sim |
| ac-8 clippy e test verdes | 0,73 | não |
| ac-9 rusqlite bundled e API síncrona | 1,00 | sim |

- Resultado: `verification_gate_closed`. Sem autorização humana dos drafts, o cliente exige todos acima do corte; com
  ela, bastam critérios `verified`. A delegação não inclui `draft_pr`, então o draft espera a pessoa.
- No ac-8, o cliente nomeia cada check pelo primeiro termo do comando, e os três aparecem como `cargo` na evidência.
- Fronteira: só T01. T02 e T08 começam quando o T01 tiver um draft verificado.

Depois da autorização da pessoa: a `main` foi para o GitHub, e o draft do T01 abriu como PR #10
(`feat/versioned_local_db` → `main`). Sem o contexto extra da verificação automática, os 9 critérios saíram
`verified` com confiança de 0,91 a 1,00.

## T08 — Eventos de hook do Claude Code (#4)

Empilhado sobre o draft do T01. Branch `feat/claude_code_hook_events`, commit `caf070e`. `HookEvent` com os 33
eventos na ordem do Claude Code 2.1.325, conversão de e para texto e erro tipado para nome desconhecido. Checks
verdes. Draft: PR #11 (→ `feat/versioned_local_db`).

## T02 — Abrir qualquer diretório como workspace (#3)

Empilhado sobre o draft do T01. Branch `feat/open_any_directory`, commit `b148f5a`. Migration 0002, marcador
`.trama/checkout.local.json` fora do git, git common dir lido sem o binário, pasta movida, cópia, diretório sem
escrita, checkout indisponível, nome padrão, renomeação e ordem. Dependências novas: `serde` e `serde_json`
(marcador em JSON). Checks verdes, 40 testes. Draft: PR #12 (→ `feat/versioned_local_db`).

## T03 — Threads de um workspace (#5): parado

Empilhado sobre o draft do T02. Branch `feat/workspace_threads`, commit `53e6c12`. Migration 0003, criar, listar,
renomear, arquivar e desarquivar, `mutation_version` com `UPDATE … WHERE mutation_version = ?` e `Conflict`.
Checks verdes, 47 testes.

Verificação: ac-1, ac-2, ac-3 e ac-5 `verified` (1,00); **ac-4 `unsupported` (0,70)**. O ac-4 exige que mutações
de turnos e de mensagens subam a `mutation_version`, mas turnos e mensagens só existem no T04, que depende do T03.
É um defeito do grafo: o critério depende de trabalho de um ticket posterior. Com uma claim `unsupported` o
draft não abre, e T04, T05, T06 e T07 ficam sem caminho, porque cada um espera um draft verificado do bloqueador.
