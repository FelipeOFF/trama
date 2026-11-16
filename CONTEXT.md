# Trama

Harness desktop local-first de agentes de codificação: threads persistentes em que agentes trabalham nos diretórios da pessoa.

## Workspace e checkouts

**Workspace**:
O que a pessoa abriu no Trama: um diretório qualquer ou um repositório git, com ou sem remote.
_Avoid_: Projeto, repositório

**Checkout**:
Um diretório concreto de um workspace onde as threads trabalham. Sem git, o workspace tem um único checkout.
_Avoid_: Worktree (fora do sentido git), pasta

## Threads e turnos

**Thread**:
Uma conversa persistente com o agente, dentro de um workspace e presa a um checkout.
_Avoid_: Conversa, sessão, chat

**Status da thread**:
O estado visível de uma thread, derivado dos seus turnos: `idle`, `running` ou `failed`.

**Turno**:
Uma rodada da thread que começa com um prompt da pessoa e termina concluída, cancelada ou com falha.
_Avoid_: Geração, rodada

**Estado do turno**:
A fase em que um turno está: `pending`, `streaming`, `completed`, `cancelled` ou `failed`. Os três últimos são finais.

**Turno aberto**:
Um turno em `pending` ou `streaming`. Uma thread tem no máximo um.

**Mensagem**:
Um item do transcript dentro de um turno, com papel `system`, `user` ou `assistant`.

**Bloco de conteúdo**:
Uma parte tipada de uma mensagem: texto, thinking, tool use ou tool result.

**Transcript**:
A sequência de turnos e mensagens de uma thread.
_Avoid_: Histórico

**Runner**:
Quem executa turnos. Na fase 1 só existe o runner local.

## Extensões

**Evento de hook**:
Um dos 33 momentos nomeados do Claude Code em que um hook pode rodar, como `PreToolUse` ou `SessionStart`.

## Referência

**App de referência**:
O app comercial baseado no Zed analisado em `~/Projects/delta/`. Nos documentos de lá ele também se chama "Trama".
_Avoid_: Trama (para o app analisado), Delta
