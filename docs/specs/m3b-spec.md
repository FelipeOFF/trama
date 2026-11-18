## Problem Statement

A pessoa que assina o Claude não consegue usar essa assinatura no Trama. A M3a cobre os providers por chave e os logins de ChatGPT, Grok e Copilot, mas a conta Claude só funciona dentro de um agente que a Anthropic mantém, o Claude Agent. Esse agente roda o turno inteiro sozinho, com modelo, tools, terminais, permissões e hooks dele, e conversa com quem o hospeda pelo ACP (Agent Client Protocol). Hoje o Trama não sabe instalar esse agente, subir o processo, falar o protocolo, mostrar o que ele faz nem responder quando ele pede permissão.

## Solution

A M3b cria um crate de ACP com o mesmo comportamento do app de referência (ADR 0001), reescrito sem copiar estrutura:

- **Instalação:** o crate instala o Claude Agent (`claude-agent-acp`) pelo registry público do ACP, preferindo o binário de release conferido por SHA-256, e o mantém atualizado.
- **Processo:** sobe um processo compartilhado, com o ambiente do login shell e sem a chave de API da Anthropic, para o agente usar a assinatura.
- **Sessões:** fala o ACP v2 com uma sessão por thread, no checkout montado dela.
- **Eventos:** cada atualização do agente chega como evento externo do turno (mensagens, pensamento, cards de tool call, plano, terminais, subagentes, uso).
- **Pedidos:** os pedidos de permissão e de elicitation vão para quem chama responder.
- **Login:** o login da conta Claude é conduzido pelo próprio agente num terminal.
- **Fim do turno:** cancelar mantém o parcial; uma sessão perdida é trocada por outra, que recebe o transcript que o agente ainda não viu.

A M3b é biblioteca: gravar sessão, eventos e permissões na thread fica com o runtime (M4), e a interface vem no M6.

## User Stories

1. Como pessoa assinante do Claude, quero que um turno seja respondido pelo Claude Agent com a minha conta, para usar a assinatura no Trama.
2. Como pessoa, quero que o Trama instale o Claude Agent sozinho, para não instalar nada à mão.
3. Como pessoa, quero que o agente venha como binário conferido por hash quando houver um para o meu computador, para não depender do Node.
4. Como pessoa sem binário para a minha plataforma, quero que o Trama instale pelo npm com o Node que já tenho, e que avise quando o Node for antigo demais.
5. Como pessoa que mantém o próprio agente, quero apontar um executável por variável de ambiente, para usar a minha instalação.
6. Como pessoa, quero que o agente se atualize sozinho e volte à versão anterior se a nova não subir, para não ficar sem agente.
7. Como pessoa, quero que o agente use a assinatura Claude e não a minha chave de API, mesmo quando a chave está no ambiente, para não ser cobrada duas vezes.
8. Como pessoa, quero saber se estou logada no Claude Agent e com qual conta.
9. Como pessoa, quero fazer login na conta Claude pelo fluxo do próprio agente, num terminal, e que o agente passe a usar a credencial nova sem eu reiniciar o Trama.
10. Como pessoa, quero sair da conta Claude quando o agente permitir.
11. Como pessoa, quero ver a resposta do agente aos pedaços, com o pensamento separado, para acompanhar o turno.
12. Como pessoa, quero ver cada tool call do agente como um card que se atualiza (tipo, status, arquivos, diff, saída), para entender o que ele está fazendo.
13. Como pessoa, quero ver o plano do agente e os avisos que ele manda.
14. Como pessoa, quero ver a saída dos terminais que o agente abre e poder cancelar um terminal ou uma tool call.
15. Como pessoa, quero que o agente edite os arquivos do checkout montado da thread, e que essas edições cheguem à árvore pelo sync do checkout.
16. Como pessoa, quero responder aos pedidos de permissão do agente com as opções que ele oferece (permitir uma vez, sempre, rejeitar).
17. Como pessoa, quero que fechar um pedido sem escolher conte como dispensa, sem encerrar o turno.
18. Como pessoa, quero responder às perguntas estruturadas que o agente faz no meio do turno (formulário ou link), ou recusar.
19. Como pessoa, quero escolher o modo e o modelo do agente, e ver a lista de modelos antes mesmo de abrir uma sessão.
20. Como pessoa, quero que cada thread tenha a sua sessão do agente, e que reabrir a thread continue a mesma sessão.
21. Como pessoa, quero que, se o agente perdeu a sessão, o Trama abra outra e entregue a ela o que o agente ainda não tinha visto, para a conversa continuar.
22. Como pessoa, quero cancelar o turno do agente e ficar com o que ele já tinha feito, sem nada reenviado sozinho.
23. Como pessoa, quero que, se o agente travar e não parar, o Trama o reinicie em último caso.
24. Como pessoa, quero que uma falha do agente termine o turno com a mensagem dele, e que a falta de login apareça como problema de login.
25. Como pessoa, quero que, se o processo do agente morrer, o turno aberto termine mantendo o parcial e o próximo uso suba o agente de novo.
26. Como pessoa, quero ver os subagentes que o Claude Agent abre como threads filhas, e poder cancelar um deles.
27. Como pessoa, quero ver o uso de contexto e o custo da sessão que o agente informa.
28. Como pessoa, quero que o agente receba o id da thread no ambiente da sessão e mostre o resumo do pensamento.
29. Como pessoa, quero que o agente não leia o CLAUDE.md das pastas acima do checkout, para o contexto ser o do checkout.
30. Como pessoa que escreve hooks, quero que os meus hooks do Claude Code rodem uma vez só, pelo agente, nos turnos ACP.
31. Como pessoa, quero que o agente que começa trabalho sozinho, fora de um turno, apareça para mim.
32. Como pessoa, quero que o conteúdo de um turno ACP vire texto quando um provider precisar ler a thread, para trocar de backend sem perder a conversa.
33. Como pessoa desenvolvendo o Trama, quero testar o ACP com um agente falso roteirizado, sem conta Claude.

## Implementation Decisions

As decisões vêm de `docs/grill/m3-grill-with-docs.md` (seção M3b, G01 a G15), com as notas em `docs/research/m3b-reference-acp.md`. "Como na referência" quer dizer o comportamento observado no app de referência, reescrito.

**Crate e protocolo (G01, G02).**
- O crate novo `trama-acp` é assíncrono e usa o crate oficial `agent-client-protocol` na versão atual, com o ACP v2.
- No `initialize`, o Trama se apresenta como Trama, manda `protocolVersion: 2` e anuncia só `auth` (login por terminal) e `elicitation` (form e url).
- Agente que não negocia v2 é recusado com o motivo.
- O cliente atende `session/request_permission` e `elicitation/create` e recebe as notificações `session/update`, `elicitation/complete` e o status de auth. Não atende `fs/*` nem `terminal/*`.
- O cliente chama:
  - `initialize`;
  - `auth/status`, `auth/login` e `auth/logout`;
  - `session/new`, `session/resume`, `session/prompt`, `session/cancel`, `session/close`, `session/delete`, `session/options` e `session/set_config_option`;
  - `terminal/cancel`, `tool_call/cancel` e `$/cancel_request`.
- A M3b não grava no banco. A biblioteca expõe o que o M4 precisa guardar: o id da sessão, o cursor do transcript já entregue e os pedidos e decisões.

**Allowlist e instalação (G05).**
- Só o Claude Agent: id `claude-acp`, pacote npm exato `@agentclientprotocol/claude-agent-acp`, versão mínima 0.100.0.
- A versão vem do registry público do ACP, com cache e ETag.
- O binário de release da plataforma é preferido:
  - a URL fica dentro das releases do `claude-agent-acp` no GitHub;
  - o arquivo é `.tar.gz` ou `.zip`;
  - o SHA-256 do registry é conferido;
  - o comando é um caminho relativo dentro do arquivo.
- Sem binário, a instalação vai pelo npm, com cache próprio e o Node do sistema: o configurado ou o do PATH do login shell, versão 22 ou mais, conferida.
- `TRAMA_CLAUDE_ACP_EXECUTABLE`, lida do ambiente de lançamento, aponta um executável por caminho absoluto, com a versão mínima conferida.
- A atualização:
  - checa o registry de tempos em tempos;
  - instala a versão nova em diretório novo e troca o ponteiro da instalação;
  - mantém a antiga enquanto estiver em uso;
  - se a nova não sobe, volta à anterior.
- Cada falha de instalação tem mensagem própria: Node antigo, hash diferente, sem distribuição para a plataforma, versão abaixo do mínimo.

**Processo (G06).**
- Há um processo por agente, compartilhado entre as threads, com uma sessão por thread.
- O ambiente é limpo e refeito a partir do login shell da pessoa, mais os extras, sem `ANTHROPIC_API_KEY`.
- O processo sobe num grupo próprio, que é terminado inteiro no desligamento, e o fim do stderr fica guardado para diagnóstico.
- Quando o processo morre, o turno aberto termina mantendo o parcial, e o próximo uso sobe o agente de novo com o motivo do reinício: primeiro uso, depois de falha, atualização, atualização que falhou, sessão que não fechou ou login.

**Sessões (G04, G07, G10).**
- `session/new` e `session/resume` usam como cwd o checkout montado da thread. O `_meta.claudeCode` da sessão leva:
  - o ambiente da thread (id da thread e marca de integração ACP);
  - `thinking-display: summarized`;
  - as exclusões de CLAUDE.md, CLAUDE.local.md, AGENTS.md e `.claude/CLAUDE.md` dos diretórios acima do checkout.
- Não há proxy MCP nem plugin próprio.
- Reabrir a thread chama `session/resume` sem replay.
- Sessão desconhecida, ou cwd que não está mais anexado, abre sessão nova e manda no prompt seguinte a projeção do transcript que o agente ainda não viu, a partir do cursor.
- Apagar a thread chama `session/delete` quando o agente suporta.
- Os modos e modelos são config options (categorias `mode`, `model`, `model_config` e `thought_level`, do tipo select ou boolean):
  - a config desejada vai no `session/new` quando o agente aceita config inicial, senão por `session/set_config_option`;
  - um valor fora da lista é recusado com o motivo;
  - `session/options` lista os modelos antes de haver sessão.

**Eventos externos (G03).**
- O `trama-core` ganha os tipos de conteúdo externo de um turno:
  - mensagem da pessoa, do agente e pensamento, em pedaço ou inteira, chaveada por `messageId`;
  - card de tool call chaveado por `toolCallId`, atualizado por patch, com tipo, status, locais, input e output crus e seções de conteúdo, diff e terminal;
  - plano e remoção do plano;
  - aviso com severidade;
  - estado de compactação;
  - título da sessão;
  - uso de contexto e custo;
  - comandos disponíveis;
  - config options;
  - terminais e a saída deles;
  - subagentes e mensagens entre sessões;
  - trabalho em background.
- Um update malformado é ignorado com log.
- O conteúdo externo tem renderização em texto, para quando um provider precisar ler a thread.
- O fim do turno chega pelo `state_update` `idle` com o motivo de parada (G15):
  - `end_turn`, `max_tokens` e `refusal` passam direto;
  - `max_turn_requests` vira `max_tokens`;
  - `cancelled` termina como cancelado.

**Permissões e elicitation (G12, G13).**
- O pedido de permissão chega a quem chama com as opções do agente (`allow_once`, `allow_always`, `reject_once`, `reject_always`) e volta com o id escolhido, depois de validado.
- Dispensar responde `cancelled`, sem encerrar o turno.
- Não há política automática; o "sempre" fica com o agente.
- Pedidos de permissão e de elicitation pendentes são interrompidos quando o turno termina ou é cancelado.
- O pedido de elicitation (form com schema, ou url) chega a quem chama, que responde, recusa ou cancela.

**Login (G11).**
- `auth/status` e as notificações dão o estado (`authenticated`, `unauthenticated`, `not_required`, `unknown`) e as contas.
- O método de login por terminal vira um comando que quem chama roda num terminal. Ao terminar, o agente reinicia para ler a credencial nova, e o status é consultado de novo.
- `auth/login` atende o método de login do agente; `auth/logout` só quando o agente permite.

**Cancelamento e falhas (G08).**
- O cancelamento segue esta ordem:
  - cancelar manda `session/cancel` e `$/cancel_request` aos requests pendentes, e espera o `idle` com `cancelled`;
  - se a sessão não para, manda `session/close`;
  - se ela não fecha no prazo, o agente reinicia, o que encerra as outras sessões com o motivo.
- O parcial fica, e nada é reenviado.
- As falhas:
  - erro do agente (`stopReason: error` ou erro JSON-RPC no prompt) vira `failed` com `Unknown` e a mensagem `ACP error {code}: {message}`;
  - o erro `-32000` vira `Authentication`;
  - um prompt recusado porque a sessão ainda trabalha não envia nada e informa o motivo;
  - limite de uso não põe o turno em `waiting`.

**Hooks (G09).** O Trama não dispara hooks nos turnos ACP. O agente roda os hooks do Claude Code pelas settings de usuário, projeto e local. Os hooks de `.trama` valem só para os turnos de provider (M4b).

## Testing Decisions

- Um teste bom confere só o comportamento externo: as mensagens JSON-RPC que o Trama manda ao agente, os eventos que a biblioteca entrega, as respostas a permissão e elicitation, o ambiente e os argumentos com que o processo sobe e os arquivos da instalação. Nenhum teste olha estado interno.
- **Seam único (G14):** um agente falso. É um binário de teste do próprio crate que fala ACP v2 por stdio seguindo um roteiro. O roteiro cobre:
  - updates de cada tipo;
  - pedidos de permissão e de elicitation;
  - erro com código, `-32000` e sessão desconhecida;
  - login por terminal;
  - sessão que não para nem fecha;
  - processo que morre no meio do turno.
- O registry, as releases e o npm são servidos por um servidor local de teste, com o endereço configurável, como o servidor da M3a. O login shell e o Node são simulados por executáveis de teste.
- Um teste real, desligado por padrão, roda com o `claude-agent-acp` instalado e a conta Claude logada.
- Os tipos de conteúdo externo do `trama-core` e a renderização em texto ganham testes unitários, como os de `message.rs`.
- Prior art: o servidor local de teste e os helpers de `crates/trama-llm/tests/common/`, e os testes de integração do `trama-db` e do `trama-sync`.

## Out of Scope

- Gravar o id da sessão, o cursor, os eventos e as decisões de permissão na thread, e ligar o turno ACP à fila e ao transcript: M4.
- A interface (terminal embutido de login, cards, seletor de modelo, pedidos de permissão): M6.
- O proxy MCP e os servidores MCP do Trama, que o Trama ainda não tem.
- Um plugin próprio do Trama dentro do agente.
- Outros agentes ACP além do Claude Agent.
- O ACP v1 e o lado cliente de `fs/*` e `terminal/*`.
- Replay do histórico no `session/resume`.
- Hooks do Trama em turnos ACP.
- Retry automático de turno ACP: o retry é manual, no M4.

## Further Notes

- Decisões: `docs/grill/m3-grill-with-docs.md`, seção M3b (G01 a G15). A G15 é proposta do Claude e pode ser reaberta.
- Referência: `docs/research/m3b-reference-acp.md`. Para achar quem chama uma função na referência, use o grafo de chamadas descrito no `CLAUDE.md`.
- O M3 fecha com a M3a (#31) e esta M3b.
- Risco: o ACP v2 ainda é rascunho, e o site oficial avisa que partes vão mudar antes de estabilizar. Uma mudança no rascunho pode exigir ajuste no crate.
- Risco: o efeito exato da flag de `ANTHROPIC_API_KEY` na política da referência não foi provado. O Trama remove a variável, que é a leitura mais provável (G06).
