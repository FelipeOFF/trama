# Trama

Vocabulário em `CONTEXT.md`. Decisões em `docs/grill/` e `docs/adr/`.

## Integração

Ao concluir cada marco (M1, M2, …), mostre ao Felipe uma tabela com os marcos feitos e os que ainda faltam.

Até o Felipe pedir para voltar ao esquema de PR, toda tarefa termina com merge direto na `main`: o trabalho segue numa branch própria, os checks (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) passam, a branch é mergeada na `main` e a `main` vai para o GitHub com push normal, nunca force. Não abra PR.
