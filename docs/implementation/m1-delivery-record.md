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
