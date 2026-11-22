# Build e testes do workspace: antes e depois do #101

Medição do portão (`scripts/quality.py`) antes e depois do ticket #101, que junta os testes de integração de cada crate num binário, roda os testes pelo `cargo nextest` e tira a debug info das dependências de terceiros. A máquina tem 8 núcleos, 16 GB de RAM e outras sessões abertas, por isso cada medição registra o load average.

## Método

- **Lugar.** Worktree `~/Projects/trama-wt/feat/secret_vault`, com o `~/Projects/trama-wt/.cargo/config.toml` de sempre: sem cache incremental, `debug = "line-tables-only"` nos perfis `dev` e `test` e o `sccache` como `rustc-wrapper` (cache em `~/Projects/trama-wt/.sccache`, 6 GiB). Rust 1.90.0, `cargo-llvm-cov` 0.9.1, `cargo-nextest` 0.9.128, `CARGO_BUILD_JOBS=4` (o padrão do portão).
- **Antes.** Commit `6200edd` da `main` (o merge do M4b).
- **Tempo.** O tempo de parede de `python3 scripts/quality.py <modo>` rodado à mão, sem commitar. A duração de cada etapa sai do horário de escrita dos logs em `target/quality/<data-hora>/` e da linha `Finished` do cargo.
- **Tamanho.** `du -sh` do `target/` inteiro (com os relatórios em `target/quality/`), do `target/llvm-cov-target` e do `target/debug`, antes e depois de cada execução.
- **sccache.** Estatísticas zeradas antes de cada execução e lidas no fim. Nas duas medições o cache estava quente com as dependências.
- **Sequência.** Cada lado mede, nesta ordem:
  1. `full` a partir de um `target/` sem artefatos de build;
  2. `commit` com uma linha de comentário nova staged em `crates/trama-runtime/src/lib.rs`, logo depois do `full`, com o `llvm-cov-target` quente. O escopo é o `trama-runtime` e o dependente `trama-cli`, e os binários auxiliares do `trama-acp` e do `trama-mcp` entram antes dos testes;
  3. o mesmo `commit` com `QUALITY_COVERAGE=defer` e o `target/debug` quente. A linha de comentário muda a cada execução, para o runtime e o CLI recompilarem.
- **Testes.** A lista sai dos próprios binários do libtest (`<binário> --list` e `--list --ignored`, sem rodar nenhum teste), a partir do `cargo test --workspace --no-run`. Um teste é identificado pelo crate, pelo arquivo de `tests/` (ou pelo alvo da unidade) e pelo caminho da função.

## Antes (`6200edd`)

| Medição | Parede | Load (1 min) início → fim | `target/` antes → depois | `llvm-cov-target` depois | `debug` depois | sccache |
|---|---:|---|---|---:|---:|---|
| `full`, `target/` sem build | 823 s | 12,90 → 7,33 | 1,1 GiB → 12 GiB | 10 GiB | 404 MiB | 930 acertos, 0 faltas |
| `commit` no runtime | 572 s | 6,03 → 15,50 | 12 GiB → 13 GiB | 11 GiB | 449 MiB | 111 acertos, 12 faltas |
| `commit` no runtime, `defer` | 490 s | 10,59 → 6,92 | 9,1 GiB → 9,3 GiB | — | 8,0 GiB | 0 acertos, 1 falta |

Etapas:

- **`full`.** Testes Python, fmt e complexidade levam 11 s; o clippy do workspace, 2 min 41 s; o `cargo llvm-cov --workspace`, 10 min 39 s, dos quais 3 min 03 s de build. Os 220 binários de teste somam 207 s de execução declarada pelo libtest; o resto é o lançamento de cada binário e o relatório. A mutação, com o diff vazio, leva 12 s. Cobertura do workspace: 39.787/41.017 linhas (97,00%).
- **`commit` no runtime.** O clippy leva 1 min 56 s; os binários auxiliares, 39 s; o `cargo llvm-cov -p trama-runtime -p trama-cli`, 6 min 50 s, dos quais 1 min 22 s de build, com 89 binários e 129 s de execução declarada. Cobertura dos crates afetados: 17.059/17.449 (97,76%).
- **`commit` com `defer`.** O clippy leva 1 min 23 s, e o `cargo test -p trama-runtime -p trama-cli --tests`, 6 min 38 s, com 50 s de build e 194 s de execução declarada nos 89 binários. Uma execução igual, sem recompilar o runtime, levou 203 s. A primeira execução do `defer`, com o `target/debug` vazio, parou no vigia de disco (menos de 20 GiB livres): o `llvm-cov-target` (11 GiB) e o `target/debug` (5,8 GiB) estavam no disco ao mesmo tempo.

Testes: 2.247 nos 220 binários de teste, dos quais 45 ignorados, listados em `m4c-build-speed-tests.txt`. O portão contou 2.202 aprovados e 45 ignorados. Nenhum doctest: o único bloco de código na documentação dos crates é um bloco `text`, em `crates/trama-acp/src/install/mod.rs`.
