# Trama — vocabulário

Termos do domínio usados em specs, tickets e código.

| Termo | Significado |
|---|---|
| Trama | Este projeto: harness desktop local-first de agentes de codificação, em Rust, sob `MIT OR Apache-2.0`. |
| App de referência | O app analisado em `~/Projects/delta/`, baseado no Zed. Nos documentos de lá ele também se chama "Trama"; aqui ele é sempre "app de referência". |
| Workspace | Um diretório que a pessoa abriu no Trama. Qualquer diretório serve; git e remote são opcionais. |
| VCS | O controle de versão detectado no workspace: `none` ou `git`. |
| Thread | Uma conversa persistente com o agente dentro de um workspace. Tem título, status, arquivamento e `mutation_version`. |
| Turno (turn) | Uma rodada da thread: começa com o prompt da pessoa e termina concluído, cancelado ou com falha. |
| Turno aberto | Turno em `pending` ou `streaming`. Uma thread tem no máximo um. |
| Mensagem | Um item do transcript dentro de um turno, com papel (`system`, `user`, `assistant`) e blocos de conteúdo. |
| Bloco de conteúdo | Parte tipada de uma mensagem: texto, thinking, tool use ou tool result. |
| Transcript | A sequência de turnos e mensagens de uma thread. |
| Runner | Quem executa turnos. Na fase 1 só existe o runner local. |
| `mutation_version` | Contador por thread que sobe a cada mutação persistida dela, dos seus turnos ou das suas mensagens. Uma escrita sobre versão desatualizada é recusada como conflito. |
| Migration | Mudança versionada do schema SQLite, aplicada ao abrir o banco. A versão fica em `PRAGMA user_version`. |
| Banco mais novo | Banco SQLite cuja versão de schema (`schema_version`) é maior que a última migration conhecida pelo binário que o abre; acontece quando uma versão mais nova do app já gravou nele. |
| Evolução de snapshot | Atualização de um payload gravado numa versão antiga do formato, feita na leitura por passos puros e regravada depois. Não é a timeline do CRDT. |
| Evento de hook | Um dos 33 nomes de evento do Claude Code (`PreToolUse`, `SessionStart`…). O M1 só reserva os tipos; o motor entra no M4b. |
| Marco | Etapa da fase 1: M1 (core + db), M2 (sync), M3 (llm), M4 (cli), M4b (hooks), M5 (prompt cache + redaction), M6 (ui). |
