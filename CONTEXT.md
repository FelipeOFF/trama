# Trama

Harness desktop local-first de agentes de codificação: threads persistentes em que agentes trabalham nos diretórios da pessoa.

## Workspace e checkouts

**Workspace**:
Um diretório que a pessoa abriu ou criou como workspace no Trama, com ou sem git, e que pode conter vários repositórios; ou um workspace virtual, que só lista os membros. Na interface, em inglês como a referência, aparece como "Project".
_Avoid_: Projeto (fora do texto da interface)

**Workspace virtual**:
Um workspace sem pasta própria: uma lista nomeada de membros em caminhos quaisquer, em que uma thread trabalha em todos ao mesmo tempo.
_Avoid_: Workspace fantasma, multi-root

**Membro**:
Uma pasta de um workspace virtual, com ou sem git, conhecida por um apelido curto. Pertence a um workspace só.

**Membro principal**:
O membro onde a thread abre o terminal e o agente ACP. Fica fixo depois da primeira mensagem.

**Repositório**:
Uma pasta do workspace com `.git` direto nela: a própria raiz, quando ela tem git, ou uma pasta dentro dela que não fica dentro de outro repositório do workspace além da raiz. Submódulos não contam.
_Avoid_: Projeto, repo

**Checkout**:
Um diretório concreto de um workspace onde as threads trabalham; pode pertencer a um repositório do workspace. Cada diretório onde uma linha do tempo é montada é outro checkout.
_Avoid_: Worktree (fora do sentido git), pasta

**Ambiente**:
Um lugar nomeado onde as tools de um turno rodam: a própria máquina (`@localmachine`) ou uma máquina, container ou VM que a pessoa cadastrou. O turno continua sendo executado na instância local.
_Avoid_: Máquina, host, remoto, runner

**Cliente remoto**:
O pequeno programa que o Trama leva a um ambiente remoto para rodar as tools de lá. Não guarda chaves nem conversa, e vive só enquanto a conexão do Trama com o ambiente está aberta.
_Avoid_: Agente remoto, servidor, daemon

**Checkout isolado**:
Um checkout que o Trama cria para uma só thread, a partir de outro checkout, para ela trabalhar sem mexer na pasta original até a pessoa ou o agente mesclar. Num repositório com git, é um worktree git; numa pasta sem git, é uma linha do tempo montada.
_Avoid_: Cópia, sandbox, worktree (sozinho)

**Checkout de origem**:
O checkout de onde um checkout isolado nasceu e para onde as edições dele voltam no merge.

**Checkout indisponível**:
Um checkout cujo caminho registrado não existe mais. Suas threads continuam visíveis, mas não aceitam prompt até a pessoa abrir o checkout no caminho novo.

**Marcador do checkout**:
A identidade local que o Trama grava na pasta `.trama/` de um checkout, para reconhecê-lo depois de movido.
_Avoid_: Lockfile, arquivo de projeto

## Árvore e linhas do tempo

**Árvore**:
Os arquivos de um checkout como um documento versionado que se mescla sem conflito.
_Avoid_: Worktree, snapshot

**Linha do tempo**:
Um ramo da árvore. Nasce de um fork e pode ser mesclada em outra linha do tempo da mesma árvore.
_Avoid_: Timeline, branch

**Linha do tempo montada**:
A linha do tempo que um checkout mostra no disco. Um checkout monta uma por vez.
_Avoid_: Mount

**Sync do checkout**:
Trazer as edições do disco para a linha do tempo montada e escrever no disco o que mudou nela.

**Epoch**:
O corte da árvore depois de uma compactação da árvore; o histórico anterior a ele é descartado.

**Instância**:
Uma instalação do Trama com o seu próprio banco.
_Avoid_: Réplica

**Pacote de mudanças**:
As mudanças de uma árvore que uma instância exporta para outra.
_Avoid_: Pack, patch

## Threads e turnos

**Thread**:
Uma conversa persistente com o agente, dentro de um workspace e presa a um checkout, com os anexos que a pessoa juntar. Uma thread pode não ter workspace: a Thread sem projeto.
_Avoid_: Conversa, sessão, chat

**Thread sem projeto**:
Uma thread fora de todo workspace, que roda numa pasta própria dentro da instância, sem git, e não tem checkout, branch nem Merge para a pessoa. Na interface, como a referência, fica na seção "Threads" e nasce com "No Project".
_Avoid_: Thread solta, thread vazia

**Thread filha**:
A thread em que um subagente trabalha, aberta por um turno de outra thread, a thread mãe, e mostrada abaixo dela.
_Avoid_: Subthread, thread de subagente

**Anexo da thread**:
Um workspace ou checkout que a pessoa juntou a uma thread depois de criada, conhecido por um apelido. A thread trabalha nele ao lado do próprio checkout, que continua o principal. Na interface, como a referência, é "Add Project to Thread".
_Avoid_: Repositório anexado, projeto anexado

**Fork da thread**:
Uma thread nova que começa com o transcript de outra até uma mensagem escolhida e segue dali, num checkout isolado só dela, feito a partir de onde a thread de origem trabalha e com as mudanças que ela ainda não commitou, e com os mesmos anexos. A thread de origem não muda, e arquivá-la não leva a cópia do fork. Um fork de uma thread sem projeto trabalha numa cópia da pasta dela.
_Avoid_: Cópia da thread, clone, branch da conversa

**Destaque**:
Um trecho da conversa que a pessoa marcou numa thread, com uma nota opcional, para achar de novo depois. Na interface, como a referência, é "Highlight".
_Avoid_: Marcação, bookmark (que guarda a thread inteira)

**Comentário**:
O que a pessoa escreve sobre um trecho selecionado do transcript, de um arquivo ou de um diff, e que vai ao agente com a próxima mensagem dela, num grupo `<comments>`. O agente responde num `<comment-reply>`, que entra na cadeia do comentário, e não na conversa. Diferente do Destaque, que fica só com a pessoa; "Turn Into Note" passa o comentário para um Destaque com nota. Na interface, como a referência, é "Comment".
_Avoid_: Nota (que é a do Destaque), anotação

**Base do diff**:
A comparação que o diff de uma thread usa no painel Changes e na aba de diff: Branch (o merge base com a branch padrão ou com a branch escolhida em cada projeto), Last Commit ou Last Turn. A base que a pessoa escolhe fica gravada na thread e volta ao reabrir o app; sem escolha, vale a setting `file_pane.default_diff_base`. Na interface, como a referência, é "Change comparison base".
_Avoid_: Referência do diff, alvo de comparação

**Marca de visto**:
Um arquivo do diff que a pessoa marcou como visto, numa base do diff, na revisão em que o arquivo estava. Cada base tem as suas marcas, e Branch com outra branch escolhida é outra base. A marca cai quando o conteúdo do arquivo muda. Na interface, como a referência, é "Mark File as Seen".
_Avoid_: Arquivo revisado, lido

**Status da thread**:
O estado visível de uma thread, derivado dos seus turnos: `idle`, `running` ou `failed`.

**Thread não lida**:
Uma thread com um turno que terminou depois da última vez que a pessoa a abriu.

**Aguardando a pessoa**:
Um turno parado num pedido de permissão ou numa pergunta do agente, até a pessoa responder. Não é o estado `waiting`, que espera o limite de uso do provider renovar.
_Avoid_: Waiting (que já nomeia a espera pelo limite de uso)

**Tag**:
Um rótulo com nome e cor, da instância, que a pessoa aplica a threads, ou que o modelo aplica quando ela pede. Uma thread pode ter várias.
_Avoid_: Etiqueta, label, categoria

**Turno**:
O trecho da thread que começa com um prompt da pessoa e termina concluído, cancelado ou com falha.
_Avoid_: Geração

**Rodada**:
Um request ao modelo e as tools que ele pediu, dentro de um turno. Um turno de provider tem uma rodada por vez que o modelo responde, até ele parar sem pedir tool.
_Avoid_: Passo, iteração

**Estado do turno**:
A fase em que um turno está: `pending`, `streaming`, `waiting`, `completed`, `cancelled` ou `failed`. Os três últimos são finais.

**Turno aberto**:
Um turno em `pending`, `streaming` ou `waiting`. Uma thread tem no máximo um.

**Edição externa**:
Uma mudança num arquivo do checkout que a thread não fez pelas próprias tools de edição: de outra thread, de um comando no terminal ou da pessoa no editor.

**Autoria por linha**:
Quem escreveu cada linha de um arquivo no Trama: a pessoa, pelo editor de arquivos, ou a thread e o turno do agente. Uma linha mudada fora do Trama fica sem autor. "Show Attribution Highlights" pinta as linhas com a cor de quem as escreveu.
_Avoid_: blame, autoria por arquivo

**Fila**:
As mensagens que a pessoa enviou durante um turno aberto e que o agente ainda não leu.
_Avoid_: Buffer, mensagens pendentes

**Enviar agora**:
A ação explícita que cancela o turno aberto e abre um turno novo com a mensagem.
_Avoid_: Interromper, forçar envio

**Retomada automática**:
A volta de um turno em `waiting` a `streaming` no horário em que o limite de uso do provider se renova.

**Provider**:
O serviço de modelo que responde a um turno, como Anthropic, OpenAI ou um serviço compatível com a API da OpenAI.
_Avoid_: Backend, LLM

**Credencial**:
A chave de API ou os tokens de um login por assinatura com que o Trama fala com um provider em nome da pessoa. Fica guardada cifrada no computador dela; a variável de ambiente do provider passa na frente.
_Avoid_: Segredo, auth

**Cache do prompt**:
O começo de uma conversa que o provider guarda por um tempo, para o request seguinte da mesma thread e do mesmo modelo pagar menos por ele.
_Avoid_: Contexto, memória

**Quebra de cache**:
Um request que deveria reaproveitar o cache do prompt e não reaproveitou nada, porque o começo da conversa mudou ou o tempo do cache passou. Trocar de modelo não é quebra.

**Falta esperada de cache**:
Um request sem cache para ler porque a thread trocou de modelo ou foi compactada. Fica no transcript como a quebra, sem aviso.

**Impressão de cache**:
O que o registro de uso guarda de cada request de conversa para comparar com o seguinte: nomes e hashes das tools, das seções do system prompt e das mensagens, e os parâmetros, sem nenhum texto do request.
_Avoid_: Fingerprint, assinatura

**Redaction**:
A troca de um segredo por um marcador de redação antes de o texto chegar ao modelo, ao transcript ou à tela: `[redacted:NOME]` para um valor com nome, `[redacted:<tipo>]` para um trecho achado por um padrão de token e `[redacted]` para um valor sem nome, como a credencial de um provider num aviso de hook. O valor redigido não é guardado.
_Avoid_: Mascaramento, censura

**Marcador de redação**:
O texto que fica no lugar de um segredo redigido, numa das três formas da Redaction. Nas tools de arquivo, um marcador que o modelo copia de uma leitura redigida volta ao valor que esconde.
_Avoid_: Marcador (sozinho, que se confunde com o Marcador do checkout), placeholder

**Valor com nome**:
Um segredo que a Redaction conhece pelo nome, de uma fonte da redação, e troca por `[redacted:NOME]`, com pelo menos 8 caracteres.
_Avoid_: Segredo conhecido

**Padrão de token**:
Uma regex com um tipo, embutida ou de `redaction.patterns`, cujos trechos a Redaction troca por `[redacted:<tipo>]`, sem cadastro.
_Avoid_: Regra, detector

**Fonte da redação**:
De onde vêm os valores com nome: o cofre, os arquivos do checkout, o ambiente do processo e os arquivos de credencial da pasta home, cada uma desligável em `redaction.sources`.
_Avoid_: Provedor de segredos

**Leitura redigida**:
O texto de um arquivo como as tools de arquivo o mostram, com cada marcador ligado à ocorrência do valor que ele esconde, só na memória, para uma edição com o marcador gravar o valor.
_Avoid_: Visão mascarada

**Uso diário**:
Quanto a pessoa gastou com cada modelo em cada dia do fuso dela: requests, tokens e leituras do cache, de turnos e de pedidos auxiliares.
_Avoid_: Billing, fatura

**Faixa de preço**:
O preço que um request paga, decidido quando ele é gravado: o normal, o de contexto longo (a entrada passou do limiar do modelo) ou o do modo rápido.
_Avoid_: Tier, plano

**Categoria de falha**:
O motivo, entre os que o provider sabe distinguir, pelo qual um turno terminou em `failed`, como limite de uso, sobrecarga ou credencial recusada.

**Motivo de parada**:
Por que o modelo encerrou a resposta de um turno concluído: fim natural, limite de saída, pedido de tool, sequência de parada ou recusa.

**Agente externo**:
Um agente que roda o turno inteiro fora do Trama, com modelo, tools e permissões próprias, e conversa com o Trama por um protocolo, como o Claude Agent pelo ACP.
_Avoid_: Harness, backend

**Agente conhecido**:
Um agente externo que o Trama conhece sem declaração: o Claude Agent, o Codex, o Gemini CLI, o Antigravity e o Kimi Code. O adaptador dele vem do registry do ACP, e ele começa desligado até a pessoa ligar o interruptor `agents.<id>.enabled`.
_Avoid_: Agente do registry, agente embutido

**Mensagem**:
Um item do transcript dentro de um turno, com papel `system`, `user` ou `assistant`.

**Bloco de conteúdo**:
Uma parte tipada de uma mensagem: texto, thinking, tool use, tool result ou conteúdo externo.

**Referência**:
Um `@nome` no prompt que aponta um lugar: um ambiente (`@minha_vps`), um arquivo do checkout (`@x`, completado para o caminho inteiro) ou um resource de um servidor MCP (`@servidor:uri`). Um ambiente citado fica ao alcance das tools naquele turno.
_Avoid_: Menção, tag, hashtag

**Conteúdo externo**:
O que um agente externo faz num turno, guardado no formato dele: mensagens chaveadas pelo id do agente, cards de tool call, terminais, plano, avisos e o estado da sessão. Vira texto quando um provider precisa ler a thread.

**Evento externo**:
Uma atualização de um agente externo que muda o conteúdo externo do turno, como juntar um pedaço de mensagem ou aplicar um patch a um card de tool call.

**Compactação da thread**:
Trocar o começo de uma thread, no que o provider recebe, por uma versão menor quando ela chega perto do limite de contexto do modelo: um resumo, ou as mesmas mensagens sem as tool calls que não importam mais. O transcript guardado não muda.
_Avoid_: Compactação (sozinha, que também nomeia a da árvore), resumo

**Compactação suave**:
A compactação da thread sem request ao modelo: os resultados antigos de tools ficam só com o começo, e as mensagens da pessoa e do agente ficam todas. É o "Soft Compaction" do menu do anel de contexto e o método `soft` da `compaction.method`.
_Avoid_: Soft compaction, compactação leve

**Transcript**:
A sequência de turnos e mensagens de uma thread.
_Avoid_: Histórico

**Runner**:
Quem executa turnos. Na fase 1 só existe o runner local.

## Extensões

**Evento de hook**:
Um dos 33 momentos nomeados do Claude Code em que um hook pode rodar, como `PreToolUse` ou `SessionStart`.

**Hook**:
Um comando, uma URL, um pedido a um modelo ou uma tool MCP ligada a um evento de hook, que observa, bloqueia ou muda o que o turno faz naquele momento. Vem das settings do Trama, dos arquivos do Claude Code, de um plugin ou de uma skill invocada.
_Avoid_: Gatilho, callback

**Skill**:
Instruções numa pasta com `SKILL.md`, que o modelo carrega pelo nome quando a tarefa pede ou que a pessoa invoca com `/nome`.
_Avoid_: Comando, prompt

**Plugin**:
Um pacote que o Claude Code instalou e habilitou, com hooks, skills e servidores MCP que o Trama também carrega.
_Avoid_: Extensão

**Servidor MCP**:
Um processo local ou um serviço remoto que oferece tools, resources e prompts pelo protocolo MCP.
_Avoid_: Conector, MCP (sozinho)

**Segredo**:
Um valor sensível com nome, guardado cifrado no computador da pessoa, que as settings citam por `${NOME}` sem conter o valor. Não é a credencial de um provider.
_Avoid_: Credencial, variável

## Referência

**App de referência**:
O app comercial baseado no Zed analisado em `~/Projects/delta/`. Nos documentos de lá ele também se chama "Trama".
_Avoid_: Trama (para o app analisado), Delta
