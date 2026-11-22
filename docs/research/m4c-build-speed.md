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

## Depois (`cba05a8`)

Os testes de integração de cada crate formam um binário (`tests/integration/main.rs`), o portão roda os testes pelo `cargo nextest` (`cargo llvm-cov nextest` com a cobertura, `cargo nextest run` com ela adiada) e as dependências de terceiros compilam sem debug info. Antes do `full`, um `cargo llvm-cov nextest --workspace --no-report -E 'none()'` pôs no sccache as dependências com as flags novas, e o `target/` voltou a ficar sem artefatos de build. O clippy não passou por esse aquecimento, por isso o `full` ainda teve faltas no sccache.

| Medição | Parede | Load (1 min) início → fim | `target/` antes → depois | `llvm-cov-target` depois | `debug` depois | sccache |
|---|---:|---|---|---:|---:|---|
| `full`, `target/` sem build | 547 s | 23,79 → 10,90 | 266 MiB → 3,8 GiB | 3,1 GiB | 363 MiB | 657 acertos, 273 faltas |
| `commit` no runtime, o primeiro depois do `full` | 397 s | 10,80 → 9,54 | 3,8 GiB → 4,4 GiB | 3,6 GiB | 405 MiB | 0 acertos, 119 faltas |
| `commit` no runtime, o segundo | 211 s | 9,32 → 9,99 | 4,4 GiB → 4,4 GiB | 3,6 GiB | 405 MiB | 0 acertos, 1 falta |
| `commit` no runtime, `defer` | 208 s | 10,69 → 11,80 | 6,4 GiB → 6,5 GiB | 3,6 GiB | 2,5 GiB | 0 acertos, 1 falta |

Etapas:

- **`full`.** Testes Python, fmt e complexidade levam 8 s; o clippy, 2 min 30 s; o `cargo llvm-cov nextest --workspace`, 6 min 16 s, dos quais 4 min 14 s de build e 99 s de testes, em 20 binários. A mutação, com o diff vazio, leva 12 s. Cobertura do workspace: 39.787/41.017 linhas (97,00%), a mesma de antes. O `llvm-cov-target` termina com 2.469 arquivos `.profraw`, um por processo, e 3,1 GiB no total.
- **`commit` no runtime.** No primeiro depois do `full`, o clippy leva 1 min 40 s, os binários auxiliares, 2 min 26 s, e o `cargo llvm-cov nextest -p trama-runtime -p trama-cli`, 2 min 24 s, dos quais 58 s de build e 74 s de testes (977 testes em 4 binários). Os auxiliares compilam o binário de integração inteiro do `trama-acp` e do `trama-mcp`, com as features só desses crates, que o sccache ainda não tinha com as flags novas. No segundo, já com eles no `llvm-cov-target`, os auxiliares levam 12 s, e os testes, 1 min 51 s, com 29 s de build e 70 s de execução.
- **`commit` com `defer`.** O clippy leva 1 min 27 s, e o `cargo nextest run -p trama-runtime -p trama-cli`, 1 min 53 s, com 33 s de build e 73 s de execução. Antes do `defer` medido, uma execução igual aqueceu o `target/debug`, como no antes.

## Comparação

| Medição | Antes | Depois |
|---|---:|---:|
| `full`: parede | 823 s | 547 s |
| `full`: etapa dos testes instrumentados menos o build (execução e relatório) | 7 min 36 s, 220 binários | 2 min 02 s, 20 binários |
| `full`: `llvm-cov-target` | 10 GiB | 3,1 GiB |
| `commit` no runtime, o primeiro depois do `full`: parede | 572 s | 397 s |
| `commit` no runtime, `defer`: parede | 490 s | 208 s |
| `target/` com os testes do workspace no perfil `test` | 16 GiB | 5,6 GiB |
| `commit` no runtime: `llvm-cov-target` depois | 11 GiB | 3,6 GiB |

O `target/` com os testes do workspace inteiro (quase todo `target/debug`) foi medido depois do `cargo test --workspace --no-run` da listagem (antes) e do `cargo nextest run --workspace` do commit `cba05a8` (depois). O depois partiu de condições piores: load de 23,79 contra 12,90 no início do `full`, e 273 faltas no sccache contra nenhuma.

Testes: 2.247 nos 20 binários de teste (10 de biblioteca, 1 do binário `trama` e 9 de integração), dos quais 45 ignorados; o nextest contou 2.202 aprovados e 45 ignorados (`skipped`). A lista normalizada (crate, arquivo de `tests/` e caminho da função) é a mesma do antes, linha a linha, em `m4c-build-speed-tests.txt`.

## O que ficou de fora

- **Execução de arquivos novos no macOS.** A primeira execução de um arquivo executável novo espera a varredura do XProtect: cerca de 0,55 s por arquivo, e mais sob carga, contra 10 ms numa segunda execução ou num `bash <arquivo>`. Os testes do `trama-hooks` escreviam e executavam um script por disparo; no binário único, o `contract::exit_two_is_ignored_where_the_claude_code_ignores_it` passava do prazo de 10 s do evento e falhava sob carga, com o `cargo test` e com o nextest. O `Bench` agora roda `bash <script>`, e os testes do crate caíram de 107 s para 3 s. Os testes do `trama-runtime`, do `trama-cli` e do `trama-acp` ainda executam scripts novos (os agentes falsos de `tests/common/agent.rs`, os hooks de `config_instruction_hooks`, `compact_model_hooks`, `turn_end_hooks`, `skill_hooks` e `mcp_secrets`, os pacotes de `install`) e somam a maior parte do tempo de teste: no `cargo nextest run --workspace` do commit `cba05a8`, os testes do runtime somam 1.382 s de execução, de cerca de 1.830 s do workspace. Eles passam, mas trocar a execução direta por `bash <script>` ali muda o comando que o runtime recebe e pede um ticket próprio.
- **Build do binário único.** Um binário de 60 módulos compila num processo do rustc, em vez de 60 em paralelo. No `full`, o build dos testes instrumentados foi de 3 min 03 s para 4 min 14 s, com o load mais alto e as faltas do sccache; não separei as duas causas. No commit do runtime, o build caiu de 1 min 22 s para 58 s e, no segundo commit, para 29 s.
- **Binários auxiliares.** O portão compila o binário de integração inteiro do dono do auxiliar (`trama-acp`, `trama-mcp`) com as features só dele. Uma vez no `target/`, o passo leva segundos.
- **Mutação pelo nextest.** O `cargo-mutants` roda com `--test-tool nextest`, mas as medições tiveram o diff vazio, sem nenhum mutante. A opção foi conferida no `cargo mutants --help`, não numa execução com mutantes.
- **Doctests.** O workspace não tem nenhum, e o nextest não os roda. Um doctest novo pede um `cargo test --doc` no portão.
- **`.cargo/config.toml`.** Nenhuma mudança: a debug info das dependências mudou no `Cargo.toml`, num `[profile.dev.package."*"]` que vale sobre o `debug = "line-tables-only"` do config e que o perfil `test` herda. A cobertura não depende da debug info (o mapa de cobertura vai em seções próprias do binário), e os crates do workspace mantêm a do config.
