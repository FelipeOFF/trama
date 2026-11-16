# Trama

Harness desktop local-first de agentes de codificação: threads persistentes em que agentes trabalham nos diretórios da pessoa.

## Workspace e checkouts

**Workspace**:
O que a pessoa abriu no Trama: um diretório qualquer ou um repositório git, com ou sem remote.
_Avoid_: Projeto, repositório

**Checkout**:
Um diretório concreto de um workspace onde as threads trabalham. Sem git, o workspace tem um único checkout.
_Avoid_: Worktree (fora do sentido git), pasta

**Checkout indisponível**:
Um checkout cujo caminho registrado não existe mais. Suas threads continuam visíveis, mas não aceitam prompt até a pessoa abrir o checkout no caminho novo.

**Marcador do checkout**:
A identidade local que o Trama grava na pasta `.trama/` de um checkout, para reconhecê-lo depois de movido.
_Avoid_: Lockfile, arquivo de projeto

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
A fase em que um turno está: `pending`, `streaming`, `waiting`, `completed`, `cancelled` ou `failed`. Os três últimos são finais.

**Turno aberto**:
Um turno em `pending`, `streaming` ou `waiting`. Uma thread tem no máximo um.

**Fila**:
As mensagens que a pessoa enviou durante um turno aberto e que o agente ainda não leu.
_Avoid_: Buffer, mensagens pendentes

**Enviar agora**:
A ação explícita que cancela o turno aberto e abre um turno novo com a mensagem.
_Avoid_: Interromper, forçar envio

**Retomada automática**:
A volta de um turno em `waiting` a `streaming` no horário em que o limite de uso do provider se renova.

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
