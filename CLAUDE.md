# Trama

Vocabulário em `CONTEXT.md`. Decisões em `docs/grill/` e `docs/adr/`.

## Integração

Ao concluir cada marco (M1, M2, …), mostre ao Felipe uma tabela com os marcos feitos e os que ainda faltam.

Até o Felipe pedir para voltar ao esquema de PR, toda tarefa termina com merge direto na `main`: o trabalho segue numa branch própria, os checks (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) passam, a branch é mergeada na `main` e a `main` vai para o GitHub com push normal, nunca force. Não abra PR.

## App de referência

O decompilado em `~/Projects/delta/decompiled/` é só referência de comportamento (ADR 0001). Para achar quem chama uma função, use o grafo de chamadas, só leitura:

```sh
sqlite3 -readonly ~/Projects/delta/.code-review-graph/graph.db \
  "SELECT source_qualified FROM edges WHERE target_qualified='<último trecho do nome>' AND kind='CALLS'"
```

Use igualdade exata no nome: `LIKE '%…'` varre o banco inteiro (~36 s). O grafo guarda só o último trecho do nome de cada chamada, então nomes genéricos como `drop` trazem milhares de callers.

## Divisão de trabalho

- Qualidade de código vai para o Codex: correções de achados de revisão, testes, lint, cobertura e complexidade. Rode com `codex exec -m gpt-6-astra -s danger-full-access -c approval_policy=never -C <worktree> -o <resultado.md> - < <briefing.md>`, numa worktree própria, com o briefing completo no arquivo (o Codex tem permissão total na worktree e não pede confirmação). Os commits dele levam `Co-Authored-By: Codex <noreply@openai.com>` e nunca id, URL ou caminho de sessão.
- Os tickets e o fluxo das tarefas (grill, spec, tickets, implementação e merges) ficam com o Claude.
