# Automerge para a árvore de arquivos

A árvore de um checkout é um documento versionado com linhas do tempo que nascem de um fork e se mesclam de volta, como as timelines do app de referência. O Automerge tem fork, merge e diff entre heads nativos, e cada mudança carrega uma mensagem, o que serve ao blame que distingue agente de pessoa mais adiante. Por isso a árvore usa o Automerge.

## Considered Options

- yrs (Yjs em Rust): mais rápido e com GC automático de tombstones, mas o GC apaga o histórico de que o diff e o merge entre linhas do tempo precisam, e versões antigas só existem com o GC desligado.
- CRDT próprio, como o do app de referência: controle total, mas meses de trabalho antes do primeiro merge confiável.

## Consequences

O Automerge não descarta histórico. O GC de tombstones vira uma compactação explícita num epoch novo, determinística para que instâncias com o mesmo estado gerem o mesmo documento, e só roda quando todas as linhas do tempo vivas estão no mesmo estado (E07, E16).
