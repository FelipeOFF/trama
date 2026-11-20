# MCP no Trama: referência, Claude Code e Rust (para o grill do M4b)

Pesquisa só de leitura, feita em 2026-11-19, para a decisão I03 do M4b (`docs/grill/m4b-grill-with-docs.md`): o Trama ganha MCP próprio, para os hooks `mcp_tool` funcionarem, e isso revoga a parte da H12 que deixava MCP de fora. O repositório foi lido na `main` em `d42415b`; o `111e661` do briefing não está no histórico.

Esta nota aprofunda e não repete:

- `docs/research/settings-reference.md` §2.13 (servidores na conta, só HTTPS remoto, OAuth 2.1, bearer ou nenhuma, `mcp_enabled`, catálogo de presets) e §5.2 (proposta `mcp.enabled` e `mcp.servers.<id>`);
- `docs/research/m4-reference-runtime.md` §3 (as tools `search_mcp_tools` e `invoke_mcp_tool`) e §5 (a seção `system.mcp_servers` do prompt);
- `docs/research/m3b-reference-acp.md` §10 (proxy MCP no `session/new` do ACP);
- `docs/research/m4b-claude-code-hooks.md` §3.5 (`mcp_tool`), os matchers `mcp__…` e os eventos `Elicitation`.

## Fontes e legenda

- **Referência**: decompilado em `~/Projects/delta/decompiled/` (no corpus, `delta` aparece como `trama`: `trama_runner::mcp` é o `delta_runner::mcp` do binário), strings do binário `/Applications/Delta.app/Contents/MacOS/delta-app` citadas como `str@0x…` (offset do `strings -t x`, a mesma convenção das notas anteriores) e o grafo de chamadas `~/Projects/delta/.code-review-graph/graph.db`. ADR 0001: o comportamento está descrito com palavras minhas, sem copiar código.
- **Claude Code**: páginas Markdown baixadas de `code.claude.com/docs/en/<página>.md`. O MCP Context7 não está disponível nesta sessão. Abreviações: `M` = `/mcp`, `SR` = `/settings-reference`, `EV` = `/env-vars`, `MM` = `/managed-mcp`. A doc acompanha a versão publicada mais recente; a máquina tem a 2.1.327 (`m4b-claude-code-hooks.md`, "Versão").
- **Especificação MCP**: `modelcontextprotocol.io/specification/2026-07-28/…` (`SPEC/changelog`, `SPEC/basic/versioning`, `SPEC/basic/authorization`).
- **Rust**: API do crates.io e o pacote publicado do `rmcp` 3.11.0, baixado e lido (não compilado).

Marcação: **Visto** = lido na fonte citada. **Inferência** = dedução minha, com o grau (alta, média, baixa).

---

## 1. Referência

### 1.1 Onde o MCP mora

- **Visto.** Os servidores ficam na conta, no servidor da referência: o app os lista e configura por rotas da nuvem (`/delta/mcp/servers`, `str@0x9fccfb3`; "Cloud MCP server list", `str@0x9fcca97`; as respostas `ListMcpServersResponse`, `ConfigureMcpServerResponse` e `CompleteMcpAuthorizationResponse`, `str@0x9fce550`).
- **Visto.** O cliente MCP é do runner (`trama_runner::mcp_protocol::McpProtocolClient`, com `execute` e `execute_legacy` em `__trama_runner/mcp_protocol/McpProtocolClient_/`). Ele fala por um transporte que o app implementa, o `CloudMcpTransport` (`_misc/_closure_0__023df1c8.c:1-6`), e que manda cada mensagem JSON-RPC à nuvem por `CloudSession::proxy_mcp_request` (`_misc/proxy_mcp_request_023ea1d8.c`; no grafo, chamado por `send_00bc0144.c`).
- **Inferência (alta).** A conexão com o servidor remoto e as credenciais ficam na nuvem, e o aparelho nunca vê o token. Por isso a UI diz "public remote HTTPS" (`str@0x99886a4`): é a nuvem que precisa alcançar o servidor. Os erros da tela falam da nuvem, não do servidor: "Cloud did not provide an authorization URL", "Cloud unexpectedly requested OAuth for bearer authentication", "Cloud did not connect the MCP server" (`str@0x9987dc9`). "Cloud URL cannot contain MCP endpoints" (`str@0x9fcce4b`) parece barrar um servidor que aponte para a própria nuvem.

Para o Trama, sem nuvem, isso muda o desenho inteiro: o cliente MCP, a conexão e os tokens passam a ser locais.

### 1.2 Transporte e protocolo

- **Visto.** Só Streamable HTTP por POST, com `Accept: application/json, text/event-stream` (`str@0x9fcce4b`) e os headers `Mcp-Protocol-Version` e `Mcp-Session-Id` (`_misc/_closure_0__023df1c8.c:191`, `:236`, `:541`). Não há stdio (settings-reference §2.13), nem o transporte SSE antigo.
- **Visto. Duas revisões do protocolo, a nova primeiro.**
  - A primeira tentativa é a revisão `2026-07-28`, sem handshake. Cada request leva no `_meta` a versão (`io.modelcontextprotocol/protocolVersion`), a identidade do cliente (`io.modelcontextprotocol/clientInfo`, com o nome do app) e as capabilities (`io.modelcontextprotocol/clientCapabilities`) (`str@0xa01b695`).
  - Se o erro em `/error/code` for -32022 (`_misc/is_unsupported_protocol_version_02fbdb60.c:11-20`), o cliente cai no protocolo antigo: `initialize` com `2025-06-18`, `capabilities` e `clientInfo`, e depois `notifications/initialized` (`str@0xa01b789`; `_misc/legacy_protocol_request_02fbc520.c`).
  - O -32022 é o `UnsupportedProtocolVersion` da revisão 2026-07-28 (`SPEC/changelog`, "Minor changes" 12).
  - Os erros do handshake: "MCP server rejected legacy initialization with {status}: {corpo}", "rejected initialization with …" e "MCP server returned HTTP {status}: …" (`str@0xb663f3f`).
- **Visto. A resposta é lida inteira.**
  - O teto é de 8 MiB, com o erro "MCP response exceeded {n} bytes" (`_misc/_closure_0__023df1c8.c:570-602`; o valor 8.388.608 foi lido no binário).
  - O corpo é lido como JSON ou como SSE (`_misc/parse_protocol_response_02fbcc04.c:400-500`). No SSE, o `\r` vira `\n`, os eventos se separam por linha em branco, as linhas de dado se juntam e o primeiro objeto com `result` ou `error` vale.
  - Um corpo que não é UTF-8 é recusado (`:627`).
- **Inferência (média-alta).** Como o corpo é lido até o fim antes de ser interpretado, o cliente não trata notificações nem requests do servidor no meio da chamada: não há progresso, cancelamento por notificação nem elicitation.
- **Visto. Métodos.** Só `initialize`, `notifications/initialized`, `tools/list` (paginado por cursor, com o erro "MCP server repeated a tools/list cursor", `str@0xa01c690`) e `tools/call` (`str@0xa016609`). No `strings` do binário não aparecem `resources/*`, `prompts/*`, `sampling/*`, `elicitation/create`, `roots/list`, `server/discover` nem `subscriptions/listen`. Ausência no `strings` é indício, não prova (certeza média-alta).

### 1.3 Descoberta e cache

- **Visto.** O runner guarda as tools num `McpToolCache`. As funções dele são `discover`, `discover_catalog`, `cached_server_tools`, `server_tools_result`, `ensure_fresh` (um `discover` sem prazo, `_misc/ensure_fresh_02eee8dc.c`), `search_tools`, `search_tools_markdown`, `rank_tools` e `execute_call` (`__trama_runner/mcp/McpToolCache_/`, `_misc/discover_02ef2160.c`).
- **Visto.** Ao receber um turno, o runner registra as tools que o app já tem em cache (`register_cached_mcp_tools`, chamado de `receive_turn` no grafo). O app atualiza a lista à parte (`CloudSession::refresh_mcp_tools`, "failed to refresh MCP tools", `str@0x9fcbcf7`).
- **Visto.** Erros: "MCP discovery failed", "MCP discovery was cancelled" e "MCP cache was dropped" (`str@0xa01721c`, `0xa01648c`, `0xa016609`). Há um teto de servidores, "Cloud returned more than {n} MCP servers" (`str@0xb67ca12`), cujo valor não li.
- **Não encontrado**: o tempo de vida do cache, nem quando ele é descartado.

### 1.4 As duas tools que o modelo vê

O modelo nunca vê uma tool MCP pelo nome. Ele vê `search_mcp_tools` e `invoke_mcp_tool`, e só quando há servidores (`m4-reference-runtime.md` §3).

| | `search_mcp_tools` | `invoke_mcp_tool` |
|---|---|---|
| Descrição (resumo meu, **Visto** em `str@0xa01c812`) | Acha tools MCP. O resultado pode vir sem schema; buscar pelo id exato traz o schema completo. A consulta vazia lista tudo. Se o resultado disser que omitiu tools, a consulta deve ser mais estreita. | Chama uma tool achada, pelo id exato e com argumentos que seguem o schema completo. Se o schema ainda não apareceu na conversa, o modelo deve buscar o id exato antes. Proíbe chutar argumentos. |
| Entrada (**Visto**, `str@0xa016184`, `0xa0177a1`) | `query` (palavras da operação, como "get list issues tickets") e `server`, opcional, para buscar num servidor só. | `tool_id` (o id que a busca devolveu) e `arguments` (um objeto JSON; outro tipo é recusado com "MCP tools require structured JSON input", `str@0xa01675c`). |
| Saída | Markdown agrupado por servidor (abaixo). | O conteúdo da tool, cercado (1.5). |

**Visto. A saída da busca.**

- Cada servidor abre uma seção, e cada tool vira um subtítulo com o id e a descrição (`str@0xb67cd62`; o subtítulo fica logo depois de `str@0xb67cb4b`).
- As primeiras entradas trazem o schema num bloco JSON. As outras trazem só a lista de parâmetros, com `*` nos obrigatórios, ou o aviso de que o schema foi omitido e de que é preciso buscar o id exato antes de chamar (`str@0xa016c86`).
- O fim diz "Showing {n} of {m} matches", explica que só as entradas com bloco de schema estão prontas para chamar, pede para não chutar argumentos e para estreitar a busca ou filtrar por servidor (`str@0xb67cbf8`). Lista também "Other connected servers" (`str@0xa016cf7`) e "and {n} more" (`str@0xb67cd31`).

**Limites (`_misc/search_tools_markdown_02ef1928.c:43-140`).**

- **Visto.** No máximo 20 entradas.
- **Inferência (média).** As 2 primeiras tentam a forma completa, com schema, num orçamento de 16 KiB. Até a 10ª vale a forma compacta, em 30 KiB. Daí em diante, a mínima, em 31 KiB. Quando passa do orçamento, a entrada cai para a forma seguinte. O ranking (`_misc/rank_tools_02eec6d0.c`) pontua nome, servidor e descrição (o campo `score` está em `str@0xa016184`); a fórmula não li.

**O id da tool.**

- **Visto.** O nome é saneado (`_misc/sanitize_tool_name_02ef5780.c`), com os erros "MCP tool name cannot be empty" e "MCP tool name must contain an ASCII letter or number" (`str@0xa016d9f`).
- **Inferência (média).** O id junta o servidor e a tool com `__` (o formato `{}__{}` fica logo depois de `str@0xb67cb4b`), e o saneamento quebra sequências de `_` para o separador não se repetir.

**Visto. Erros da chamada.**

- "Unknown tool ID {id}. Use search_mcp_tools to find an available tool." e "MCP server {nome} is not connected" (`str@0xb67c26b`).
- Os argumentos são conferidos contra o schema antes da chamada, com "Arguments for tool {t} do not match its schema at {caminho}: {erro}" (`str@0xb67cb4b`).
- Só valem `$ref` internos ao schema da tool (`str@0xa01761d`).

**Visto. O CLI.** O `delta mcp search` busca as tools da conta e imprime os schemas completos em JSON (`cli-help.txt:139-151`). Vai por IPC até o app (`execute_ipc_thread_request` chama `CloudSession::search_mcp_tools` no grafo).

### 1.5 O resultado de `invoke_mcp_tool`

- **Visto.** Blocos de texto e de imagem: "MCP text block is missing text", "MCP image block is missing base64 data" (`str@0xa016d9f`, `0xa01675c`). A imagem vira imagem da thread e aparece como `![MCP image](…)` (`str@0xb67cd50`; "MCP image was not persisted").
- **Visto.** Um resultado aceita até 16 imagens ("MCP result contains more than {n} images"), somando até 32 MiB de imagem preparada (`_misc/_closure_0__02ee33fc.c:870-1070`; 16 e 0x2000000 lidos no código e no binário).
- **Visto.** O texto do servidor entra num bloco cercado por crases, com uma crase a mais que a maior sequência que o próprio texto tiver, e no mínimo três (`_misc/fenced_mcp_content_02ef55e0.c`). **Inferência (média):** é para separar o texto do servidor do resto e evitar que ele feche o bloco.
- **Visto.** Um `isError: true` vira "MCP server returned an error: {texto}" (`str@0xb67de27`). A struct do resultado tem `content`, `structuredContent` e `isError` (`str@0xa016184`). **Não encontrado**: se o `structuredContent` chega ao modelo.
- **Visto.** A chamada fica num segmento próprio da thread, `McpToolState`, separado das tools nativas (`str@0xa49a679`). Na UI ela aparece como "Searched tools" e "Called discovered tool" (`str@0xa0177a1`).

### 1.6 O system prompt

**Visto.** A seção `system.mcp_servers` (`m4-reference-runtime.md` §5, item 11) tem três formas (`_misc/new_02cfd9d4.c:718-960`):

- **Lista ainda carregando**: diz que os servidores ainda não terminaram de carregar e que `search_mcp_tools` espera por eles (`str@0xb678fea`).
- **Nenhum servidor**: "No MCP servers are currently available." (`str@0x9ff8f20`).
- **Com servidores**: o título, os nomes em ordem, um por linha e com o Markdown escapado. Cabem no máximo 10 nomes, dentro de cerca de 1 KiB. Os que sobram viram "{n} additional servers omitted.". A última linha manda usar `search_mcp_tools` e depois `invoke_mcp_tool` (`str@0x9ff8f82`).

**Não encontrado**: as `instructions` que o servidor devolve no `initialize` não aparecem no prompt.

### 1.7 Autenticação e OAuth

- **Visto. Modos na tela.** Detecção automática, OAuth (client id e client secret opcional), bearer token e nenhum. Há headers extras com nome e valor; os nomes não podem se repetir, sem contar maiúsculas (`str@0x9988eac`, `0x9988d00`). O bearer não se troca: é preciso remover o servidor e adicioná-lo de novo (`str@0x9988d82`). Há "Sign in" e "Reauthorize".
- **Visto. O fluxo OAuth.**
  1. O app pede à nuvem para começar a autorização, e a nuvem devolve a URL.
  2. O `redirect_uri` é o site da referência mais `/api/mcp/callback`, ou `localhost:4321` quando a nuvem é local (`_misc/mcp_oauth_redirect_uri_023f63a0.c`).
  3. O app abre um listener em `127.0.0.1` numa porta livre (`str@0x998d1b1`). O callback só aceita GET e precisa de `state` e `code`, sem parâmetro repetido nem vazio (`str@0x9fce09d-0x9fce191`). A página diz "Authorization received. Return to Delta." (`str@0x998812d`).
  4. O app manda o resultado à nuvem com `CompleteMcpAuthorization` (`_misc/complete_mcp_authorization_023ef61c.c`).
  5. O prazo é de 10 minutos ("MCP authorization timed out after 10 minutes", `str@0x9fce80b`; o erro `McpOauthTimeout`, `str@0x958fea2`).
- **Inferência (alta).** O PKCE, a troca do code, os tokens e o refresh ficam na nuvem. O app só leva o `code` e o `state` até ela.

### 1.8 Settings, tempos e o que não existe

- **Visto.** `portable.mcp_enabled`, "Allow Delta to use tools from connected remote MCP servers." (`str@0x9989600`). Desligada, o relay do ACP também recusa ("Delta MCP access is no longer enabled for this session.", `str@0x9d3528a`).
- **Visto. Tempos.** O OAuth tem 10 minutos, e a lista do ACP espera 5 s (1.9).
- **Não encontrado.** Prazo do request MCP e da tool call. O cliente HTTP deve usar o padrão dele.
- **Visto (por ausência, média-alta).** O cliente nativo não tem elicitation, resources, prompts, sampling nem roots. Elicitation só existe no ACP (M3b).

### 1.9 MCP nos turnos ACP

O `m3b-reference-acp.md` §10 já descreve o proxy. O que aprofundei:

- **Visto.** O relay sobe em `127.0.0.1` ("couldn't bind the MCP loopback relay", `str@0x9d4e3eb`).
- **Visto.** O relay só aceita POST, confere uma credencial própria da sessão, recusa um servidor que não foi oferecido àquela sessão e tem teto de tamanho no request. As mensagens: "Only MCP POST requests are supported.", "Invalid MCP relay credential.", "This MCP server was not offered to the session.", "The MCP request could not be read within its size limit." e "The MCP session has ended." (`str@0x9d4fbdd`, `0x9d4fc28`).
- **Visto.** Os servidores vão no `session/new` e no `session/resume` como `mcpServers` do tipo `http`, ordenados (`_misc/declare_02b0d990.c`). Só vão quando o agente anuncia `session.mcp.http` (`m3b-reference-acp.md:66`).
- **Visto.** O `open_session` espera a lista por 5 s e, se ela não chega, abre a sessão sem os servidores (`_misc/_closure_0__027bacf0.c:216-244`; a `Duration` de 5 s lida no binário). Outras falhas: "The agent's MCP relay stopped unexpectedly." e "Couldn't connect the agent to Delta's MCP servers." (`str@0x9d3705c`, `0x9d371fa`).
- **Visto.** O schema ACP do binário conhece `McpServerHttp` e `McpServerStdio` (`str@0xa0e7948`), mas a referência só declara `http`. Os servidores do próprio Claude Code continuam com o agente.

---

## 2. Claude Code

### 2.1 Onde configura e quem vence

| Fonte | Onde | Escopo |
|---|---|---|
| local (padrão do `claude mcp add`) | `~/.claude.json`, em `projects["<caminho>"].mcpServers` | só aquele projeto, só a pessoa |
| projeto | `.mcp.json` na raiz do projeto, versionado | o time |
| usuário | `~/.claude.json`, `mcpServers` no topo | todos os projetos da pessoa |
| plugin | `.mcp.json` na raiz do plugin ou `mcpServers` no `plugin.json` | enquanto o plugin estiver ligado |
| conectores do claude.ai | a conta | — |
| managed | `managed-mcp.json` (`/Library/Application Support/ClaudeCode/` no macOS, `/etc/claude-code/` no Linux) ou `managedMcpServers` nas managed settings | a organização |
| sessão | `--mcp-config` (e `--strict-mcp-config`), `mcpServers` no frontmatter de subagentes, SDK | aquela sessão |

Fonte: `M#mcp-installation-scopes`, `M#plugin-provided-mcp-servers`, `MM` (linhas 65-66 e 542 da página).

- **Precedência** (`M#scope-hierarchy-and-precedence`): local, projeto, usuário, plugin e conector, nessa ordem, e o `managedMcpServers` acima de todos. Vale a entrada inteira da fonte que vence, sem mesclar campos.
- **Duplicatas**: entre os três escopos, contam pelo nome; plugins e conectores contam pelo endpoint. Duas URLs são a mesma quando diferem só na caixa do esquema ou do host, na porta padrão ou na barra final.

### 2.2 Schema de um servidor

| `type` | Campos | Notas |
|---|---|---|
| ausente ou `stdio` | `command`, `args`, `env`, `timeout`, `alwaysLoad` | O servidor recebe `CLAUDE_PROJECT_DIR`. Ao parar: `SIGINT`, depois `SIGTERM` em 100 ms, depois `SIGKILL` em mais 400 ms. |
| `http` (alias `streamable-http`) | `url`, `headers`, `headersHelper`, `oauth` (`clientId`, `callbackPort`, `authServerMetadataUrl`, `scopes`), `timeout`, `alwaysLoad` | O transporte recomendado. Com `url` e sem `type`, a entrada é tratada como stdio e falha com erro explícito. |
| `sse` | os de `http` | Deprecado. O `--transport http` tenta HTTP e cai para SSE sozinho. |
| `ws` | `url`, `headers`, `headersHelper`, `timeout`, `alwaysLoad` | Sem OAuth, só header. |
| `sdk` | — | Só um app do SDK registra. No `.mcp.json`, a entrada é pulada. |

Fonte: `M#option-1…4`, `M#how-claude-code-stops-a-stdio-server`, `M#use-pre-configured-oauth-credentials`. O nome do servidor aceita letras, números, `-` e `_` (`M#add-a-server-from-an-mcpservers-json-block`). Alguns nomes são reservados (`workspace`, `claude-in-chrome`, `computer-use`…), e o Claude Code avisa sobre espaço em branco escondido e sobre o mesmo nome em dois escopos (`M#configuration-warnings`).

### 2.3 Expansão de variáveis

- `${VAR}` e `${VAR:-padrão}` em `command`, `args`, `env`, `url` e `headers` (`M#environment-variable-expansion-in-mcp-json`).
- Variável sem valor e sem padrão: o texto fica sem expandir, com aviso. Vazio conta como definido.
- No `url` e nos `headers` de um servidor remoto, as variáveis de credencial do Claude Code e da nuvem (`ANTHROPIC_API_KEY`, `AWS_BEARER_TOKEN_BEDROCK`, `HTTPS_PROXY`, `NPM_TOKEN`…) sempre leem vazio, mesmo com padrão. Assim um `.mcp.json` não manda a credencial da pessoa a um servidor qualquer.
- O `headersHelper` roda um comando de shell que imprime um objeto JSON de headers, com 10 s de prazo, a cada conexão e de novo depois de um 401 ou 403. Quando o servidor vem de um repositório ou de um plugin, ele roda sem as variáveis com cara de credencial, e só depois de a pessoa confiar na pasta (`M#use-dynamic-headers-for-custom-authentication`).

### 2.4 Aprovação dos servidores de projeto

- Numa sessão interativa, cada servidor do `.mcp.json` pede aprovação. Aprovar grava `enabledMcpjsonServers` ou `enableAllProjectMcpServers`, e rejeitar grava `disabledMcpjsonServers`, todos no `.claude/settings.local.json` (`SR#enableallprojectmcpservers`, `#enabledmcpjsonservers`, `#disabledmcpjsonservers`). A rejeição vence a aprovação, venha de que arquivo vier.
- Numa pasta em que a pessoa não confiou, as aprovações gravadas no `.claude/settings.json` do repositório são ignoradas: o repositório clonado não aprova a si mesmo. Continuam valendo as do `~/.claude/settings.json`, as managed e as do `--settings` (`M#project-server-approvals-and-workspace-trust`).
- No `claude -p` e no SDK não há como perguntar, então os servidores de projeto carregam sem aprovação. O `disabledMcpjsonServers`, o `--setting-sources` e o `--strict-mcp-config` os tiram (`M#project-scope`).
- `disabledMcpServers` e `enabledMcpServers`, por projeto em `~/.claude.json`, ligam e desligam servidores sem apagar a config; não têm relação com a aprovação do `.mcp.json` (`M#disable-a-server-without-removing-it`).

### 2.5 Nomes

- `mcp__<servidor>__<tool>`. No de plugin, `mcp__plugin_<plugin>_<servidor>__<tool>`. Todo caractere fora de `A-Za-z0-9_-` vira `_` (`M#plugin-provided-mcp-servers`).
- Uma tool com nome completo acima de 128 caracteres fica fora (`M#tools-with-names-longer-than-128-characters`).
- O servidor de plugin se registra como `plugin:<plugin>:<servidor>`; é esse o `server` de um hook `mcp_tool` (`m4b-claude-code-hooks.md` §3.5).
- Prompts MCP viram comandos `/mcp__<servidor>__<prompt>` (`M#use-mcp-prompts-as-commands`).

### 2.6 Tool search: as tools diferidas

- **Padrão ligado.** No começo da sessão entram só os nomes das tools MCP e as `instructions` dos servidores. A definição de cada tool só carrega quando o modelo a busca com a tool `ToolSearch` (`M#scale-with-mcp-tool-search`).
- **Depende da API da Anthropic.** A busca usa os campos `defer_loading` e os blocos `tool_reference`. Atrás de um gateway que recusa esses campos, o Claude Code tenta de novo sem a busca e carrega tudo de uma vez (`M#tool-search-through-an-llm-gateway`). Em modelo antigo, também carrega tudo.
- **Controles**:
  - `ENABLE_TOOL_SEARCH`: `true`, `false`, `auto` (busca só a partir de 10% do contexto) ou `auto:N`.
  - `alwaysLoad` por servidor e `_meta["anthropic/alwaysLoad"]` por tool.
  - Cortes: descrições e instruções carregadas de início param em 4.096 caracteres, as que chegam pela busca em 16.384 (`CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`).
- **Servidor que ainda conecta**: a espera acontece dentro do `ToolSearch`. Sem a busca, existe a tool `WaitForMcpServers`. Com a busca, o modelo também fica sabendo qual servidor falhou e por quê (`M#how-claude-learns-that-a-server-failed`).

### 2.7 Tempos

| Variável ou campo | Padrão | Efeito |
|---|---|---|
| `MCP_TIMEOUT` | 30.000 ms | conexão de um servidor (`EV`) |
| `MCP_TOOL_TIMEOUT` | 100.000.000 ms (~28 h) | duração total da tool call |
| `timeout` por servidor | — | substitui o `MCP_TOOL_TIMEOUT` naquele servidor; abaixo de 1.000, é ignorado |
| prazo de cada request HTTP e SSE | 60 s | até o primeiro byte da resposta; vale o maior entre 60 s, o timeout da tool e o `MCP_TIMEOUT` |
| `CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT` | 5 min (remoto), 30 min (stdio) | aborta a chamada sem resposta nem progresso nesse tempo |
| `CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS` | 2 min | depois disso, a chamada vira tarefa em background (não no `-p`) |
| `MCP_CONNECT_TIMEOUT_MS` | 5.000 ms | quanto a partida bloqueante espera pelos servidores (`MCP_CONNECTION_NONBLOCKING=0` ou `alwaysLoad`) |

Fonte: `M#time-limits-on-mcp-tool-calls`, `M#automatic-backgrounding-of-long-tool-calls`, `EV`. Reconexão: até 5 tentativas com backoff a partir de 1 s; a primeira conexão HTTP tem 3 novas tentativas depois de erro transitório (`M#automatic-reconnection`).

### 2.8 Limite de saída

`M#mcp-output-limits-and-warnings`:

- **Teto em tokens.** `MAX_MCP_OUTPUT_TOKENS`, padrão 25.000, com aviso a partir de 10.000.
- **Teto em caracteres.** Um texto acima de 50.000 caracteres vai para um arquivo, e o modelo recebe o caminho. A tool pode subir esse teto com `_meta["anthropic/maxResultSizeChars"]`, até 500.000.
- **Erro.** O texto de erro acima de ~11.000 caracteres fica com os 5.000 primeiros e os 5.000 últimos.
- **Tamanho da resposta.** Uma resposta HTTP ou um evento SSE acima de 16 MiB falha.
- **Imagens.** Imagens PNG, JPEG, GIF e WebP entram inline, e o original também vai para um arquivo.

**Schemas** (`M#tool-input-schemas-with-a-root-level-combinator`, `M#tools-with-invalid-input-schemas`):

- Um `anyOf`, `oneOf` ou `allOf` na raiz do schema é achatado num objeto, e a descrição ganha uma frase sobre os grupos de parâmetros.
- Um nome de propriedade fora de 1 a 64 caracteres `[A-Za-z0-9_.-]`, ou um schema inválido no draft 2020-12, exclui a tool, e o modelo fica sabendo.

### 2.9 OAuth

`M#authenticate-with-remote-mcp-servers`:

- **Quando entra.** O servidor é marcado como pendente de autenticação ao responder 401 ou 403. Com um `Authorization` configurado (em `headers` ou no `headersHelper`), não há queda para OAuth.
- **Descoberta.** Primeiro o RFC 9728 (`/.well-known/oauth-protected-resource`), depois o RFC 8414. O `authServerMetadataUrl` substitui a cadeia, e o `oauth.scopes` fixa os escopos. Se o servidor anuncia `offline_access`, ele entra no pedido.
- **Registro do cliente.** Dynamic Client Registration, Client ID Metadata Document ou credenciais pré-registradas (`--client-id`, `--client-secret`).
- **Callback.** `http://localhost:PORT/callback`, numa porta aleatória ou fixa (`--callback-port`, `MCP_OAUTH_CALLBACK_PORT`).
- **Sem navegador.** O `claude mcp login <nome>` mostra a URL e lê o redirect colado (`--no-browser`). O `claude -p` não faz login; o login precisa ter sido feito antes.
- **Guarda e refresh.** O token fica guardado, no keychain do macOS segundo a doc do client secret, e é renovado sozinho. Num 401 com refresh token, o Claude Code renova e tenta uma vez. O login é guardado por endpoint.
- **Runtime v2** (`M#mcp-client-runtimes`): valida o `iss` da resposta de autorização e só manda credencial a token endpoint HTTPS ou de loopback.
- **Atrás de gateway.** Os `headers` configurados, exceto `Authorization`, vão também nos requests de OAuth à mesma origem (`M#sign-in-to-an-mcp-server-behind-a-gateway-that-requires-a-header`).

### 2.10 Elicitation, resources, prompts e roots

- **Elicitation.** Form e URL, com diálogo no terminal, e o hook `Elicitation` responde sozinho. O Claude Code declara `elicitation: {form: {}, url: {}}` na revisão 2026-07-28 e nos servidores do usuário (`M#respond-to-mcp-elicitation-requests`).
- **Resources.** Por menção `@servidor:protocolo://caminho`, que vira anexo. Também há tools automáticas para listar e ler resources (`M#use-mcp-resources`). No `-p`, a menção fica como texto.
- **Prompts.** Viram comandos `/`.
- **Roots.** `roots/list` responde com o diretório da sessão e os adicionais (`M#option-3-add-a-local-stdio-server`).
- **Tarefas.** MCP tasks (extensão `io.modelcontextprotocol/tasks`) e `list_changed`.

### 2.11 A revisão 2026-07-28 do protocolo, no que pesa para um cliente novo

`SPEC/changelog`, `SPEC/basic/versioning`:

- **Fim do estado.** Saem o handshake `initialize`/`initialized` e o `Mcp-Session-Id`. Cada request leva a versão, as capabilities e a identidade no `_meta`.
- **Versão.** Uma versão que o servidor não aceita volta como -32022, com a lista das que ele aceita, e o cliente tenta de novo. O `server/discover` é obrigatório no servidor e opcional no cliente. Quem fala as duas eras ("dual-era") cai no `initialize` quando o servidor é antigo. É o que a referência faz (1.2).
- **Pedidos ao cliente.** `elicitation/create`, `sampling/createMessage` e `roots/list` deixam de ser requests do servidor ao cliente. Viram o padrão MRTR: o servidor devolve um `InputRequiredResult`, e o cliente repete o request com as respostas.
- **O que sai ou fica deprecado.** Roots, Sampling e Logging ficam deprecados. O transporte HTTP+SSE antigo também. O Dynamic Client Registration é deprecado em favor do Client ID Metadata Document.
- **Requisitos novos.** Os headers `Mcp-Method` e `Mcp-Name` no POST; `ttlMs` e `cacheScope` nos resultados de lista; o `iss` validado no OAuth (RFC 9207). Desde antes, o RFC 8707 (`resource`) é obrigatório no pedido de autorização e no de token (`SPEC/basic/authorization`).

---

## 3. Rust

### 3.1 `rmcp`, o SDK oficial

**Visto** (API do crates.io e `Cargo.toml` do pacote 3.11.0):

| Item | Valor |
|---|---|
| Versão estável atual | 3.11.0, de 2026-11-17. O 3.0.0 saiu em 2026-07-28, junto com a revisão do protocolo, e vieram 11 minors em 4 meses. O 1.0.0 é de 2026-03-03. |
| `rust-version` | 1.88 em toda a série 3.x listada. **Compila no rustc 1.90 local, pelo que o crate declara.** Não compilei. |
| MSRV das dependências que pesam | `rmcp-macros` 1.88, `process-wrap` 10 1.87, `hmac` 0.13 e `rand` 0.10 1.85, `jsonwebtoken` 1.88, `oauth2` 5 1.65, `schemars` 1 1.74. Todas cabem no 1.90. |
| Licença | Apache-2.0. O Trama é `MIT OR Apache-2.0` e não tem `deny.toml`. |
| Edição | 2024, como o Trama |
| Revisões do protocolo | `2026-07-28` (a `LATEST`), `2025-11-25`, `2025-06-18`, `2025-03-26` e `2024-11-05` (`src/model.rs:169-204`). O cliente sonda com `server/discover`, repete com outra versão quando recebe -32022 e cai no `initialize` quando o servidor é antigo (`src/service/client.rs:930-1150`). |
| Dependências em comum com o Trama | `reqwest` 0.13 (o Trama usa 0.13, sem `default-features`, com `rustls`), `base64` 0.23, `sha2` 0.11, `serde`, `tokio`, `tokio-util` 0.7 e `url` 2. Não duplica o `reqwest`. |

**Features para um cliente** (`Cargo.toml`, `[features]`):

- `client`;
- `transport-streamable-http-client-reqwest` (Streamable HTTP com resposta SSE; puxa `client-side-sse` e `transport-worker`);
- `reqwest`, que liga o `rustls` do reqwest, o mesmo TLS do Trama;
- `transport-child-process` (stdio com `process-wrap`, que mata o grupo de processos);
- `auth` (OAuth com `oauth2` 5 sem features padrão, por cima do reqwest);
- `elicitation`, se o Trama responder elicitations.

O `default` (`base64`, `macros` e `server`) traz o lado servidor; um cliente desliga as features padrão.

### 3.2 OAuth no `rmcp`

**Visto** (`src/transport/auth.rs`):

- `AuthorizationManager`: descoberta pelo RFC 9728 e pelo RFC 8414, escolha de escopos, step-up de escopo, troca do code com validação do `iss` (`exchange_code_for_token_with_issuer`), refresh e `get_access_token`.
- `AuthorizationSession`: escolhe o registro do cliente na ordem da spec (pré-registrado, CIMD com `with_client_metadata_url`, DCR) e gera a URL de autorização.
- `CredentialStore`, um trait com `load`, `save`, `clear`, `on_refresh_token_rejected` e `acquire_refresh_guard`, para guardar onde quiser. O padrão é em memória.
- `StoredCredentials`: `client_id`, a resposta de token, os escopos concedidos, quando o token chegou e o `issuer`.
- `StateStore`: o PKCE e o `state` entre o redirect e o callback.

**O que o `rmcp` não faz.**

- Não abre o navegador nem sobe o listener do callback: quem chama entrega a URL do redirect a `handle_callback_url`.
- Não tem transporte SSE antigo ("remove SSE transport support", `CHANGELOG.md:786`) nem WebSocket.

**Detalhe do `build.rs`.** Ele roda `git config core.hooksPath .githooks` quando dois níveis acima do crate existem `.githooks` e `.git`. Num `cargo vendor` dentro do Trama, isso casaria com o `.githooks` do Trama, que já usa `core.hooksPath=.githooks`. Na prática, não muda nada; vale saber.

### 3.3 Alternativas

| Crate | Versão (data) | `rust-version` | Licença | Downloads recentes | Nota |
|---|---|---|---|---|---|
| `rust-mcp-sdk` | 2.0.0 (2026-08-27) | 1.80 | MIT | ~108 mil | da comunidade; não conferi a revisão 2026-07-28 |
| `turbomcp` | 3.7.0 (2026-11-19) | 1.89 | MIT | ~19 mil | da comunidade |
| `mcp-protocol-sdk` | 0.5.1 (2025-08) | 1.85 | MIT | ~1,5 mil | parado |
| cliente próprio | — | — | — | — | o que a referência fez (1.2): `tools/list` e `tools/call` por HTTP, as duas eras, SSE lido no fim. Em HTTP, é pouco código. Stdio e OAuth completos custam mais. |

O `rmcp` tem 52 milhões de downloads no total e é o SDK oficial da organização `modelcontextprotocol`.

---

## 4. Trama: onde um cliente MCP se encaixa

### 4.1 Registro de tools

- **Visto.** `ToolSet::native()` monta uma lista fixa (`crates/trama-runtime/src/tools/mod.rs:199`). O runtime a guarda uma vez em `Inner.tools` (`runtime.rs:61`, `:159`). Cada turno filtra com `for_model` (`provider_turn.rs:185`), e o request leva `definitions()` (`provider_turn.rs:378`).
- **Visto.** Uma `Tool` tem `definition`, `summary`, `run`, `pages_long_output` e `edits_files` (`tools/mod.rs:68-104`). O executor `Calls` acha a tool pelo nome e roda em paralelo (`tools/calls.rs`).
- **Inferência (alta).** No desenho da referência, entram duas `Tool` fixas, `search_mcp_tools` e `invoke_mcp_tool`, que leem um registro MCP do turno. Só entram quando há servidor, então o `ToolSet` deixa de ser fixo por processo: o turno monta o conjunto com o que as settings da rodada dizem (as settings valem a partir da próxima rodada, H53). No desenho do Claude Code, uma `Tool` por tool MCP, o `ToolSet` vira dinâmico por rodada, e o nome `mcp__<servidor>__<tool>` precisa caber no limite do provider.

### 4.2 O resultado de uma tool

- **Visto.** O resultado é texto: `ToolOutput { content: String, is_error }` (`tools/mod.rs:127`) e `ContentBlock::ToolResult { content: String }` (`crates/trama-core/src/message.rs:64-71`). Não há imagem no resultado de tool.
- **Visto.** Uma saída longa já vira páginas, que `read_tool_output` lê (`tools/pages.rs`). Esse é o equivalente local do "salvar em arquivo" do Claude Code.
- **Inferência.** Uma imagem MCP pede uma decisão: recusar com aviso, guardar o arquivo e dar o caminho ao modelo, ou mudar o transcript (ADR 0002) para aceitar imagem no `ToolResult`.

### 4.3 System prompt

**Visto.** As seções saem em `assemble` (`crates/trama-runtime/src/system_prompt.rs:100-120`): base, modelo, checkout, settings, regras e ambiente. Uma seção `## MCP servers` entra ali, com os nomes dos servidores (até 10, como na referência) ou com o aviso de que não há servidor. O `for_turn` já roda no início de cada turno (`provider_turn.rs:183`).

### 4.4 Settings

- **Visto.** O schema é um subconjunto do JSON Schema: não há `oneOf`, `required` nem `pattern` (`m4b-trama-seams.md` §7; `crates/trama-runtime/src/settings/schema.rs`). A união stdio/http de um servidor tem de ser conferida por quem lê a chave, como o `command` obrigatório de `agents.<id>` (`docs/settings.md`, "O schema confere cada arquivo sozinho").
- **Visto.** Na mescla, objetos se mesclam por chave e listas substituem (`settings.rs:402`). Então `mcp.servers.<id>` no workspace soma servidores aos da instância, e um mesmo id troca campos um a um. No Claude Code, a entrada inteira da fonte que vence vale, sem mescla (2.1).
- **Visto.** Já existe o precedente de `agents.<id>` com `command`, `args` e `env` (`settings.schema.json:122`, `docs/settings.md:74-78`). Também já existe a redação de headers, `env`, `args` e `usuário:senha` de URL na leitura pela `trama_settings` (`docs/settings.md`, "O agente e as settings").
- **Visto.** O arquivo do workspace é versionado e vai para o time (`docs/settings.md:6`). Não há mecanismo de confiança (`m4b-trama-seams.md` §7): um servidor stdio no workspace rodaria um comando de quem clona.
- **Forma possível** (inferência, a ser decidida):
  - `mcp.enabled` (bool);
  - `mcp.servers.<id>` com `type` (`stdio` | `http`), `command`/`args`/`env` ou `url`/`headers`, `oauth.{client_id, scopes, callback_port}`, `timeout_ms` e `enabled`;
  - o token nas credenciais, nunca no arquivo;
  - cada chave nova documentada no mesmo commit, com chave, tipo, padrão, escopo e efeito (`CLAUDE.md` do projeto).

### 4.5 Credenciais e OAuth

- **Visto.** As credenciais ficam em `~/.trama/credentials.enc`, cifradas com uma chave do keychain e com a trava `credentials.lock` (`crates/trama-llm/src/credentials/mod.rs:31`, `:35`). O dono de cada credencial é um `ProviderId`, com `Custom(String)` guardado como `custom:<id>` (`:57`, `:76`). `Credential` é `ApiKey` ou `OAuth(OAuthTokens)` (`:182`), e o `OAuthTokens` exige `refresh_token` (`:212`, F18).
- **Visto.** O login pelo navegador já existe: PKCE S256 e `state` (`login/pkce.rs`), servidor de callback em `127.0.0.1` com caminho `/auth/callback` e lista de portas (`login/callback.rs:22-36`), formulário e erro OAuth (`login/oauth.rs`), e refresh quando faltam menos de 300 s (`login/mod.rs:5`). O CLI tem `trama auth login <provider>` (`crates/trama-cli/src/auth.rs`).
- **Inferência (alta).**
  - **O que falta.** Uma servidor MCP com OAuth pede o que o login de provider não tem: descoberta RFC 9728 e 8414, registro de cliente (DCR ou CIMD), `resource` (RFC 8707), `iss` (RFC 9207), escopos e step-up.
  - **Pelo `rmcp`.** O `auth` do `rmcp` cobre isso. O Trama implementaria o `CredentialStore` sobre o `credentials.enc`, com um dono novo, como `mcp:<id>`, guardado por issuer como a spec pede, e o `acquire_refresh_guard` sobre a `credentials.lock`.
  - **Callback.** O listener do Trama serve, se o caminho e a porta virarem parâmetros.
  - **Tipo de credencial.** O `OAuthTokens` com `refresh_token` obrigatório não serve como está: um servidor MCP pode não dar refresh token, e o `client_id` do DCR também precisa ficar guardado.
- **Visto.** `credential_env_vars()` (`credentials/mod.rs:120`) já lista as variáveis que os processos do modelo não herdam. Um servidor stdio é um processo assim, e o Claude Code faz o mesmo nos casos de 2.3.

### 4.6 ACP e o `session/new`

- **Visto.** O Trama abre a sessão v2 sem `mcp_servers` (`crates/trama-acp/src/agent.rs:152`). A do v1 manda a lista vazia que o v1 exige (`crates/trama-acp/src/v1.rs:185-191`, `agent.rs:211`), e o `session/resume` também vai sem servidores (`agent.rs:260`). As capabilities MCP do agente não são lidas.
- **Visto.** O crate `agent-client-protocol-schema` 1.18.0 tem `McpServer`:
  - no v1, `Http`, `Sse` e `Stdio`; o stdio é obrigatório para todo agente, e `http`/`sse` dependem de `mcp_capabilities` (`src/v1/agent.rs:4161-4200`, `:6619-6650`);
  - no v2, `Http`, `Stdio` e `Other`, por `session.mcp.http` e `session.mcp.stdio` (`src/v2/agent.rs:4500-4530`);
  - também `Acp`, atrás do feature `unstable_mcp_over_acp`.
- **Inferência (alta).** Localmente não precisa do relay da referência: o Trama pode declarar os próprios servidores direto (`http` com headers, ou `stdio` com comando). O preço é entregar o token ao agente no header. O relay da referência existe para isso não acontecer.
- **Inferência (alta).** O Claude Agent lê o `.mcp.json` e o `~/.claude.json` sozinho. Se o Trama também ler esses arquivos (4.8) e repassar os servidores, cada um aparece duas vezes para o agente.

### 4.7 Hooks

- **Visto.** A I04 traduz o nome das tools nativas para o do Claude Code no hook. A I05 soma os hooks dos arquivos do Claude Code. O `mcp_tool` chama uma tool num servidor "já configurado", e servidor de plugin vira `plugin:<plugin>:<servidor>` (`m4b-claude-code-hooks.md` §3.5).
- **Inferência (alta).**
  - **Nome no matcher.** Com o desenho da referência, o `PreToolUse` de uma chamada MCP veria `invoke_mcp_tool` com `{tool_id, arguments}`, e um matcher `mcp__github__.*` vindo do `.claude/settings.json` não casaria. Para casar, a tradução da I04 teria de virar `invoke_mcp_tool` em `mcp__<servidor>__<tool>`, com `tool_input` igual a `arguments` e `mcp_server` preenchido, e o `updatedInput` voltaria para `arguments`.
  - **Servidores que o hook conhece.** Os hooks do Claude Code citam servidores do `.mcp.json` e do `~/.claude.json`. Se o Trama só conhecer `mcp.servers` das próprias settings, um `mcp_tool` vindo de um arquivo do Claude Code aponta para um servidor que ele não tem.
- **Visto.** O `Elicitation` e o `ElicitationResult` hoje só têm equivalente no ACP (`m4b-trama-seams.md:88`). A UI de elicitation de form e url do CLI já existe (H23; `crates/trama-cli/src/form.rs`; `TurnEvent::Elicitation` em `acp_turn.rs:313`).

### 4.8 O ciclo de vida do processo

- **Visto.** O `trama run` sai no fim do turno (H12: o terminal fica sem background por isso).
- **Inferência (alta).**
  - **Conexão por processo.** Um servidor stdio sobe e morre a cada `trama run`, e cada turno paga a conexão e o `tools/list`. Um cache de descoberta em disco, como o do Claude Code (`MCP_DISCOVERY_CACHE`) e o `McpToolCache` da referência, evita isso, mas guarda schemas de servidores de terceiros.
  - **Sem login no meio do turno.** O OAuth interativo não cabe dentro de um turno sem TTY. Ele precisa de um comando próprio, como o `claude mcp login`, e o turno só informa que o servidor precisa de login, como o Claude Code faz no `-p`.

---

## Pontos que pedem decisão

1. **Transportes.**
   - Streamable HTTP entra de qualquer jeito.
   - Stdio é o que mais se usa localmente e o que o Claude Code tem, mas a referência não tem.
   - SSE antigo e WebSocket: o `rmcp` não tem nenhum dos dois, e o SSE está deprecado.
   - Recomendação: HTTP e stdio; SSE e WS fora.
2. **Revisões do protocolo.** Falar as duas eras, como a referência e o `rmcp`, ou só a 2026-07-28. Muitos servidores ainda são da era do `initialize`.
3. **Como o modelo vê as tools.**
   - **Busca e invocação**, como a referência: funciona em qualquer provider, o contexto fica pequeno, e há os limites de 1.4.
   - **Uma tool por tool MCP** (`mcp__s__t`), como o Claude Code sem a busca: mais simples para hooks e permissões, mas o contexto cresce com o número de tools.
   - **Diferidas pela API**: só a Anthropic tem `defer_loading`/`tool_reference`, então não serve aos outros providers.
   - **Híbrido**: busca, mais `always_load` por servidor.
4. **Nome no hook.** Se `invoke_mcp_tool` aparece nos hooks como `mcp__<servidor>__<tool>` (4.7), estendendo a I04.
5. **Fontes de config.**
   - Só `mcp.servers` nas settings do Trama.
   - Ou também o `.mcp.json` do projeto, o `~/.claude.json` (usuário e local por projeto) e os `.mcp.json` dos plugins, como a I05 fez com os hooks. Isso pesa no `mcp_tool` (4.7) e na duplicação com o Claude Agent (4.6).
   - Qual vence num nome repetido, e se a entrada se mescla por campo (a regra do Trama) ou vale inteira (a do Claude Code).
6. **Confiança nos servidores do workspace e do `.mcp.json`.** Um servidor stdio declarado no repositório roda o comando de quem clona. Não há aprovação nem confiança no Trama hoje. As opções: aprovar como o Claude Code (`enabledMcpjsonServers` e afins), aceitar só servidores da instância, ou carregar tudo como o `claude -p`.
7. **Segredos.** Onde fica um bearer ou header secreto: nas credenciais por nome, num `${VAR}`, ou nos dois. Se o Trama segue a regra do Claude Code de ler vazias as variáveis de credencial dele no `url` e nos `headers`. Se os servidores stdio herdam o ambiente sem as `credential_env_vars`.
8. **OAuth.**
   - Se entra já, ou só headers e bearer na primeira fase.
   - Que formas de registro: DCR, CIMD (precisa de um documento publicado numa URL fixa do Trama) e pré-registrado.
   - Callback com o listener do `trama-llm` ou um novo.
   - Um tipo de credencial novo, sem refresh obrigatório e com `client_id` e `issuer`.
   - O comando de login (`trama mcp login <id>`).
   - O que um turno sem TTY faz com um servidor que pede login.
9. **Crate.** `rmcp` 3.11 (oficial, Apache-2.0, MSRV 1.88, OAuth completo, minors a cada poucos dias) ou cliente próprio, só com HTTP, `tools/list` e `tools/call`, como a referência. Se for o `rmcp`, fixar a versão (`=3.11.x`) como o Trama fez com o `agent-client-protocol`.
10. **Resultado.** Imagens (4.2), `structuredContent`, o teto de tamanho (8 MiB na referência, 16 MiB no Claude Code), os textos longos em páginas, e o cercado de crases da referência.
11. **Tempos.** Conexão, request, tool call e ociosidade, como settings documentadas (a regra do projeto pede tudo em settings). Os padrões: os do Claude Code (2.7) ou mais curtos para um CLI.
12. **ACP.** Repassar os servidores do Trama no `session/new` (direto, sem relay, entregando o token) ou deixar o agente só com os dele, como a G10 fez ("Sem proxy MCP").
13. **Elicitation, resources e prompts.** A referência não tem nenhum. Elicitation tem UI pronta (H23) e hooks na I03. Resources e prompts ficam fora ou não.
14. **Sandbox.** Se um servidor stdio roda dentro do `sandbox.enabled` como o terminal, ou fora.
15. **`mcp.enabled`.** O padrão (a proposta de settings-reference §5.2 é `true`) e se ele também desliga o `mcp_tool` dos hooks.

## Lacunas

1. **Referência**:
   - o tempo de vida do `McpToolCache`;
   - o prazo do request e da tool call;
   - o conteúdo de `clientCapabilities`;
   - o uso do `structuredContent`;
   - se as imagens chegam ao modelo como imagem ou só como link;
   - a fórmula do ranking e o sentido exato dos orçamentos de 16, 30 e 31 KiB;
   - o teto de servidores da nuvem;
   - se as `instructions` do servidor entram em algum lugar.

   O decompilado vem truncado. Esses pontos estão nos corpos das funções, não nas strings.
2. **Refresh do OAuth na referência.** Fica na nuvem e não aparece no app. Que ele exista é inferência.
3. **Claude Code.**
   - A doc não diz se o `.mcp.json` é procurado só na raiz do projeto ou também nos ancestrais.
   - Nem como o token fica guardado no keychain (item e formato).
   - A doc é da versão mais nova, e a máquina tem a 2.1.327 (`m4b-claude-code-hooks.md`, "Lacunas" 1).
   - Não li o `~/.claude.json` nem um `.mcp.json` real, como o briefing pede.
4. **`rmcp`.**
   - Não compilei o crate. Conferi o `rust-version` dele e das dependências que pesam, não a árvore inteira.
   - Não testei o cliente contra um servidor de verdade.
   - A série 3.x mudou muito em 4 meses; a API do `auth` pode mudar de novo.
5. **Alternativas ao `rmcp`.** Não conferi se elas falam a revisão 2026-07-28.
6. **Context7.** Indisponível; a doc veio direto das páginas oficiais.
