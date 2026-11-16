# Transcript relacional, CRDT só na árvore de arquivos

O app de referência guarda as threads num DAG de nós copy-on-write, sincronizado por CRDT entre dispositivos. No Trama, o transcript (turnos e mensagens) fica em tabelas relacionais no SQLite, e o CRDT entra só na árvore de arquivos, no M2. Sincronizar threads entre dispositivos não faz parte da fase 1, e o modelo relacional é mais simples de consultar e migrar.

## Consequences

Se a sincronização de threads entrar depois, o transcript vai precisar migrar para um histórico versionado.
