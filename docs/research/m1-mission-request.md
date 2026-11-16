# Pedido da pessoa que define o M1

Recorte literal do pedido que abriu a entrega do Trama, em 2026-11-16. Só os trechos que definem
o M1 e as regras de entrega. A instrução sobre o decompilado foi corrigida depois pela pessoa
(ADR 0001) e não entra aqui.

## Arquitetura alvo (workspace Cargo)

- trama-core: entidades (Thread, Message, Turn, Runner), estado, snapshot_evolution com mutation_version
- trama-db: camada SQLite (rusqlite ou sqlx) com schema_version + migrations

## Marcos (cada marco termina em commit e `cargo test` verde)

M1: trama-core + trama-db — thread com mensagens/turnos persistidos, migrations funcionando

## Regras

- Rust estável, edition 2021+, warnings limpos, `cargo clippy` sem erros
- Testes unitários por crate; testes de integração para sync (cenário: duas instâncias mesclam edits concorrentes)
- Não adicione dependência sem justificar em 1 linha no commit

## Pedidos de usabilidade

1. Não quero que seja necessário um repositório remoto conectado para abrir um projeto, isso porque o user pode ja ter um diretório em que ele trabalha como workspace, e ele pode querer abrir nesse diretório.
2. Precisamos ter hooks no sistema, onde terá que ter os mesmos hooks que tem no claude code. Isso para plugins e skills
