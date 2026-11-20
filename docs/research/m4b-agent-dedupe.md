# M4b — Hooks e servidores MCP repetidos entre o Trama e o executor do turno (I31)

Pesquisa só de leitura, feita em 2026-11-20, para a rodada da I31 (`docs/grill/m4b-grill-with-docs.md`): num turno ACP o agente recebe no `session/new` só os servidores MCP das settings do Trama, e nenhum hook ou servidor pode rodar ou ser entregue duas vezes. Esta nota não repete:

- `m3b-reference-acp.md` §10 e §11 (proxy MCP da referência, `_meta.claudeCode` da referência, hooks do agente);
- `m4b-reference-hooks.md` §12 (G09 contra o código, os 9 callbacks de hook do adapter);
- `m4b-claude-code-hooks.md` §5.2 (a frase da doc sobre o "mesmo handler") e "Lacunas" 4;
- `m4b-mcp.md` §1.9 (relay da referência), §2.1 (fontes e precedência no Claude Code), §2.4 (aprovação no `-p`) e §4.6 (o `session/new` do Trama sem servidores).

## Fontes e legenda

- **Adapter**: `claude-agent-acp` **0.109.0** (a `latest` do npm em 2026-11-20; a mínima do Trama é 0.100.0, `crates/trama-acp/src/install/mod.rs:43`), tag `v0.109.0`, commit `9f1ca6e`, clonado no scratchpad e lido, não executado. Caminhos como `src/v2/agent.ts:1094` são desse checkout.
- **Agent SDK**: `@anthropic-ai/claude-agent-sdk` **0.3.328** (a dependência do adapter), `sdk.d.ts` do pacote publicado.
- **Claude Code**: doc em Markdown de `code.claude.com/docs/en/<página>.md` (`hooks`, `mcp`, `settings-reference`, `cli-reference`, `changelog`, `agent-sdk/claude-code-features`, `agent-sdk/mcp`), e o binário local **2.1.329** (`~/.local/share/claude/versions/2.1.329`), lido com `strings -n 20`. Os nomes minificados (`RC`, `mM`, `VGs`, `Mk`) só valem nessa versão; cito junto um literal que acha o trecho.
- **Gemini CLI**: código da tag **v0.70.0** (commit `8468962`, a `latest` do npm). A máquina tem a **0.41.2** instalada; o código lido é o da 0.70.0.
- **Antigravity CLI**: `agy` **1.5.13**, código fechado. Só `--help`, as strings do binário e a doc em `antigravity.google/docs`.
- **ACP**: `agentclientprotocol.com/protocol/{session-setup,initialization}.md` (v1) e `/protocol/v2/session-setup.md` (draft), e o crate `agent-client-protocol-schema` 1.18.0 do Trama.
- **Referência**: `~/Projects/delta/decompiled/` (ADR 0001).
- O MCP Context7 não está entre as tools desta sessão; a doc veio direto das fontes oficiais.

**[F]** = lido na fonte citada. **[I]** = inferência minha, com o grau.

---

## 1. Claude Agent pelo ACP

### 1.1 O que ele carrega sozinho

- **[F]** O adapter abre a query do SDK com `settingSources: ["user", "project", "local"]` e `cwd` = o `cwd` do pedido, que no Trama é a raiz do checkout (`src/v2/agent.ts:1094`, `:1123`; no v1, `src/v1/acp-agent.ts:10205`).
- **[F]** O que cada fonte traz, pela tabela de `agent-sdk/claude-code-features#control-filesystem-settings-with-settingsources`:
  - `user`: `~/.claude/settings.json` (hooks, `enabledPlugins`, permissões), `~/.claude/CLAUDE.md` e `rules/`, skills, commands e subagentes de `~/.claude/`;
  - `project`: `<cwd>/.claude/settings.json` e os hooks dele, **sem procurar nas pastas acima**; CLAUDE.md e `rules/` do cwd e dos ancestrais; skills, commands e subagentes do cwd até a raiz do repositório; e o `.mcp.json` do cwd (`agent-sdk/mcp#from-a-config-file`, linha 130 da página);
  - `local`: `.claude/settings.local.json` (também da raiz do repositório, quando o cwd está num git) e `CLAUDE.local.md`.
- **[F]** Fora do `settingSources`, sempre entram: managed settings (arquivo, MDM, servidor), o `~/.claude.json` inteiro, a memória automática e os conectores do claude.ai quando o login é do claude.ai ("What settingSources does not control", mesma página). `mcpServers: {}` não tira os conectores; o `strictMcpConfig` tira.
- **[F]** Os plugins seguem o `enabledPlugins` dessas fontes, somado chave a chave, com o projeto acima do usuário e o local acima do projeto (`settings-reference#enabledplugins`). Cada plugin traz hooks, servidores MCP, skills e agents.
- **[F]** Somam-se os callbacks de hook do próprio adapter, que são funções JS (`src/v2/agent.ts:1147-1167`, `withClientHooks` em `src/v2/setup.ts:41-50`). Detalhe em `m4b-reference-hooks.md` §12.
- **[F]** Hoje o Trama manda `_meta.claudeCode.options` com `env`, `extraArgs` e `settings.claudeMdExcludes` (`crates/trama-acp/src/meta.rs:22-31`). O `settings` vira a camada "flag settings" (`--settings`), a de maior prioridade entre as do usuário (`sdk.d.ts`, doc da opção `settings`; `src/session-env.ts:71-81`, `src/v2/agent.ts:1117-1122`).
- **[I, alta]** No Trama, "projeto" e "local" do Claude Agent são os arquivos da raiz do checkout. Num workspace com vários repositórios (ADR 0005), o Claude Agent não lê o `.mcp.json` nem o `.claude/settings.json` de um repositório que fica abaixo do cwd.
- **[I, média]** O escopo local do `~/.claude.json` (`projects["<caminho>"].mcpServers`) é chaveado pelo caminho do projeto. Quando o checkout do Trama não é a pasta original do repositório, os servidores locais da pessoa naquele repositório não entram no Claude Agent.

### 1.2 O `mcpServers` do `session/new`

- **[F]** Capabilities anunciadas:
  - no v2, `session.mcp: {stdio, http, acp}`, sem SSE, que o v2 não tem (`src/v2/initialize.ts:27-29`);
  - no v1, `mcpCapabilities: {http: true, sse: true, acp: true}` (`src/v1/acp-agent.ts:1866-1871`).
- **[F]** No v2, um `mcpServers` com dois servidores do mesmo `name`, ou com um transporte não anunciado, é recusado com `-32602` (`src/v2/session-requests.ts:131-143`).
- **[F]** `sdkMcpServers` (`src/mcp-servers.ts:38-73`) converte cada servidor ACP numa config do SDK, por nome:
  - `http`/`sse` com `url` e `headers`;
  - o sem `type`, stdio, com `command`, `args` e `env`;
  - o `acp` (MCP-over-ACP, instável) vira um endpoint HTTP local que repassa ao cliente.
- **[F]** Junção com o `_meta`: `mcpServers = { ...client?.mcpServers, ...served.configs }` (`src/v2/agent.ts:1029`; no v1, `src/v1/acp-agent.ts:10243-10246`). Num nome repetido, o servidor do `session/new` vence o do `_meta.claudeCode.options.mcpServers`.
- **[F]** O resultado chega ao Claude Code como `--mcp-config` ou pelo `initialize` do SDK (`mcpServersDelivery`, `src/claude-cli.ts:63-71`). Lá, são servidores de escopo `dynamic`.
- **[F, binário 2.1.329]** Como o Claude Code junta esses servidores com os dos arquivos:
  - Os dos arquivos e plugins são montados à parte, numa função que recebe os `dynamic`. Ela devolve `{}` quando há `strictMcpConfig`. O literal é `Co=(vt||or()||On()?Promise.resolve({servers:{}}):Oi.then(()=>Mk(ie,…)))`.
  - Dentro dela vale a precedência da doc: local > projeto > usuário > plugin, e o managed acima (`Object.assign({},plugins,user,project,local,managed)`).
  - Depois do filtro de política, a junção final é `let Vn={...Zc,...ua}`, com `Zc` = arquivos e `ua` = `dynamic`. **Num nome repetido, o servidor do `session/new` vale inteiro, e o do arquivo some.**
- **[F, binário]** Os servidores de plugin passam por um filtro de duplicata (`VGs`):
  - Um plugin cujo servidor tem a mesma assinatura de um servidor "configurado à mão" é suprimido. Contam como à mão os de usuário, projeto, local, managed e também os `dynamic`. O log diz `Suppressing plugin MCP server "…": duplicates manually-configured "…"`.
  - Exceção: um plugin que "conta como da organização" fica ao lado do servidor, e os dois rodam (`Keeping plugin MCP server … both will run`).
- **[F, binário]** A assinatura (`mM`):
  - stdio: `stdio:` + JSON de `[command, ...args]`. Entre dois plugins, entra também o `env` ordenado, sem `CLAUDE_PLUGIN_ROOT` e `CLAUDE_PLUGIN_DATA`; contra um servidor à mão, o `env` fica de fora.
  - remoto: `url:` + a URL normalizada. A normalização está na doc (`mcp#scope-hierarchy-and-precedence`): ignora a caixa do esquema e do host, a porta padrão e a barra final.
- **[F, doc]** Entre os três escopos, a duplicata conta só pelo nome (`mcp`, linha 838 da página). **[I, alta]** Por isso dois servidores à mão com nomes diferentes e o mesmo endpoint conectam duas vezes, e isso vale também entre um `dynamic` e um do `.mcp.json`. O código acima só compara endpoints quando o servidor é de plugin.
- **[F]** Os servidores do `session/new` com OAuth: o adapter dispara a autenticação deles depois da resposta do setup (`src/v2/setup.ts:135-142`).

### 1.3 O `_meta.claudeCode.options` e as opções do SDK

- **[F]** O contrato do adapter (`src/new-session-meta.ts:12-41`):
  - `options` vai ao SDK;
  - o adapter controla e ignora `cwd`, `includePartialMessages`, `permissionMode`, `canUseTool` e `executable`;
  - soma com os dele `hooks`, `mcpServers` e `disallowedTools`;
  - `tools` passa direto.
- **[F]** No v2, `settingSources` vem antes de `...client`, então o cliente pode trocá-lo (`src/v2/agent.ts:1094`, `:1108`; no v1, `:10205` antes de `:10232`).
- **[F]** Pelo mesmo spread, passam `strictMcpConfig`, `plugins`, `skills`, `settings`, `managedSettings`, `agents`, `allowedTools` e o resto das `Options`.
- **[F]** A tabela `OPTION_REBUILDS_SESSION` (`src/v1/session-fingerprint.ts:18-93`) classifica as opções:
  - `settingSources`, `strictMcpConfig`, `plugins`, `mcpServers`, `settings` e `skills` recriam a query numa retomada;
  - `hooks: false`, com o comentário "Callbacks and live objects: they cannot cross JSON-RPC".
- **[F]** Por isso um cliente JSON não manda hook por `options.hooks`, porque o SDK exige callbacks; o comentário em `src/v2/agent.ts:1185-1188` cita o erro `hooks.PreToolUse[0].hooks must be an array of callbacks`. **[I, alta]** Hooks em forma de dado vão em `options.settings.hooks`, na camada flag, e o Claude Code os roda como os de qualquer arquivo de settings.
- **[F]** O efeito de cada opção que importa aqui:

| Opção (`_meta.claudeCode.options…`) | Efeito | Fonte |
|---|---|---|
| `settingSources: []` (ou parcial) | Tira hooks, permissões, `enabledPlugins` e o `.mcp.json` daquela fonte, e também o CLAUDE.md e as skills. Sem `"project"`, nada de CLAUDE.md do projeto. | `sdk.d.ts` (`settingSources`), `claude-code-features` |
| `strictMcpConfig: true` | Só os servidores do `mcpServers` (e os de `agents` passados na chamada). Tira o `.mcp.json`, o usuário, os plugins, os conectores e o MCP do frontmatter dos agents. | `sdk.d.ts` (`strictMcpConfig`), `cli-reference` (`--strict-mcp-config`) |
| `settings.disableAllHooks: true` | Desliga os hooks de usuário, projeto, local e plugin. Os managed, os de plugin forçado pelo managed e os callbacks do SDK (os do adapter) continuam. | `settings-reference#disableallhooks`, `hooks#disable-or-remove-hooks` |
| `settings.enabledPlugins: {"p@m": false}` | Desliga um plugin na sessão; um forçado pelo managed não desliga. | `settings-reference#enabledplugins` |
| `settings.disabledMcpjsonServers` | Rejeita servidores do `.mcp.json` por nome; a rejeição vence a aprovação. | `m4b-mcp.md` §2.4 |
| `settings.deniedMcpServers` | Bloqueia por `serverName`, `serverCommand` (exato) ou `serverUrl` (com `*`), **inclusive os do `--mcp-config`**, ou seja, os do próprio Trama. | `settings-reference#deniedmcpservers` |
| `settings.disableClaudeAiConnectors` | Tira os conectores do claude.ai. | `settings-reference`, `mcp` |

- **[I, média]** O `disableAllHooks` na camada flag é lido depois da precedência e desliga "hooks" em geral, então os hooks que o Trama pusesse na mesma camada também parariam. A doc não diz isso dos hooks da camada flag; só diz que o `managedSettings` do SDK também para os do `settings`.
- **[F]** Só no v1 do adapter existe `_meta.claudeCode.emitRawSDKMessages`, que repassa as mensagens cruas do SDK como `_claude/sdkMessage`. Com ele, o `system/init` diria ao cliente que servidores, plugins e skills carregaram (`src/new-session-meta.ts:31-38`, `src/v1/acp-agent.ts:4595-4598`). O código do v2 não usa essa chave.

## 2. Antigravity (`agy acp`) e Gemini CLI

### 2.1 Antigravity CLI 1.5.13

- **[F, doc ACP]** O `agy acp` fala o ACP v1 por stdio. "The agent, its tools, and your settings come from Antigravity CLI." O `--process-per-session` é "Required for HTTP MCP servers that your editor configures" (https://antigravity.google/docs/ide/extensions/acp).
- **[F, `--help`]** O `agy acp` também tem `--include-default-customizations` (padrão `true`), que a doc não explica.
- **[F, doc MCP]** De onde vêm os servidores (https://antigravity.google/docs/mcp?tab=cli):
  - `~/.gemini/config/mcp_config.json`, global;
  - `<workspace>/.agents/mcp_config.json`;
  - `<plugin>/mcp_config.json` dos plugins habilitados.
- **[F, doc MCP]** Cada entrada tem um transporte só: `command` (stdio) ou `serverUrl`/`url` (Streamable HTTP). SSE e `httpUrl` não são aceitos. A doc não diz quem vence num nome repetido.
- **[F, doc de descoberta]** De onde vêm hooks, skills e regras (https://antigravity.google/docs/customization-discovery/):
  - no workspace, `.agents/` (ou `.agent/`, `_agents/`, `_agent/`), mais `AGENTS.md` e `GEMINI.md`, do cwd e das pastas de `--add-dir` até a raiz do repositório;
  - no pessoal, `~/.gemini/config/` (`rules/`, `skills/`, `agents/`, `plugins/`, `hooks.json`, `mcp_config.json`);
  - no CLI, também `~/.gemini/antigravity-cli/skills/` e `~/.gemini/skills/`.
- **[F, doc de descoberta]** Skill e agent de mesmo nome valem uma vez, pela precedência da página; regras não se substituem. Pela busca, a doc também põe hooks no `settings.json` principal e no `hooks.json` dos plugins.
- **[F, strings do binário, changelog]** "automatically namespacing plugin MCP servers as `<plugin>_<server>`": desde então, um plugin não colide pelo nome com um servidor do `mcp_config.json`.
- **[F, strings]** O Antigravity **não lê os arquivos do Claude Code em execução**. Só os copia quando a pessoa pede:
  - pela skill embutida `migrate-agent-settings`, que lê `~/.claude.json`, `.mcp.json` e `~/.claude/skills` e escreve um plugin em `~/.gemini/config/plugins/<nome>/`; ela diz que "Claude Code `hooks` and `permissions` in `settings.json`" não convertem;
  - pelo `agy plugin import claude`, que importa os plugins do Claude Code e converte os hooks `PreToolUse`, `PostToolUse`, `Stop` e `SessionStart` deles.
- **[F, strings]** O schema ACP do binário tem `MCPCapabilities json:"mcpCapabilities,omitempty"` e as funções `acp/mcp.(*Names).Assign`, `sanitizeMCPServerName`, `Fingerprint` e `FromConfig`. O changelog também tem "prompts no longer fail when the ACP client passes an MCP server whose name contains spaces". **[I, baixa]** O agy reescreve e atribui os nomes dos servidores do cliente e calcula uma impressão deles. A regra de junção com o `mcp_config.json` não aparece em nenhuma fonte.
- **[F, Trama]** O Trama descarta as capabilities do `initialize` do v1 (`crates/trama-acp/src/v1.rs:71-79`) e fica só com o `agentInfo`. Hoje ele não sabe se o agy anuncia `http`.

### 2.2 Gemini CLI (código da v0.70.0)

- **[F]** O modo ACP é `--acp`; `--experimental-acp` está deprecado (`gemini --help` da 0.41.2 local).
- **[F]** O `initialize` (`packages/cli/src/acp/acpRpcDispatcher.ts:86-102`) usa o SDK ACP 0.16.1 (v1), com `agentInfo.name: "gemini-cli"` e `mcpCapabilities: {http: true, sse: true}`. O stdio é obrigatório no v1.
- **[F]** `newSessionConfig` (`packages/cli/src/acp/acpSessionManager.ts:381-428`) parte de `settings.merged.mcpServers`. Cada servidor do `session/new` entra por cima pelo nome (`mergedMcpServers[server.name] = new MCPServerConfig(…)`) e vale inteiro.
- **[F]** As extensões entram depois (`packages/core/src/tools/mcp-client-manager.ts:375-410`):
  - duas extensões com o mesmo nome: a segunda é pulada;
  - um servidor das settings e um de extensão com o mesmo nome: os campos se mesclam, com as settings por cima.
  - **[I, média]** Não há comparação por endpoint no que li.
- **[F]** Hooks:
  - fontes `runtime`, `project`, `user`, `system` e `extensions` (`packages/core/src/hooks/types.ts:23-29`);
  - os das extensões em `<extensão>/hooks/hooks.json` (`packages/cli/src/config/extension-manager.ts:1137`);
  - dedup antes de rodar pela chave `${name}:${command}` (`types.ts:121-125`, `hookPlanner.ts:123-140`).
- **[F]** O código fora dos testes não cita `.claude/` nem `.mcp.json`. O Gemini CLI não lê os arquivos do Claude Code.
- **[I, alta]** As settings são `~/.gemini/settings.json`, `<projeto>/.gemini/settings.json` e as de sistema (`USER_SETTINGS_PATH`, `getSystemSettingsPath` em `packages/cli/src/config/settings.ts:84-126`). Não conferi os caminhos exatos.

## 3. Spec ACP

- **[F] v1** (`protocol/session-setup#mcp-servers`, `protocol/initialization#mcp-capabilities`):
  - formatos: stdio (`name`, `command`, `args`, `env`, sem `type`), `http` (`type`, `name`, `url`, `headers`) e `sse` (o mesmo, deprecado);
  - stdio é obrigatório para todo agente; `http` e `sse` dependem de `agentCapabilities.mcpCapabilities.{http,sse}`.
- **[F] v2** (`protocol/v2/session-setup#mcp-servers`, schema `v2/agent.rs:4500-4800`):
  - Todo servidor tem `type`.
  - `stdio`: `name`, `command` (**caminho absoluto**; relativo é `-32602`), `args` e `env` como `[{name, value}]`.
  - `http`: `name`, `url` e `headers`; os headers do transporte são do transporte.
  - Transportes próprios começam com `_`. Não há SSE. O instável `acp` é MCP-over-ACP.
  - As capabilities são `session.mcp.{stdio,http}` (e `acp`), e um transporte não anunciado é `-32602`.
  - No schema Rust, `McpServerStdio.command` é `AbsolutePath`.
- **[F] v2** "Each server `name` MUST be unique within `mcpServers`. Agents reject duplicates with `-32602`."
- **[F] v2** No `session/resume`, `mcpServers` é o conjunto completo. "MCP servers the Agent is configured with independently of ACP are unaffected." A spec reconhece a config própria do agente e não regula a junção.
- **[F] v2** "Agents SHOULD connect to all MCP servers specified by the Client". Quando um falha e o agente segue sem ele, ele SHOULD avisar, por exemplo com um `notice`.
- **[F] v2, segurança** "Clients SHOULD NOT send a stdio server from workspace files or Agent output until the user has approved its exact command, arguments, and environment variable names." Os valores de `env` e `headers` são credenciais.
- **[F]** O `systemPrompt` com `override` "does not change tool availability, MCP servers, permissions" (v2, linha 546).
- **[F, ausência]** Nem o v1 nem o v2, nem a lista de RFDs (`agentclientprotocol.com/llms.txt`), têm um campo padrão para:
  - o cliente pedir "não carregue suas fontes";
  - o agente dizer ao cliente que servidores, hooks ou plugins carregou sozinho.
  - O que existe fora do padrão é o `_meta` de cada agente (`_meta.claudeCode` no Claude Agent) e os `notice`.
  - A RFD "Agent Skills" não foi lida a fundo; ela é sobre skills, não sobre MCP ou hooks.

## 4. Identidade no Claude Code

### 4.1 Hook: o que é "o mesmo handler"

- **[F, doc]** "If you define the same handler in more than one settings file, it runs once. A plugin's or skill's copy of the same handler stays separate." (`hooks#hook-handler-fields`, linha 411).
- **[F, binário 2.1.329]** A chave (`RC`, literal `command\x00${e.shell??…}\x00${e.command}\x00…`):

| `type` | Entra na chave | Fica fora |
|---|---|---|
| `command` | `shell` (ou o padrão), `command`, `args` em JSON (ou `null`), `if` | `matcher`, `timeout`, `async`, `asyncRewake`, `statusMessage`, `once`, `onFailure` |
| `http` | `url`, `if` | **`headers`**, `allowedEnvVars`, `timeout` |
| `mcp_tool` | `server`, `tool`, `input` em JSON (ou `{}`), `if` | `timeout` |
| `prompt` / `agent` | o tipo, `prompt`, `if` | **`model`**, `timeout` |
| callback do SDK | nunca deduplica: só a mesma função conta como igual | — |

- **[F, binário]** No disparo, os hooks que casaram com o evento são agrupados por tipo e pela chave com um prefixo (`WG`, literal ``` `${…?"goal":"hook"}${e.pluginRoot??e.skillRoot??e.settingsSource??""}\x00${o}` ```). O prefixo separa a cópia de cada plugin e de cada skill. Num grupo, a cópia da camada flag ou da managed é a que fica (`woe`).
- **[I, alta]** O `matcher` fica fora da chave porque a dedup é feita depois do casamento. O mesmo comando em dois matchers que casam roda uma vez.
- **[I, média]** O `settingsSource` do prefixo só existe em grupos especiais, como os encaminhados de sessão na nuvem. Se valesse para os arquivos comuns, a frase da doc seria falsa.
- **[I, alta]** Um handler igual que o Trama ponha em `_meta.claudeCode.options.settings.hooks` e que também esteja no `~/.claude/settings.json` roda uma vez no Claude Agent: a camada flag é mais uma fonte de settings nessa dedup.
- **[F, changelog]**
  - 2.1.72: "Fixed skill hooks firing twice per event when a hooks-enabled skill is invoked by the model".
  - 2.1.73: "Fixed SessionStart hooks firing twice when resuming".
  - 2.1.304: "Fixed a skill's `once` hook also removing another skill's identical hook".
  - 2.1.311: "Fixed `SubagentStop` hooks running about twice a minute".
- **[F]** Para comparar, o Gemini CLI usa `name:command` (2.2).

### 4.2 Servidor MCP repetido entre fontes

- **[F, doc]** Precedência: local > projeto > usuário > plugin > conector, e o `managedMcpServers` acima de todos. Vale a entrada inteira; campos não se mesclam (`mcp#scope-hierarchy-and-precedence`). Entre os três escopos, conta o nome; plugins e conectores contam pelo endpoint (URL ou comando).
- **[F, binário]** A assinatura está em 1.2:
  - um servidor de plugin perde para um à mão com a mesma assinatura;
  - entre dois plugins, o segundo com a mesma assinatura (com `env`) é suprimido;
  - um plugin "da organização" convive.
- **[F, binário]** Os `dynamic` (`--mcp-config`, SDK, ACP) ficam por cima dos arquivos pelo nome (1.2) e contam como "à mão" para suprimir plugins.
- **[F, changelog]**
  - 2.1.71: "servers that duplicate a manually-configured server (same command/URL) are now skipped".
  - 2.1.84: "MCP servers configured both locally and via claude.ai connectors are now deduplicated — the local config wins".
  - 2.1.121: "Claude.ai connectors with the same upstream URL are now deduplicated".
  - 2.1.152: "Fixed plugin MCP servers with the same command but different environment variables being incorrectly deduplicated".
- **[F, doc]** Um nome em dois escopos com endpoints diferentes gera aviso no `claude mcp list` e no `/mcp` (`mcp`, linha 301).

## 5. Trama hoje

- **[F]** `session/new` do v2: `NewSessionRequest::new(checkout).meta(self.meta(&setup))`, sem `mcp_servers` (`crates/trama-acp/src/agent.rs:152`).
  - O v1 manda a lista vazia (`crates/trama-acp/src/v1.rs:185-191`).
  - O `session/resume` também vai sem servidores (`agent.rs:260`).
  - O `initialize` do Trama não declara nada de MCP (`crates/trama-acp/src/process.rs:455-467`), e no ACP o MCP é capability do agente.
- **[F]** O `_meta` só vai ao Claude Agent: `self.inner.command.claude_code.then(|| meta::session(setup))` (`agent.rs:230-233`). A marca `claude_code` só liga em `AgentCommand::claude_agent()` (`crates/trama-acp/src/command.rs:24-47`), que o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` e a instalação usam. O conteúdo está em `meta.rs:22-31`.
- **[F]** `SessionSetup` só tem thread, checkout, workspace, home e config options (`crates/trama-acp/src/setup.rs:13-19`). Hoje não há por onde passar servidores MCP nem um `_meta` a mais.
- **[F]** `agents.<id>` é `Declaration {command, args, env}` com `deny_unknown_fields` (`crates/trama-runtime/src/agents.rs:35-47`). A validação está em `declared` (`:58-127`) e o doc da setting em `docs/settings.md:74-78`. A declaração não diz o que o agente carrega sozinho.
- **[F]** Onde o Trama sabe qual agente roda:
  - `Agents::prepare` escolhe pelo provider do modelo: `claude-agent` sobe o Claude Agent, e um id declarado sobe o `agents.<id>` (`agents.rs:170-200`, `:233-262`, sem `.claude_agent()`);
  - o runtime checa `model.provider_id == claude_agent::PROVIDER` (`crates/trama-runtime/src/runtime.rs:284`);
  - o processo guarda a resposta do `initialize`, com `agentInfo.name` e a versão (`process.rs:228-230`), e no v1 sem as capabilities (`v1.rs:71-79`);
  - a sessão nasce em `acp_turn.rs:358-375` (`place`), com `SessionSetup::new(thread, checkout.root).workspace(workspace)`.
- **[F, referência]** A referência não deduplica:
  - declara os servidores da conta como `http`, ordenados, num `Vec<McpServer>` (`_misc/declare_02b0d990.c:43-97`, `acp_harness::mcp_servers::declare`);
  - não lê os arquivos MCP do Claude Code, e os dele "continuam por conta do agente" (`m3b-reference-acp.md` §10, `m4b-mcp.md` §1.9);
  - o único cruzamento possível é pelo nome no Claude Code (1.2), e os nomes da referência são os da conta.

---

## Opções de desenho

Em todas, a identidade de um hook pode ser a chave do Claude Code (4.1), e a de um servidor, o nome entre escopos mais a assinatura de endpoint para plugins (4.2). Isso também resolve a I05 e a I27 no turno de provider. O que muda é quem cede no turno ACP.

### A. O executor carrega o dele, e o Trama tira do envio o que já está lá

- **Como funciona.**
  - O Trama calcula o que o executor carrega sozinho.
  - Para o Claude Agent, são as mesmas fontes do Claude Code que o Trama já lê no turno de provider, só que vistas da raiz do checkout: `~/.claude.json`, o `.mcp.json` do cwd e os plugins habilitados.
  - Manda no `session/new` os `mcp.servers` do Trama menos os que repetem um desses, pelo nome ou pelo endpoint.
  - Os hooks seguem a G09: o executor roda os dele, e os do Trama não vão.
- **Prós.**
  - O executor fica intacto: conectores do claude.ai, OAuth guardado pelo Claude Code, MCP do frontmatter, aprovação.
  - Nada de credencial a mais sai pelo ACP.
- **Contras.**
  - O Trama precisa imitar a carga de cada agente.
  - O Claude Agent tem partes invisíveis: managed, conectores, plugin "da organização", escopo local pela pasta.
  - O agy é fechado, e para o Gemini seria preciso ler `~/.gemini/settings.json` e as extensões.
  - Um erro de cálculo deixa o servidor de fora. Os hooks do Trama não valem no ACP.

### B. O Trama é a única fonte de MCP do Claude Agent

- **Como funciona.**
  - `_meta.claudeCode.options.strictMcpConfig: true`.
  - No `mcpServers`, o Trama manda tudo o que ele mesmo carregaria no turno de provider, já deduplicado pelas regras dele (I27): `mcp.servers`, `.mcp.json`, `~/.claude.json` e os servidores dos plugins.
  - Os hooks continuam com o executor (G09). Um isolamento parecido de hooks (`settingSources: []` ou `settings.disableAllHooks`) também leva CLAUDE.md, skills e permissões, ou desliga os hooks que o Trama mandasse (1.3).
- **Prós.**
  - Um só motor de dedup de MCP, o mesmo nos dois tipos de turno.
  - O turno ACP vê o mesmo conjunto que o de provider.
- **Contras.**
  - Perde os conectores do claude.ai.
  - Perde o OAuth do Claude Code: o Trama só tem bearer (I29).
  - Perde o MCP dos agents e a supressão de plugin "da organização".
  - O stdio do v2 pede caminho absoluto, então o Trama resolve o `command` pelo PATH do login shell.
  - Headers e `env` com segredo passam pelo ACP.
  - Esbarra no SHOULD da spec sobre stdio de arquivo do workspace.
  - Só funciona no Claude Agent: agy e Gemini não têm chave equivalente.

### C. Mesmo nome, uma conexão: o Trama apoia-se na regra do executor

- **Como funciona.**
  - O Trama manda os `mcp.servers` dele. Quando um tem o mesmo endpoint de um servidor que o Claude Agent carrega com outro nome, o Trama o manda com o nome do Claude Code, ou não o manda.
  - Num nome igual, o `dynamic` substitui o do arquivo, e fica uma conexão, com a definição do Trama (1.2). Um plugin igual o Claude Code já suprime.
  - No Gemini, o `session/new` também vence pelo nome (2.2).
  - Os hooks do Trama podem ir em `options.settings.hooks`, e o Claude Code deduplica os iguais pela chave dele (4.1). Isso revê a G09 só no Claude Agent.
- **Prós.**
  - Pouco código: só a assinatura e o renome.
  - Usa o comportamento do executor, e a auth do Trama vence.
  - Os hooks do Trama passam a valer no Claude Agent sem rodar duas vezes.
- **Contras.**
  - "O `dynamic` vence pelo nome" foi lido num binário minificado e não está na doc; pode mudar de versão para versão, e o adapter traz o Claude Code dele.
  - O conector × `dynamic` não foi verificado.
  - Renomear muda o `mcp__<servidor>__…` que matchers de hook e permissões usam.
  - No agy, o comportamento é desconhecido.

### D. A declaração do agente diz o que ele carrega

- **Como funciona.**
  - `agents.<id>` ganha uma setting documentada: as fontes que o agente lê sozinho, por exemplo `claude_code` e `gemini`, ou nenhuma.
  - O Claude Agent embutido tem `claude_code` fixo.
  - O Trama só deduplica contra as fontes declaradas: o item do Trama que repete um delas não vai, e o resto vai sem conferência.
  - No padrão (nenhuma fonte), o agy e o Gemini recebem todos os `mcp.servers` do Trama, porque não leem os arquivos do Claude Code.
- **Prós.**
  - Explícito, testável e dentro da regra de settings do projeto.
  - Não imita agente fechado.
  - Cobre a pessoa que importou a config do Claude Code no agy (`migrate-agent-settings`): ela declara `claude_code` ali.
- **Contras.**
  - Depende de a pessoa declarar certo.
  - Uma fonte declarada ainda exige que o Trama leia aquele formato (`mcp_config.json`, `~/.gemini/settings.json`).
  - Não resolve sozinha os casos invisíveis do Claude Agent (managed, conectores).

---

## Lacunas

1. **Conector × `dynamic`.** No caminho lido, a dedup de conectores do claude.ai recebe só os servidores de arquivo, e os `dynamic` não entram nela. Não verifiquei se um conector com a mesma URL de um servidor do `session/new` conecta duas vezes.
2. **Versão do Claude Code do adapter.** O adapter roda o CLI que vem com ele ou com o SDK 0.3.328 (`src/claude-cli.ts`), não necessariamente o 2.1.329 que li. A regra "o `dynamic` vence pelo nome" e a chave de hook foram lidas no binário minificado dessa versão. Não há doc pública delas.
3. **`settingsSource` no prefixo da chave de hook.** Não confirmei em execução que ele fica vazio nos hooks de arquivo comum.
4. **`disableAllHooks` na camada flag** contra hooks da mesma camada: a doc é ambígua (1.3).
5. **`~/.claude.json` com `settingSources` parcial.** A doc diz que o arquivo é sempre lido. Não confirmei se os `mcpServers` de usuário e de local entram com `settingSources: []`.
6. **Escopo local e checkout.** Não confirmei como `projects["<caminho>"]` casa quando o checkout do Trama não é a pasta original do repositório.
7. **Antigravity.** Faltam:
   - a junção dos servidores do `session/new` com o `mcp_config.json`, os plugins e a dedup de hooks;
   - os valores reais de `mcpCapabilities`;
   - o efeito de `--include-default-customizations=false`;
   - se `http` vale sem `--process-per-session`.
   - O binário é fechado, e o Trama descarta as capabilities do v1. Responder exige rodar `agy acp` com um `initialize`, fora do que este briefing permite.
8. **Gemini CLI.** Li a v0.70.0 e a máquina tem a 0.41.2. Não conferi a 0.41.2, os caminhos exatos das settings, nem se o modo ACP carrega os hooks das extensões.
9. **A RFD "Agent Skills" e as RFDs de proxy** do ACP não foram lidas a fundo. Pela lista, nenhuma trata de declarar ou suprimir fontes de MCP e hooks.
10. **Nenhum agente foi executado.** Tudo veio de código, doc e strings. O `claude`, o `agy` e o `gemini` só rodaram com `--version` ou `--help`. Um `agy plugin import --help` saiu com erro de argumento, sem importar nada.
