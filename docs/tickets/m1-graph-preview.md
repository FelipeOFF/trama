# Grafo de tickets do M1 (rascunho)

Spec: issue #1 de FelipeOFF/trama, revisão `9c7c35a8…`, run v3 `3f841e05…`.
Todos os tickets são de `FelipeOFF/trama`. Os blocked-by viram links nativos do GitHub na publicação.

| Ticket | Título | Bloqueado por |
|---|---|---|
| T01 | Banco local versionado do Trama | — |
| T02 | Abrir qualquer diretório como workspace | T01 |
| T03 | Threads de um workspace | T02 |
| T04 | Turnos e transcript persistidos | T03 |
| T05 | Fila de mensagens e enviar agora | T04 |
| T06 | Turno em waiting por limite de uso | T04 |
| T07 | Evolução de payload versionado na leitura | T04 |
| T08 | Eventos de hook do Claude Code | T01 |

## T01: Banco local versionado do Trama

**Bloqueado por:** nenhum (começa já)

O workspace Cargo do Trama passa a ter o trama-core e o trama-db, sob MIT OR Apache-2.0, sem crates do Zed sob GPL e com código original: o decompilado do app de referência é só referência de comportamento. Abrir o banco cria ou migra o schema e guarda a versão do schema no próprio banco; um banco de versão mais nova é recusado sem alteração. Os testes de cada ticket exercitam só a API pública do trama-core e do trama-db.

- [ ] Abrir um arquivo de banco inexistente cria o schema atual e grava a versão do schema no próprio banco.
- [ ] Abrir um banco de versão anterior aplica as migrations pendentes e preserva os dados existentes.
- [ ] Abrir um banco cuja versão de schema é maior que a do binário falha com erro tipado e deixa o arquivo intacto.
- [ ] Toda conexão usa journal WAL e foreign_keys ligadas, e toda mutação roda numa transação BEGIN IMMEDIATE.
- [ ] Os ids são UUID v4 guardados em BLOB de 16 bytes, e os instantes são milissegundos inteiros desde a época Unix, em UTC.
- [ ] cargo clippy --workspace --all-targets -- -D warnings e cargo test --workspace passam verdes.

## T02: Abrir qualquer diretório como workspace

**Bloqueado por:** T01

A pessoa abre como workspace qualquer diretório existente, com ou sem git e sem remote. O Trama grava em .trama um marcador local, ignorado pelo git, com os ids do workspace e do checkout, e reconhece um diretório primeiro pelo marcador e depois pelo git common dir. Um workspace agrupa checkouts; sem git, tem um único checkout, o próprio diretório. Os caminhos de arquivo que o Trama guardar são relativos à raiz do checkout.

- [ ] Abrir um diretório sem git nem remote cria um workspace com um único checkout e grava o marcador ignorado pelo git.
- [ ] Abrir de novo o mesmo diretório, ou esse diretório movido para outro caminho, reconhece o workspace pelo marcador e só atualiza o caminho do checkout.
- [ ] Abrir outro worktree do mesmo repositório git o reconhece pelo git common dir e o agrupa no mesmo workspace, como outro checkout.
- [ ] Uma cópia de checkout cujo original ainda existe com o mesmo marcador ganha ids novos.
- [ ] Num diretório sem permissão de escrita, o checkout é identificado pelo caminho canônico e a abertura devolve um aviso para a pessoa.
- [ ] Um checkout cujo caminho registrado sumiu fica indisponível.
- [ ] O nome padrão do workspace é o nome da pasta do primeiro checkout, a pessoa pode renomeá-lo, e os workspaces são listados pelo último aberto primeiro.

## T03: Threads de um workspace

**Bloqueado por:** T02

A pessoa cria uma thread com título opcional num checkout, lista as threads do workspace da mais recente para a mais antiga, renomeia, arquiva e desarquiva. Cada mutação persistida sobe a mutation_version da thread, e uma escrita com versão desatualizada é recusada sem gravar.

- [ ] Criar uma thread, com ou sem título, a liga ao workspace e a um checkout, e a lista do workspace vem da mais recente para a mais antiga.
- [ ] Renomear, arquivar e desarquivar persistem depois de reabrir o banco, e uma thread arquivada some da lista padrão.
- [ ] Cada mutação persistida da thread sobe a mutation_version, e uma escrita que declara uma versão diferente da atual é recusada sem gravar nada.

## T04: Turnos e transcript persistidos

**Bloqueado por:** T03

Um prompt abre um turno na thread. O turno percorre os seis estados pelas transições fixas e grava mensagens em blocos tipados nas tabelas turns e messages. A thread deriva o status dos seus turnos, e o transcript sobrevive ao fechamento do app.

- [ ] Um prompt numa thread sem turno aberto abre um turno pending com a mensagem user, executado pelo runner local único, criado no primeiro pedido.
- [ ] Um turno passa de pending a streaming, waiting, cancelled ou failed; de streaming a waiting, completed, cancelled ou failed; e de waiting a streaming, cancelled ou failed; um turno em completed, cancelled ou failed não muda de estado.
- [ ] Um turno completed guarda o motivo de parada, e um turno failed guarda a mensagem e a categoria da falha, com os valores listados na spec.
- [ ] Um turno guarda a posição na thread, o modelo, o uso de tokens e os instantes de início e de fim.
- [ ] Mensagens system, user e assistant com blocos de texto, thinking, tool use e tool result voltam iguais depois de reabrir o banco.
- [ ] O banco recusa um segundo turno em pending, streaming ou waiting na mesma thread.
- [ ] O status da thread é running com turno aberto, failed quando o último turno terminou em failed e idle nos outros casos.
- [ ] Uma thread arquivada, ou de um checkout indisponível, recusa prompt.

## T05: Fila de mensagens e enviar agora

**Bloqueado por:** T04

Com um turno aberto, um prompt vai para a fila da thread. O banco guarda a fila e as operações sobre ela, e o runtime pede a entrega nas pausas do turno; detectar a pausa fica para o runtime. Enviar agora cancela o turno aberto e abre outro.

- [ ] Um prompt enviado com turno aberto entra na fila da thread, em ordem, sem abrir turno.
- [ ] Entregar a fila numa pausa do turno transforma cada mensagem numa mensagem user do turno aberto, na ordem da fila.
- [ ] A pessoa retira uma mensagem da fila antes de ela ser lida, e essa mensagem não é entregue.
- [ ] Quando o turno termina, as mensagens que sobraram na fila abrem juntas o próximo turno.
- [ ] Enviar agora cancela o turno aberto, mantendo as mensagens parciais, e abre um turno novo com as mensagens da fila seguidas da mensagem nova.

## T06: Turno em waiting por limite de uso

**Bloqueado por:** T04

Quando o provider avisa que um limite de uso acabou, o turno espera em waiting até o horário de volta, conforme a retomada automática. O banco guarda o estado waiting e o horário de volta; o agendador e a configuração entram com o runtime.

- [ ] Um limite de uso com horário de volta leva o turno a waiting com esse horário, e na retomada o turno volta a streaming.
- [ ] Um limite de uso sem horário de volta leva o turno a failed com a categoria rate_limited.
- [ ] Com a retomada automática desligada, o turno vai a failed com o horário de volta gravado; a retomada vem ligada por padrão.
- [ ] Ao reabrir o banco, um turno em waiting cujo horário já passou é devolvido como pronto para retomar na hora.
- [ ] Um turno em waiting conta como turno aberto: a thread fica running e não abre um segundo turno.

## T07: Evolução de payload versionado na leitura

**Bloqueado por:** T04

Um payload gravado numa versão antiga evolui na leitura, por passos puros, até a versão atual e é regravado nela, sem ALTER TABLE em dados vivos. Uma evolução que não chega à versão atual falha com erro tipado, sem regravar.

- [ ] Ler uma mensagem gravada numa versão anterior do payload a devolve na versão atual e a regrava nessa versão.
- [ ] Uma evolução que não consegue chegar à versão atual falha com erro tipado e não regrava o payload.

## T08: Eventos de hook do Claude Code

**Bloqueado por:** T01

O trama-core reserva os 33 eventos de hook do Claude Code, com conversão de e para texto, para plugins e skills reaproveitarem hooks; o motor de hooks fica para o M4b.

- [ ] Os 33 eventos de hook do Claude Code existem no trama-core, e cada um converte de e para o seu nome em texto sem perda.
