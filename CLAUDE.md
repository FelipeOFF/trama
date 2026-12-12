# Trama

Vocabulário em `CONTEXT.md`. Decisões em `docs/grill/` e `docs/adr/`.

## Integração

Ao concluir cada marco (M1, M2, …), mostre ao Felipe uma tabela com os marcos feitos e os que ainda faltam.

Até o Felipe pedir para voltar ao esquema de PR, toda tarefa termina com merge direto na `main`: o trabalho segue numa branch própria, os checks (`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace`, rodados pelo `scripts/checks.sh`) passam, a branch é mergeada na `main` e a `main` vai para o GitHub com push normal, nunca force. Não abra PR.

## Builds e portão

A máquina tem 8 núcleos, 16 GB de RAM e pouco disco. Estas regras valem para quem implementa e para quem orquestra:

- **Portão por crate afetado.** No modo `commit`, o `scripts/quality.py` valida só os crates afetados pelo staged. Entram:
  - os crates tocados;
  - os crates que dependem deles, de forma direta ou transitiva (dependências normais, de build e de dev);
  - os crates que embutem ou leem um arquivo tocado, como o `settings.schema.json` e o `docs/settings.md`.

  Um commit só de documentação ou de `scripts/` não compila nada. O `Cargo.toml` e o `Cargo.lock` da raiz, o `.cargo/`, os configs de lint e fmt e qualquer arquivo não classificado validam o workspace inteiro. O modo `full` e `QUALITY_SCOPE=workspace` validam sempre o workspace inteiro. Os checks do workspace inteiro da seção Integração continuam valendo antes de cada merge na `main`. A regra completa está no `README.md`.
- **Cobertura no fim do ticket.** Os commits do meio de um ticket usam `QUALITY_COVERAGE=defer`: os testes rodam sem a instrumentação do `llvm-cov`. O último commit do ticket, normalmente o merge da ponta da integração (`git merge --no-ff --no-commit` e depois `git commit`; o `pre-merge-commit` roda o portão num merge que commita sozinho, mas sem a base), roda com `QUALITY_COVERAGE_BASE=feat/<integração>` e mede a cobertura sobre tudo o que o ticket mudou. Um merge nunca adia a cobertura.
- **`sccache`.** As worktrees em `~/Projects/trama-wt/` usam o `~/Projects/trama-wt/.cargo/config.toml`, que fica fora do git e vale para todas elas. Ele desliga o cache incremental, usa `debug = "line-tables-only"` e põe o `sccache` como `rustc-wrapper`. O cache fica em `~/Projects/trama-wt/.sccache`, limitado a 6 GiB. Não suba o servidor do `sccache` à mão: um `sccache --show-stats` sem as variáveis sobe o servidor com a pasta e o limite padrão. Para ver as estatísticas, rode `SCCACHE_DIR=~/Projects/trama-wt/.sccache sccache --show-stats`.
- **Disco e frentes paralelas.** O portão recusa commit com menos de 10 GiB livres e, com menos de 15 GiB, apaga o `target/llvm-cov-target` da worktree antes de compilar.
  - Uma worktree compila por vez, porque o build do app com os crates do Zed é bem maior (L22 do grill do M6). Com 4 worktrees compilando juntas, o load chegou perto de 50 nos 8 núcleos e o swap encheu (22,7 de 23,5 GB), e cada commit passou a levar de 30 a 50 minutos.
  - Um ticket novo reaproveita uma worktree com build pronto: crie a branch dele a partir da ponta da integração na mesma worktree, em vez de abrir uma nova. Uma worktree sem build e sem uso é removida.
- **Checks uma vez por árvore.** Os 3 checks do workspace rodam pelo `scripts/checks.sh`, nunca à mão. Ele grava em `target/checks/` cada árvore de git limpa que passou, e uma chamada depois, sobre a mesma árvore, só informa o resultado anterior. Quem implementa roda o script uma vez, no fim do ticket. Quem revisa e quem integra rodam o script, e ele só compila se a árvore mudou desde então. Durante o TDD, rode só os testes do que mudou (`cargo nextest run -p <crate> -E 'test(...)'`); os crates afetados ficam com o portão de cada commit. `CHECKS_FORCE=1` repete os checks numa árvore que já passou.
- **Cobertura só pelo portão.** Ninguém roda `cargo llvm-cov` à mão. Para ver a cobertura do ticket, leia o `diff-sem-cobertura.txt` e o `resultado.md` da última execução do portão com `QUALITY_COVERAGE_BASE`, em `target/quality/`. Um revisor que muda código mede de novo no próprio último commit, com a mesma base.
- **Limpeza de disco só pelo portão.** O portão já apaga o `target/llvm-cov-target` abaixo de 15 GiB. Não apague o `target/debug` nem o `target/llvm-cov-target` por conta própria acima de 12 GiB livres: cada remoção obriga o próximo build a refazer os crates do Zed.
- **Um binário de testes por crate.** Os testes de integração de cada crate formam um binário só, `tests/integration/main.rs`, e rodam pelo `cargo nextest`, um processo por teste. Um arquivo de teste novo entra em `tests/integration/` com um `mod` no `main.rs`; não crie arquivo solto em `tests/`, que vira outro binário. A regra completa está no `README.md`.
- **Testes sem prazo curto fixo.** Um teste espera uma condição observável, como um evento, um arquivo ou uma linha completa. O prazo serve só de limite para declarar falha e precisa ser folgado o bastante para a máquina carregada. Um teste que falha sob carga e passa quando roda sozinho é um defeito do teste: corrija o teste, em vez de repetir o commit até passar.

## App de referência

O decompilado em `~/Projects/delta/decompiled/` é só referência de comportamento (ADR 0001). Para achar quem chama uma função, use o grafo de chamadas, só leitura:

```sh
sqlite3 -readonly ~/Projects/delta/.code-review-graph/graph.db \
  "SELECT source_qualified FROM edges WHERE target_qualified='<último trecho do nome>' AND kind='CALLS'"
```

Use igualdade exata no nome: `LIKE '%…'` varre o banco inteiro (~36 s). O grafo guarda só o último trecho do nome de cada chamada, então nomes genéricos como `drop` trazem milhares de callers.

<important if="you are about to ask Felipe a grill question (grill-with-docs, grilling) or propose a recommended answer for one">

Antes de cada pergunta de grill, confira como o app de referência faz: as notas de `docs/research/` e, se elas não cobrirem, o decompilado e o grafo de chamadas, com um subagente quando a busca for longa. A pergunta diz o que a referência faz, com a fonte, e onde a proposta diverge dela. Se a referência não tiver o comportamento, diga que não achou.
</important>

## Settings

Toda configuração do Trama, a que existe e a que vier, fica nos arquivos JSON de settings (da instância e do workspace), para que o agente possa ler e editar o Trama pela pessoa. Nenhuma configuração mora só no banco, numa variável de ambiente ou numa constante. Uma setting nova entra documentada no mesmo commit: chave, tipo, padrão, escopo e efeito. A lista de configurações da referência sai do decompilado, onde elas ficam dentro do programa e não num arquivo.

## Divisão de trabalho

Um ticket também pode ir de ponta a ponta com `autospec run -a "<ticket>"`, na worktree com build: o Claude faz spec, plano, tarefas e implement, e a última fase do `tasks.yaml` roda a revisão do Codex (ou do Kimi), valida e integra (PRIN-013 da `.autospec/constitution.yaml`; uso em `docs/autospec.md`). As regras abaixo valem igual dentro desse fluxo.

- O Claude implementa e testa cada ticket, com TDD. O Codex revisa o diff de cada ticket antes do merge na integração e corrige o que achar; um achado que muda uma decisão do grill volta para o Felipe.
- Qualidade de código vai para o Codex: correções de achados de revisão, testes, lint, cobertura e complexidade. Rode com `codex exec -m gpt-6.2-sol -s danger-full-access -c approval_policy=never -C <worktree> -o <resultado.md> - < <briefing.md>`, numa worktree própria, com o briefing completo no arquivo (o Codex tem permissão total na worktree e não pede confirmação). Os commits dele levam `Co-Authored-By: Codex <noreply@openai.com>` e nunca id, URL ou caminho de sessão.
- Enquanto o Codex estiver sem cota, o papel dele fica com o Kimi K2.8 local (`kimi-code/kimi-for-coding`, mostrado como "K2.8 Preview"): `cd <worktree> && kimi -m kimi-code/kimi-for-coding -p "$(cat <briefing.md>)" > <log> 2>&1`, e `kimi -c -p "Continue de onde parou."` quando ele parar no limite de passos. No modo `-p` ele roda as tools sem pedir confirmação. Os commits dele levam `Co-Authored-By: Kimi K2.8 <noreply@moonshot.ai>`; a linha "To resume this session" que o CLI imprime traz o id da sessão e nunca entra em commit, PR ou issue.
- Todo briefing de revisão, do Codex ou do Kimi, aponta o decompilado (`~/Projects/delta/decompiled/`), as notas de `docs/research/` e o grafo de chamadas, para o revisor conferir o comportamento da referência antes de decidir um achado.
- Os tickets e o fluxo das tarefas (grill, spec, tickets, implementação e merges) ficam com o Claude.
