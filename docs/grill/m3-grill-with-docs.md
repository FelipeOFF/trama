# Grill do M3 (trama-llm)

Decisões do Felipe para o M3. As do M1 estão em `m1-grill-with-docs.md` e as do M2 em `m2-grill-with-docs.md`. A pesquisa no app de referência está em `docs/research/m3-reference-llm.md` e `docs/research/m3-reference-auth-transports.md`.

"Como na referência" quer dizer o comportamento observado no app de referência (ADR 0001), reescrito, sem copiar estrutura.

## Rodada 1

| Id | Decisão |
|---|---|
| F01 `providers-scope` | O M3 entrega o trait de provider, o adapter Anthropic (Messages API por SSE) e o adapter OpenAI como na referência: Responses API por WebSocket, com HTTP SSE de reserva, e Chat Completions para os providers compatíveis. O M3 é biblioteca e não grava no banco; ligar o stream ao turno, à fila e ao `waiting` fica com o runtime (M4). |
| F02 `auth` | A credencial de cada provider segue a referência, com todos os métodos que ela tem além da chave de API. Detalhes na F17 a F20. |
| F03 `retry` | Retry como na referência. Erro do provider: `retry-after` quando vier, senão `min(5 s × 2^(n−1), 40 s)`, até 4 tentativas. Erro de rede ou de stream: `0,2 s × 2^n`, até 5 tentativas. Jitter de +0 a 10%. São transitórios `RateLimited`, `Overloaded`, `Timeout`, `ServerError`, os status 5xx, 408, 425 e 429, o 404 da OpenAI e qualquer erro com `retry-after`. Billing ou quota nunca repete. O `retry-after` é lido só como inteiro de segundos; `retry-after-ms` e `x-should-retry` não são lidos. Espera de menos de 3 s é silenciosa; a partir de 3 s, o stream avisa que vai tentar de novo. |
| F04 `rate-limit-cutoff` | Com `retry-after` de até 60 s, o 429 fica no retry. Acima de 60 s, o provider termina com `RateLimited` e o instante de volta, e o runtime põe o turno em `waiting` (D17). Sem `retry-after`, segue a curva da F03 e, esgotadas as tentativas, termina com `RateLimited` sem horário, que é `failed`. Os headers `anthropic-ratelimit-*-reset` não entram na conta. |
| F05 `mid-stream-failure` | Falha no meio do stream refaz o request do zero, como na referência. O conteúdo parcial da tentativa que falhou é descartado (F21). |
| F06 `timeouts` | Como na referência: só o timeout de conexão, de 10 s. Não há timeout de inatividade no stream; uma conexão parada termina pelo cancelamento. |
| F07 `cancel` | Como na referência: quem chama cancela por um sinal, e o stream é descartado, sem chamada de abort ao provider. O stream termina como cancelado, com os blocos parciais e o uso informado até ali. Cancelar durante a espera de um retry encerra na hora. As tool calls pendentes recebem saída de cancelamento. |
| F08 `failure-categories` | As categorias de falha são as 14 da referência, com o mesmo mapeamento de status HTTP, de `error.type` e de mensagem: `PromptTooLong` (com os tokens, quando a mensagem traz), `InvalidEncryptedContent`, `Authentication`, `PermissionDenied`, `ContentPolicy`, `NotFound`, `BillingOrQuota`, `RateLimited`, `Overloaded`, `InvalidRequest`, `Conflict`, `Timeout`, `ServerError` e `Unknown`. Erro de rede e resposta ilegível ficam fora das categorias, como na referência. Substitui a lista de categorias da D14. |
| F09 `hook-failure-payload` | A falha do M3 já traz o que o hook `StopFailure` do Claude Code pede: a categoria, o status e a mensagem do provider (`error_details`) e o texto `API Error: …` (`last_assistant_message`). O trama-core ganha a tradução para os 11 tipos de `error`: `RateLimited` → `rate_limit`; `Authentication` e `PermissionDenied` → `authentication_failed`; `BillingOrQuota` → `billing_error`; `NotFound` → `model_not_found`; `Overloaded`, `Timeout` e `ServerError` → `server_error`; `PromptTooLong`, `InvalidRequest`, `InvalidEncryptedContent`, `ContentPolicy` e `Conflict` → `invalid_request`; `Unknown`, rede e resposta ilegível → `unknown`. O motor continua no M4b. |
| F10 `stop-hooks` | Como no Claude Code: um turno `completed` com `max_tokens` continua `completed` (D14), mas o hook que dispara é `StopFailure` com `max_output_tokens`. Turno `failed` dispara `StopFailure`; os outros `completed` disparam `Stop`; turno cancelado não dispara nenhum dos dois. |
| F11 `stop-reasons` | Os motivos de parada viram os 5 da D14. Anthropic: os cinco passam direto, `model_context_window_exceeded` vira `max_tokens` e `pause_turn` vira `end_turn`. OpenAI: `completed` vira `end_turn`, ou `tool_use` quando houver tool call; `incomplete` vira `max_tokens`; recusa vira `refusal`. A OpenAI segue o mapeamento da referência (F22). |
| F12 `tokens` | Como na referência: o uso que chega no stream, nos quatro campos da D27, com cada valor novo substituindo o anterior; mais a contagem remota (`count_tokens`, timeout de 20 s) e a estimativa local (bytes do JSON / 4), já no M3, prontas para a compactação. |
| F13 `anthropic-version` | Como na referência: `anthropic-version: 2023-06-01`, com `max_tokens`, o budget de thinking e os `anthropic-beta` vindos do catálogo de modelos. |
| F14 `tool-input-stream` | Como na referência: os pedaços de input de cada tool são acumulados por bloco e reparados como JSON a cada pedaço, para o stream mostrar o input parcial já válido. O parse final é no fim do bloco, e JSON inválido é falha. `tool_choice` só `auto` ou `none`; `eager_input_streaming` desligado. Rodar a tool é do M4. |
| F15 `stack` | Como na referência: `tokio`, `reqwest` com `rustls`, `tokio-tungstenite` para o WebSocket e parser de SSE escrito à mão. O trama-llm é assíncrono; a ponte com o trama-db, que é síncrono, fica no M4. Cada dependência entra justificada no commit. |
| F16 `test-seams` | Um seam: a interface pública do provider (stream com cancelamento). Cada teste sobe um servidor local (HTTP SSE e WebSocket) com eventos roteirizados, controlando status, headers, cortes e pausas, e confere a sequência de eventos, o resultado e os requests recebidos. Há um teste real por provider, desligado por padrão, que roda quando a chave está no ambiente. |

## Rodada 2

| Id | Decisão |
|---|---|
| F17 `providers-list` | Entram todos os providers da referência que não dependem da nuvem dela: Anthropic, OpenAI, ChatGPT, Grok, GitHub Copilot, Google (Gemini), OpenRouter, OpenCode (Zen e Go) e providers custom (Chat Completions, Responses ou Messages, com os presets de Ollama, LM Studio, LiteLLM, DeepSeek, Mistral, z.ai, xAI por chave e Baseten). Cada um usa a API que usa na referência; Copilot e OpenCode escolhem a API por modelo. |
| F18 `subscriptions` | Os logins de ChatGPT (OAuth com PKCE, callback em `localhost:1455` com reserva na 1457), Grok (device flow) e Copilot (device flow do GitHub, endpoint da API descoberto por GraphQL) entram no M3. Como o Trama não tem nuvem, o refresh token fica guardado localmente (F19) e o Trama renova o token direto com o emissor; é a única divergência obrigatória da referência. O access token fica em cache até 300 s antes de expirar. |
| F19 `credential-storage` | Como na referência, sem sync: chaves e tokens ficam nas settings cifradas, com a chave de cifra no keychain. As variáveis de ambiente de cada provider são aceitas em runtime e passam na frente do que está guardado. O OpenCode também importa as chaves do `auth.json` do CLI dele. |
| F20 `client-identity` | O Trama se identifica como Trama nos headers dos logins e das requests (`originator`, `user-agent`, `Editor-Version`), sem se passar pela referência nem por outro app. Se um emissor recusar o cliente, o login fica indisponível com o motivo, sem erro. (Proposta do Claude, por não se passar por outro produto; o Felipe pode reabrir.) |
| F21 `partial-on-retry` | Quando o request é refeito do zero, o stream avisa, e quem consome descarta o conteúdo parcial daquela tentativa. A resposta nova o substitui. |
| F22 `openai-stop-reasons` | Como na referência. Responses: recusa vira `refusal`; function call vira `tool_use`; `incomplete` vira `max_tokens` só com `max_output_tokens` ou `max_tokens`, vira `refusal` com `content_filter` e, sem motivo, fica com o motivo já gravado ou `end_turn`. Chat Completions: `tool_calls` vira `tool_use`, `length` vira `max_tokens`, `stop` ou valor desconhecido vira `end_turn`. |
| F23 `openai-websocket` | Como na referência: `response.create` com o mesmo corpo do HTTP, eventos pelo mesmo mapper do SSE, fallback para SSE por request em qualquer erro exceto credencial, nova tentativa de WebSocket na request seguinte, conexão reaproveitada por thread com TTL de 900 s, heartbeat após 180 s parado com prazo de 15 s, `store` sempre `false` e uma variável de ambiente que desliga o WebSocket. |
| F24 `model-catalog` | O catálogo de modelos vem da listagem de cada provider, como na referência. Na Anthropic, cada modelo traz os betas por id e o modo de thinking: adaptativo com `effort` quando o modelo anuncia, senão `budget_tokens` de 4096, senão sem thinking. |
| F25 `specs-split` | O M3 tem duas specs: M3a, providers e logins por assinatura no `trama-llm`; M3b, o ACP. O M3 fecha com as duas. |
| F26 `acp-in-m3` | O ACP entra no M3, na spec M3b, como backend de agente externo que roda o turno inteiro. Como na referência, só o Claude Agent (`claude-agent-acp`), e o login da conta Claude fica com o próprio agente. A M3b tem grill próprio. Substituída pela H35 do M4: agentes ACP declarados nas settings, além do Claude Agent. |

Decisão anterior alterada: a D14 mantém os motivos de parada, mas a lista de categorias de falha passa a ser a da F08.

## Rodada 3 (achados da implementação da M3a)

| Id | Decisão |
|---|---|
| F27 `thinking-display` | Todo request da Anthropic com thinking pede `display: "summarized"`, para a pessoa ver o resumo do raciocínio nos modelos Claude 5. Diverge da referência, que não pede e deixa o raciocínio com texto vazio. |
| F28 `thinking-budget` | O `budget_tokens` de 4096 fica fixo, como na referência. Com limite de saída de até 4096, a API recusa e o turno falha com `InvalidRequest`. |

## M3b (ACP)

Pesquisa na referência: `docs/research/m3b-reference-acp.md`.

| Id | Decisão |
|---|---|
| G01 `acp-v2` | Como na referência: ACP v2 (ainda draft), com o crate oficial `agent-client-protocol` na versão atual, e recusa de agente que não negocie v2 (a recusa foi substituída pela H35 do M4, que aceita o v1). O cliente anuncia só `auth` (login por terminal) e `elicitation` (form e url); não atende `fs` nem `terminal`. |
| G02 `acp-scope` | A M3b é biblioteca, num crate próprio: instala o agente, sobe o processo, fala o protocolo e expõe eventos, pedidos de permissão, elicitation e login. Gravar sessão, eventos e permissões na thread fica com o runtime (M4), como na M3a. |
| G03 `acp-transcript` | Como na referência: cada `session/update` vira um evento externo do turno. Mensagens de pessoa, agente e pensamento chegam em pedaços ou inteiras, chaveadas por `messageId`; tool call é um card atualizado por `toolCallId`; também entram plano, aviso, compactação, título, uso, comandos, config options, terminais, subagentes e trabalho em background. O core ganha os tipos de conteúdo externo, e esse conteúdo vira texto quando um provider precisa ler a thread. |
| G04 `acp-files` | Como na referência: o cwd da sessão é o checkout montado da thread, o agente grava direto nele, e o sync do checkout (E06) leva as mudanças à árvore. Os terminais são do agente; o Trama mostra a saída e pode cancelar. |
| G05 `acp-install` | Como na referência: a versão vem do registry público do ACP, com mínimo 0.100.0 e o nome exato do pacote npm. O binário de release do GitHub é preferido, com o SHA-256 do registry conferido; sem binário, npm com cache próprio e Node do sistema (22 ou mais). `TRAMA_CLAUDE_ACP_EXECUTABLE` aponta um executável próprio (caminho absoluto, versão mínima conferida). A atualização instala em diretório novo e, se a versão nova não sobe, volta à anterior. |
| G06 `acp-process` | Como na referência: um processo por agente, compartilhado entre as threads, com uma sessão por thread e grupo de processos próprio. O ambiente é limpo e refeito a partir do login shell, sem `ANTHROPIC_API_KEY`, para o turno ACP usar a assinatura Claude. A morte do processo termina o turno aberto mantendo o parcial, e o próximo uso sobe o agente de novo. |
| G07 `acp-sessions` | Como na referência: reabrir a thread chama `session/resume` sem replay. Se o agente não tem mais a sessão, ou o cwd não está mais anexado, o Trama abre sessão nova e manda no prompt seguinte o transcript que o agente ainda não viu. A biblioteca expõe o id da sessão e esse cursor para o M4 guardar. |
| G08 `acp-failures` | Como na referência: cancelar manda `session/cancel` e espera o `idle` com `cancelled`; se a sessão não para, `session/close`; se não fecha no prazo, o agente reinicia. O parcial fica e nada é reenviado. Erro do agente vira `failed` com `Unknown` e a mensagem dele; o erro `-32000` vira `Authentication`. Limite de uso não põe o turno em `waiting`. |
| G09 `acp-hooks` | Como na referência: o Trama não dispara hooks em turnos ACP. O agente roda os hooks do Claude Code (settings de usuário, projeto e local). Os hooks de `.trama` só valem para turnos de provider. (Revista pela I49 do M4b: no Claude Agent e no Gemini CLI, os hooks do Trama entram pelo agente, sem rodar duas vezes.) |
| G10 `acp-config` | Modos e modelos do agente são config options da sessão, aplicadas no `session/new` ou por `session/set_config_option`, e `session/options` lista os modelos antes de haver sessão. Subagentes viram threads filhas. O `_meta.claudeCode` leva o ambiente da thread, `thinking-display: summarized` e as exclusões de CLAUDE.md dos ancestrais do checkout. Sem proxy MCP e sem plugin próprio. |
| G11 `acp-login` | Como na referência: `auth/status` e as notificações dão o estado do login e as contas. A biblioteca entrega o comando de login para quem chama rodar num terminal, reinicia o agente depois do login e faz logout quando o agente permite. |
| G12 `acp-permissions` | Como na referência: as opções vêm do agente, e a biblioteca entrega o pedido e devolve o id escolhido; dispensar responde `cancelled`. Não há política automática; o "sempre" fica com o agente. Pedidos pendentes são interrompidos quando o turno termina ou é cancelado. |
| G13 `acp-elicitation` | Como na referência: o pedido de elicitation (form ou url) é entregue a quem chama, que responde, recusa ou cancela. |
| G14 `acp-test-seams` | Um agente falso, binário de teste que fala ACP v2 por stdio com roteiro (updates, permissões, elicitation, erros, login, sessão perdida, processo que morre), e um teste real com o `claude-agent-acp` instalado, desligado por padrão. |
| G15 `acp-stop-reasons` | Os motivos de parada do agente viram os da D14: `end_turn`, `max_tokens` e `refusal` passam direto, `max_turn_requests` vira `max_tokens`, e `cancelled` termina o turno como cancelado. (Proposta do Claude; o Felipe pode reabrir.) |

## Rodada 4 (achados da implementação da M3a)

| Id | Decisão |
|---|---|
| F29 `openai-401` | Como na referência: a ordem `code`, depois `type`, depois status vale também para a chave inválida da OpenAI. O 401 com `type: invalid_request_error` e `code: invalid_api_key` vira `InvalidRequest`, o hook recebe `invalid_request`, e o WebSocket cai para SSE antes de falhar. |
| F30 `openai-reasoning` | Como na referência: as capacidades dos modelos da OpenAI vêm de uma tabela fixa (gpt-5.6-sol, terra e luna com esforço de `low` a `max` e contexto de 372 mil; gpt-5.5, 5.4 e 5.4-mini de `low` a `xhigh`, com 272 mil) e do catálogo de modelos do backend do ChatGPT (`context_window`, `supported_reasoning_levels`, `default_reasoning_level`). O request leva `reasoning: {effort, summary: "auto"}`; com thinking desligado, `effort: "none"` quando o modelo aceita, senão sem `reasoning`. |

## Rodada 5 (achados da implementação)

| Id | Decisão |
|---|---|
| F31 `openrouter-referer` | O request do OpenRouter não leva `http-referer`, só `x-openrouter-title: Trama`, para nenhum dado da conta nem do repositório do Felipe sair do computador. |
| G16 `acp-instruction-excludes` | Substitui a parte de exclusões da G10. Os arquivos de instrução considerados são `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `AGENT.md` e `.claude/CLAUDE.md`. O agente continua lendo os que estão dentro do workspace, no home (`~`) e em `~/.claude`; os das outras pastas acima do checkout entram nas exclusões do `_meta`. |

## Rodada 6 (revisão de código da M3a)

| Id | Decisão |
|---|---|
| F32 `retry-usage` | No retry, o conteúdo parcial da tentativa que falhou continua descartado (F21), mas o uso dela é somado ao uso do turno, para o custo refletir o que o provider cobrou. |
| F33 `copilot-initiator` | O `x-initiator` do Copilot é `user` só quando o request responde a um prompt que a pessoa acabou de mandar numa conversa. Continuação depois de tool result, resumo e mensagem de commit vão como `agent`. |
| F34 `opencode-zen-key` | Como na referência: a chave do OpenCode Zen também é conferida no endpoint de uso. Um 401 recusa a chave; o 403 só recusa a chave do Go. |
| F35 `renewal-store-failure` | Quando o Trama renova o token de uma assinatura e não consegue gravá-lo nas credenciais cifradas, a falha é `Internal`, com a mensagem de que não deu para guardar o login renovado. |
