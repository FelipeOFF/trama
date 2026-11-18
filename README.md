# Trama

Harness desktop local-first de agentes de codificação, em Rust. Threads persistentes em que agentes trabalham nos diretórios da pessoa.

## Crates

| Crate | Papel |
|---|---|
| `trama-core` | Tipos e regras, sem I/O: ids UUID v4, instantes em milissegundos UTC, workspaces, threads, a máquina de estados do turno, mensagens em blocos tipados e os 33 eventos de hook do Claude Code. |
| `trama-db` | Banco local em SQLite (`rusqlite` com a SQLite embarcada, API síncrona): migrations versionadas, WAL, foreign keys e mutações em `BEGIN IMMEDIATE`; abre qualquer diretório como workspace, com ou sem git, e guarda threads, turnos e o transcript. |
| `trama-llm` | Providers de modelo, assíncrono sobre tokio: o request com o transcript vai ao provider e a resposta volta aos pedaços num stream que termina concluído, cancelado ou com falha. Guarda as credenciais cifradas em `~/.trama/`, com a chave de cifra no keychain. |
| `trama-acp` | Agentes externos pelo ACP v2, assíncrono sobre tokio: sobe o processo do agente, abre uma sessão por thread no checkout montado e entrega o turno aos pedaços, em eventos externos do `trama-core`, até o fim concluído, cancelado ou com falha. |

## Desenvolvimento

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

O desenho do M1 está em `docs/plan-m1.md`, o vocabulário em `CONTEXT.md` e as decisões difíceis de reverter em `docs/adr/`.

## Licença

Código original sob `MIT OR Apache-2.0`, à sua escolha: veja `LICENSE-MIT` e `LICENSE-APACHE`.
