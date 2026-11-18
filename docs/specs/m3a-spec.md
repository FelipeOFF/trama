## Problem Statement

O Trama já guarda threads, turnos, fila e a árvore de arquivos, mas ainda não conversa com nenhum modelo. Sem uma camada de provider, um turno não tem quem o responda: não há como mandar o transcript a Anthropic, OpenAI, Google ou a um serviço compatível, receber a resposta aos pedaços, reagir a limite de uso, sobrecarga ou queda de rede, nem usar as assinaturas que a pessoa já paga (ChatGPT, Grok, Copilot). Também não há como o futuro motor de hooks saber por que um turno falhou no formato que os hooks do Claude Code esperam.

## Solution

O M3a cria o `trama-llm`, uma biblioteca assíncrona com o mesmo comportamento da camada de provider do app de referência (ADR 0001), reescrita sem copiar estrutura. Cada provider recebe um request com o transcript, as tools e as opções do modelo, e devolve um stream de eventos que termina em resposta concluída, cancelada ou com falha. O stream repete sozinho os erros temporários, com a mesma curva da referência, e avisa quem consome quando refaz o request. Um limite de uso com volta distante termina com o horário de volta, para o runtime pôr o turno em `waiting`. As falhas saem classificadas nas 14 categorias da referência, já com o que o hook `StopFailure` do Claude Code precisa.

Entram todos os providers da referência que não dependem da nuvem dela: Anthropic, OpenAI (Responses por WebSocket, com SSE de reserva), ChatGPT, Grok, GitHub Copilot, Google Gemini, OpenRouter, OpenCode e providers custom, com os presets de Ollama, LM Studio, LiteLLM e outros. A pessoa usa chave de API ou faz login por assinatura (ChatGPT, Grok, Copilot). Chaves e tokens ficam guardados localmente, cifrados, e o Trama renova os tokens direto com o emissor. O catálogo de modelos de cada provider vem da listagem dele.

O M3a é biblioteca: não grava turnos nem mensagens. Ligar o stream ao turno, à fila e ao `waiting` fica com o runtime (M4); disparar hooks fica com o M4b; o ACP fica com a spec M3b.

## User Stories

1. Como pessoa usando o Trama, quero que um turno seja respondido por um modelo da Anthropic, para trabalhar com Claude.
2. Como pessoa, quero usar modelos da OpenAI pela Responses API, para trabalhar com GPT.
3. Como pessoa, quero que a resposta chegue aos pedaços enquanto o modelo escreve, para acompanhar o turno sem esperar o fim.
4. Como pessoa, quero ver o raciocínio do modelo quando ele pensa, para entender o que ele está fazendo.
5. Como pessoa, quero que o modelo peça tools e que o pedido chegue com o input completo e válido, para o agente agir no meu checkout.
6. Como pessoa, quero ver o input de uma tool se formando enquanto o modelo escreve, para acompanhar uma edição longa.
7. Como pessoa, quero que um erro temporário do provider (sobrecarga, 5xx, 429 curto) seja repetido sozinho, para não refazer o turno à mão.
8. Como pessoa, quero que uma queda de rede seja repetida depressa, para não perder o turno por um soluço da conexão.
9. Como pessoa, quero ser avisada quando o Trama vai esperar alguns segundos para tentar de novo, para saber que o turno não travou.
10. Como pessoa, quero que, ao refazer o request, a resposta nova substitua a parcial, para não ver texto duplicado.
11. Como pessoa, quero que um limite de uso com horário de volta distante pare o turno com esse horário, para ele voltar sozinho quando o limite renovar.
12. Como pessoa, quero que erros que não se resolvem repetindo (chave recusada, saldo esgotado, request inválido) falhem na hora, para corrigir a causa sem esperar tentativas inúteis.
13. Como pessoa, quero saber por que o turno falhou, com uma categoria clara e a mensagem do provider, para decidir o que fazer.
14. Como pessoa, quero que um prompt grande demais informe quantos tokens ele tinha, para saber quanto reduzir.
15. Como pessoa, quero cancelar o turno a qualquer momento, inclusive durante a espera de um retry, e ficar com o que já chegou.
16. Como pessoa, quero saber quantos tokens de entrada, saída e cache o turno usou, para acompanhar custo e limite.
17. Como pessoa, quero que o motivo de parada (fim natural, limite de saída, tool, sequência de parada, recusa) seja o mesmo qualquer que seja o provider, para a interface tratar todos igual.
18. Como pessoa, quero usar modelos do Google Gemini com a minha chave, para escolher outro fornecedor.
19. Como pessoa, quero usar o OpenRouter com a minha chave, para acessar vários modelos por um lugar só.
20. Como pessoa, quero usar o OpenCode (Zen e Go) com a chave que o CLI dele já guardou, sem colar de novo.
21. Como pessoa, quero cadastrar um provider custom com endereço próprio e escolher a API dele (Chat Completions, Responses ou Messages), para usar um serviço compatível.
22. Como pessoa, quero presets prontos para Ollama, LM Studio, LiteLLM, DeepSeek, Mistral, z.ai, xAI e Baseten, para não descobrir o endereço de cada um.
23. Como pessoa, quero usar um modelo local sem chave, como no Ollama, quando o serviço não pede chave.
24. Como pessoa assinante do ChatGPT, quero entrar com a minha conta pelo navegador, para usar a assinatura sem chave de API.
25. Como pessoa assinante do Grok, quero entrar com um código de dispositivo, para usar a assinatura no Trama.
26. Como pessoa com GitHub Copilot, quero entrar com um código de dispositivo do GitHub, para usar os modelos do Copilot.
27. Como pessoa, quero continuar logada depois de fechar o app, sem entrar de novo a cada sessão.
28. Como pessoa, quero que o token da assinatura seja renovado sozinho antes de expirar, para o turno não falhar por token vencido.
29. Como pessoa, quero sair de uma assinatura, para apagar o token guardado.
30. Como pessoa, quero que, quando um login não estiver disponível, a ação fique desligada com o motivo, sem erro.
31. Como pessoa, quero que as minhas chaves e tokens fiquem cifrados no meu computador, com a chave de cifra no keychain, para não ficarem em texto puro.
32. Como pessoa que roda o Trama no terminal, quero que `ANTHROPIC_API_KEY` e as outras variáveis de ambiente funcionem e passem na frente do que está guardado.
33. Como pessoa, quero ver os modelos que cada provider oferece, com o que cada um suporta, para escolher o modelo do turno.
34. Como pessoa, quero que o thinking use o modo que o modelo anuncia (adaptativo com esforço, ou com orçamento), para não receber erro por opção que o modelo não aceita.
35. Como pessoa, quero que o raciocínio que o provider exige de volta (assinatura, conteúdo cifrado) seja devolvido intacto no turno seguinte, para o modelo continuar o raciocínio.
36. Como pessoa usando OpenAI ou ChatGPT, quero que a conexão por WebSocket seja reaproveitada na mesma thread, para respostas mais rápidas, e que caia para SSE quando o WebSocket falhar.
37. Como pessoa, quero poder desligar o WebSocket por uma variável de ambiente, para contornar um proxy que não o aceita.
38. Como pessoa, quero que a contagem de tokens de um request possa ser feita antes do envio, remota ou estimada, para a compactação futura decidir quando agir.
39. Como pessoa com chave da Anthropic presa a um workspace, quero escolher o workspace, para a chave funcionar.
40. Como pessoa que escreve hooks, quero que uma falha do turno chegue ao hook com o tipo de erro, os detalhes e o texto `API Error: …` do Claude Code, para reaproveitar os meus hooks.
41. Como pessoa que escreve hooks, quero que um turno que estourou o limite de saída dispare `StopFailure` com `max_output_tokens`, como no Claude Code.
42. Como pessoa que escreve hooks, quero que um turno cancelado não dispare `Stop` nem `StopFailure`, como no Claude Code.
43. Como pessoa, quero que o Trama se apresente como Trama aos fornecedores, sem se passar por outro app.
44. Como pessoa desenvolvendo o Trama, quero apontar qualquer provider para outro endereço base, para testar contra um servidor local ou um proxy.
45. Como pessoa desenvolvendo o Trama, quero um teste real por provider que só roda quando a credencial está no ambiente, para conferir o contrato sem pagar em toda execução.

## Implementation Decisions

Fonte das decisões: `docs/grill/m3-grill-with-docs.md` (F01 a F26), com as notas em `docs/research/m3-reference-llm.md` e `docs/research/m3-reference-auth-transports.md`. "Como na referência" quer dizer o comportamento observado no app de referência, reescrito.

**Crate e stack (F15).** Crate novo `trama-llm`, assíncrono, sobre `tokio`, `reqwest` com `rustls` e `tokio-tungstenite`. O parser de SSE é escrito à mão. O `trama-db` continua síncrono, e a ponte fica no M4. Cada dependência nova entra justificada numa linha no commit.

**Interface do provider (F01, F07, F16).**
- Um trait de provider recebe um request e um sinal de cancelamento e devolve um stream de eventos.
- O request leva:
  - o modelo, o system prompt e as mensagens do transcript (os tipos de mensagem e bloco do `trama-core`);
  - as tools (nome, descrição, schema JSON) e o `tool_choice`, só `auto` ou `none`;
  - o limite de saída e o thinking, com o esforço quando o modelo for adaptativo;
  - uma chave de sessão (a thread), que reaproveita o WebSocket e entra nos headers que pedem thread;
  - a intenção do request (conversa do agente, resumo, mensagem de commit), que decide se o WebSocket é pulado e os headers de intenção do Copilot.
- Os eventos do stream: início da mensagem, pedaço de texto, pedaço de raciocínio, assinatura ou dado opaco do raciocínio, início de tool use, input parcial já reparado como JSON, fim de tool use com o input final, atualização de uso, aviso de retry e o fim.
- O fim é um de três:
  - concluído, com o motivo de parada e o uso;
  - cancelado, com os blocos parciais e o uso até ali;
  - falha, com a falha classificada e o parcial.

**Retry dentro do stream (F03, F05, F21).**
- O stream refaz o request do zero nos erros temporários. As curvas são as da referência:
  - erro do provider: `retry-after` quando vier, senão `min(5 s × 2^(n−1), 40 s)`, até 4 tentativas;
  - erro de rede ou de stream: `0,2 s × 2^n`, até 5 tentativas;
  - jitter aditivo de +0 a 10%.
- Contam como temporários `RateLimited`, `Overloaded`, `Timeout` e `ServerError`, os status 5xx, 408, 425 e 429, o 404 da OpenAI e qualquer erro com `retry-after`. `BillingOrQuota` nunca repete.
- O `retry-after` é lido só como inteiro de segundos. `retry-after-ms` e `x-should-retry` não são lidos.
- Cada nova tentativa emite um aviso de retry com a tentativa, a espera, o erro e a ordem de descartar o parcial daquela tentativa (F21). Quem consome mostra o aviso só quando a espera é de 3 s ou mais.
- A política de retry é um valor: os testes a trocam por esperas curtas.

**Corte do 429 (F04, D17).**
- Um `retry-after` de até 60 s fica no retry.
- Acima de 60 s, o stream termina com `RateLimited` e o instante de volta (`resume_at`), e o runtime põe o turno em `waiting`.
- Sem `retry-after`, segue a curva e, esgotadas as tentativas, termina com `RateLimited` sem horário.
- Os headers `anthropic-ratelimit-*` são lidos só para informação, como na referência.

**Timeouts e cancelamento (F06, F07).**
- Timeout de conexão de 10 s. Não há timeout de inatividade no stream.
- O cancelamento descarta o stream HTTP ou WebSocket, sem chamada de abort ao provider, e encerra na hora também durante a espera de um retry.
- As tool calls que estavam abertas saem no fim cancelado, para o runtime dar a elas saída de cancelamento.

**Falhas (F08, F09).**
- No `trama-core`, a categoria de falha passa a ter as 14 da referência: `PromptTooLong` (com os tokens, quando a mensagem traz), `InvalidEncryptedContent`, `Authentication`, `PermissionDenied`, `ContentPolicy`, `NotFound`, `BillingOrQuota`, `RateLimited`, `Overloaded`, `InvalidRequest`, `Conflict`, `Timeout`, `ServerError` e `Unknown`. Ficam também duas falhas de fora do provider, `Network` e `Internal` (resposta ilegível ou JSON final de tool inválido).
- O mapeamento de status HTTP, `error.type`, `code` da OpenAI e mensagem é o da referência:
  - `PromptTooLong` exige o prefixo `prompt is too long: ` para extrair os tokens;
  - o 413 é sempre `PromptTooLong`;
  - o 529 vira `Overloaded` sem ler o corpo;
  - na OpenAI, a ordem é `code`, depois `type`, depois status.
- A falha carrega:
  - a categoria;
  - o status HTTP;
  - a mensagem do provider, que vira o `error_details` do hook;
  - o texto de exibição `API Error: …`, que vira o `last_assistant_message`;
  - o `retry-after` e o `resume_at`, quando houver.
- O `trama-core` ganha a tradução da categoria para o `error` do `StopFailure`:

  | Categoria | `error` |
  |---|---|
  | `RateLimited` | `rate_limit` |
  | `Authentication`, `PermissionDenied` | `authentication_failed` |
  | `BillingOrQuota` | `billing_error` |
  | `NotFound` | `model_not_found` |
  | `Overloaded`, `Timeout`, `ServerError` | `server_error` |
  | `PromptTooLong`, `InvalidRequest`, `InvalidEncryptedContent`, `ContentPolicy`, `Conflict` | `invalid_request` |
  | `Unknown`, `Network`, `Internal` | `unknown` |

- O `trama-db` ganha uma migration que troca a lista permitida de categorias do turno. A categoria antiga `auth` vira `authentication`; as outras mantêm o nome.

**Hook de fim de turno (F10).** O `trama-core` ganha a regra que diz qual hook um fim de turno dispara:
- `completed` com `max_tokens` dispara `StopFailure` com `max_output_tokens`, e o turno continua `completed`;
- `failed` dispara `StopFailure` com a tradução acima;
- os outros `completed` disparam `Stop`;
- `cancelled` não dispara nenhum dos dois.

Quem dispara é o motor do M4b.

**Motivos de parada (F11, F22).** Os motivos de parada continuam os 5 da D14.
- **Anthropic:** os cinco passam direto, `model_context_window_exceeded` vira `max_tokens` e `pause_turn` vira `end_turn`.
- **Responses:**
  - recusa vira `refusal`, function call vira `tool_use`;
  - `incomplete` vira `max_tokens` só com `max_output_tokens` ou `max_tokens`, e `refusal` com `content_filter`;
  - `incomplete` sem motivo fica com o motivo já gravado, ou `end_turn`;
  - a recusa vence tudo, menos `max_tokens`.
- **Chat Completions:** `tool_calls` vira `tool_use`, `length` vira `max_tokens`, e `stop` ou valor desconhecido vira `end_turn`.
- **Gemini:** segue o mapeamento da referência.

**APIs e adapters (F01, F14, F17, F23).** Quatro adapters de API, cada um com o seu mapper de eventos.
- **Anthropic Messages por SSE:**
  - trata os 8 eventos;
  - o input de tool é acumulado por bloco e reparado como JSON a cada pedaço, com o parse final no `content_block_stop`;
  - `eager_input_streaming` fica desligado.
- **OpenAI Responses por WebSocket, com SSE de reserva:**
  - o WebSocket manda `response.create` com o mesmo corpo do HTTP, e os eventos passam pelo mesmo mapper do SSE;
  - o fallback para SSE é por request, em qualquer erro exceto credencial, e a request seguinte tenta o WebSocket de novo;
  - a conexão é reaproveitada por thread, com TTL de 900 s e heartbeat depois de 180 s parada, com prazo de 15 s;
  - `store` é sempre `false`, então o raciocínio cifrado é pedido e devolvido no request seguinte;
  - o WebSocket é pulado por intenção (resumo, mensagem de commit), quando não há thread ou quando uma variável de ambiente o desliga.
- **Chat Completions por SSE:**
  - sempre com `include_usage`;
  - um pedaço de tool call sem índice, com mais de uma chamada aberta, é falha.
- **Gemini** pelo `streamGenerateContent` em SSE.

**Providers (F17).** Um registro de providers diz, para cada um, a API, a autenticação, o endereço base padrão (configurável) e os headers próprios:
- **Anthropic:** Messages; `x-api-key`, `anthropic-version: 2023-06-01`, `anthropic-beta` por modelo e, quando a chave exige, `anthropic-workspace-id`, com a lista de workspaces vinda da API.
- **OpenAI:** Responses.
- **ChatGPT:** Responses no backend do Codex, com os headers de conta e de thread.
- **Grok:** Responses no proxy do Grok.
- **GitHub Copilot:**
  - a API é escolhida por modelo, entre Chat Completions, Responses e Messages;
  - o endpoint vem do GraphQL do GitHub;
  - leva os headers de versão, iniciador e intenção;
  - no Messages, manda o beta de thinking intercalado.
- **Google:** Gemini, com `x-goog-api-key`.
- **OpenRouter:** Chat Completions, com os headers de identificação do app.
- **OpenCode Zen e Go:** API escolhida por modelo, entre Chat Completions, Responses, Messages e Gemini.
- **Custom:**
  - endereço, API escolhida e headers extras (com o id da thread disponível como variável);
  - chave opcional;
  - presets de Ollama, LM Studio, LiteLLM, DeepSeek, Mistral, z.ai, xAI e Baseten.

**Catálogo de modelos (F13, F24).**
- Cada provider lista os modelos pela API dele. Cada modelo traz o que suporta:
  - janela de contexto e limite de saída;
  - modo de thinking e níveis de esforço;
  - betas;
  - API, no Copilot e no OpenCode.
- Na Anthropic, os betas são fixos por id de modelo, como na referência. O thinking é adaptativo com `output_config.effort` quando o modelo anuncia; senão `budget_tokens` de 4096; senão sem thinking.

**Raciocínio de volta ao provider.**
- Os blocos de raciocínio do `trama-core` passam a carregar o dado opaco que cada provider exige devolver: a assinatura e o `redacted_thinking` da Anthropic, o raciocínio cifrado da Responses e a assinatura de pensamento do Gemini.
- O dado volta ao provider intacto.
- A mudança no conteúdo da mensagem segue a evolução de payload do M1 (D29).

**Tokens (F12).**
- O uso do stream preenche os quatro campos da D27, e cada valor novo substitui o anterior.
- O provider conta os tokens de um request de duas formas: remota, pelo `count_tokens` da Anthropic com timeout de 20 s, e estimada, em bytes do JSON / 4.

**Credenciais (F02, F19).**
- Chaves e tokens ficam nas settings do Trama, na pasta de configuração do usuário, cifradas com uma chave guardada no keychain, sem sync.
- As variáveis de ambiente de cada provider são aceitas em runtime e passam na frente do que está guardado:
  - `ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY` e `OPENCODE_GO_API_KEY`;
  - `GH_COPILOT_TOKEN` e `GITHUB_COPILOT_TOKEN`;
  - nos providers custom, a variável que o preset indicar.
- O OpenCode também importa as chaves do `auth.json` do CLI dele.
- A fonte da chave de cifra é trocável, para os testes rodarem sem keychain.

**Logins por assinatura (F18, F20).**
- **ChatGPT:**
  - OAuth com PKCE (verifier de 32 bytes, challenge S256, `state` conferido);
  - callback local em `localhost:1455`, com reserva na 1457, e cancelamento pelo próprio servidor local;
  - troca do code no emissor; o `account_id` sai do JWT.
- **Grok:** device flow no `auth.x.ai`, com o polling tratando `authorization_pending`, `slow_down`, `access_denied` e `expired_token`.
- **Copilot:** device flow do GitHub (ou GitHub Enterprise).
- Nos três:
  - o refresh token é obrigatório e fica guardado localmente, e o Trama renova com `grant_type=refresh_token` direto no emissor. É a divergência obrigatória da referência, que renova num servidor;
  - o access token fica em cache até 300 s antes de expirar;
  - sair apaga o que está guardado.
- Abrir o navegador e mostrar o código de dispositivo são callbacks de quem chama, porque a interface vem depois.
- O Trama se identifica como Trama nos headers (`originator`, `user-agent`, `Editor-Version`). Quando um emissor recusar, o login fica indisponível com o motivo.

## Testing Decisions

- Um teste bom confere só o comportamento externo: a sequência de eventos do stream, o fim (concluído, cancelado ou falha, com os campos), os requests que chegaram ao servidor (método, caminho, headers, corpo) e o que ficou guardado nas credenciais. Nenhum teste olha estado interno de adapter ou de mapper.
- **Seam único (F16):** a interface pública do provider.
  - Cada teste sobe um servidor local escrito à mão sobre `tokio`, com endereço base apontado para ele. O servidor fala HTTP SSE e WebSocket e serve eventos roteirizados, controlando status, headers (`retry-after`, rate limit), cortes no meio, pausas e fechamento do socket.
  - O mesmo servidor faz o papel dos emissores de OAuth e device flow (authorize, token, device code, polling, refresh, GraphQL do Copilot). Os callbacks de abrir o navegador e de mostrar o código são simulados pelo teste.
- **Cobertura por adapter:**
  - stream feliz com texto, raciocínio e tool use;
  - input parcial de tool reparado;
  - cada motivo de parada;
  - cada categoria de falha pelo status, pelo corpo e pela mensagem;
  - retry com aviso e descarte do parcial;
  - corte de 60 s do 429;
  - cancelamento durante o stream e durante a espera;
  - fallback do WebSocket para SSE e reaproveitamento por thread.
- A política de retry e a fonte da chave de cifra são valores trocáveis, então os testes rodam com esperas curtas e sem keychain.
- Há um teste real por provider, desligado por padrão, que só roda quando a credencial está no ambiente. Um teste do keychain real também fica desligado por padrão.
- As regras puras do `trama-core` (tradução para o `StopFailure`, escolha do hook de fim de turno, nomes das categorias) ganham testes unitários, como os de `hooks.rs` e `turn.rs`.
- A migration das categorias ganha teste no `trama-db`, com um turno antigo `auth` virando `authentication`, como os testes de migration existentes.
- Prior art: os testes de integração em `crates/trama-db/tests/` e `crates/trama-sync/tests/` (pasta `common/` com helpers) e os testes unitários do `trama-core`.

## Out of Scope

- ACP e o Claude Agent: ficam com a spec M3b (F25, F26).
- Ligar o stream ao turno, à fila, ao `waiting` e ao agendador da retomada automática: runtime, M4.
- Rodar tools e dar saída de cancelamento às tool calls abertas: M4.
- O motor de hooks e os disparos de `Stop` e `StopFailure`: M4b. O M3a só entrega a falha pronta e as regras no core.
- Prompt cache e redaction: M5.
- A interface de login, de escolha de modelo e de settings: M6.
- O provider da nuvem da referência, o login da conta da referência e a sincronização de settings.
- Bedrock, Vertex e Azure, que a referência não tem.
- O uso da compactação no servidor e a compactação de contexto (D23). O M3a só entrega a contagem de tokens.
- O WebSocket para providers que não sejam OpenAI e ChatGPT.

## Further Notes

- Decisões: `docs/grill/m3-grill-with-docs.md`, F01 a F26. A F08 substitui a lista de categorias de falha da D14. A D14 mantém os motivos de parada.
- Referência: `docs/research/m3-reference-llm.md` (retry, categorias, SSE, cancelamento, tokens, stack) e `docs/research/m3-reference-auth-transports.md` (autenticação, ACP, WebSocket, Chat Completions, providers, motivos de parada, headers). Para achar quem chama uma função na referência, use o grafo de chamadas descrito no `CLAUDE.md`.
- Ficou em aberto na referência: se o parcial volta ao modelo depois de um retry. O Trama decidiu descartar (F21).
- Riscos conhecidos:
  - Sem timeout de inatividade (F06), uma conexão parada no meio do stream só termina pelo cancelamento.
  - Os logins por assinatura usam o client id público que a referência usa para cada emissor, porque o Trama não tem app registrado em OpenAI, xAI ou GitHub. Isso pode contrariar os termos de cada emissor, e um emissor pode recusar o cliente; nesse caso o login fica indisponível com o motivo (F20). O client id é configurável.
- Seams aprovados pelo Felipe na F16.
