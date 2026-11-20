# M4b — O Trama por cima do Claude Agent sem perder conectores nem OAuth (I59)

Pesquisa só de leitura, feita em 2026-11-20, para a I59 (`docs/grill/m4b-grill-with-docs.md`): achar um jeito de o Trama ser a fonte da verdade dos servidores MCP e dos hooks num turno do Claude Agent (I52) sem rodar nada duas vezes (I31) e sem o agente perder os conectores do claude.ai nem o OAuth que o Claude Code guardou. Parte de `m4b-agent-dedupe.md` e não repete o que está lá: o `_meta.claudeCode.options` do adapter (§1.3), a junção `{...arquivos, ...dynamic}` em que o servidor do `session/new` vence pelo nome (§1.2), a supressão de plugin pela assinatura (§1.2) e a chave de dedup dos hooks (§4.1).

## Fontes e legenda

- **Adapter**: `claude-agent-acp` 0.109.0, tag `v0.109.0`, commit `9f1ca6e`, o mesmo checkout da nota anterior, lido e não executado.
- **Agent SDK**: `@anthropic-ai/claude-agent-sdk` 0.3.328, `sdk.d.ts` do pacote publicado. O `package.json` dele fixa `"claudeCodeVersion": "2.1.328"`: é esse o Claude Code que o adapter sobe.
- **Claude Code**: o binário local 2.1.329, lido só por `strings`. Os nomes minificados (`nc`, `Wht`, `zl`, `Xs`) só valem nessa versão; cito junto um literal que acha o trecho.
- **Doc**: `code.claude.com/docs/en/<página>.md`, baixada hoje: `mcp`, `settings`, `settings-reference`, `managed-mcp`, `managed-settings`, `claude-apps-gateway`, `hooks`.
- **Trama**: `crates/trama-acp/src/process.rs` e `meta.rs`, `crates/trama-acp/src/shell.rs`.
- O MCP Context7 não está entre as tools desta sessão. Nada leu `~/.claude`, `~/.claude.json`, keychain nem `.mcp.json` reais, e nenhum agente rodou.

**[F]** = lido na fonte citada. **[I]** = inferência minha, com o grau.

---

## 1. Onde fica o OAuth de um servidor MCP

### 1.1 A chave

- **[F, doc]** "Claude Code stores OAuth sign-ins per endpoint" (`mcp#configuration-warnings`). O aviso de nome repetido em dois escopos diz o mesmo: "OAuth tokens are stored per endpoint, so authenticating in one context will not carry over".
- **[F, binário]** Na prática a chave junta o nome e o endpoint. O literal é `function nc(e,r){let a=_({type:r.type,url:r.url,headers:r.headers||{}}),o=ee("sha256").update(a).digest("hex").substring(0,16);return\`${e}|${o}\`}`. A entrada do servidor no cofre é `mcpOAuth["<nome>|<16 hex do sha256 de {type, url, headers}>"]`, ao lado de `mcpOAuthClientConfig[...]` com o client secret.
- **[F, binário]** Ficam fora da chave: o escopo (`user`, `project`, `local`, `dynamic`), o campo `oauth` (`clientId`, `callbackPort`, `scopes`), o `timeout` e o `alwaysLoad`. Nenhum trecho de auth olha o escopo: das 47 ocorrências de `scope==="dynamic"` no binário, nenhuma fica perto do código de OAuth.
- **[I, alta]** A chave usa a URL como está escrita, sem a normalização da dedup (caixa, porta padrão, barra final). O `${VAR}` já vem expandido, porque o `p_` carrega as configs com `expandVars` ligado por padrão. Os headers entram no hash, então mudar um header muda a chave.
- **[F, doc]** O token fica no keychain no macOS, ou num arquivo de credenciais, e é renovado sozinho (`mcp#authenticate-with-remote-mcp-servers`). `claude mcp remove` apaga o token do servidor, e `claude mcp logout` o revoga.

### 1.2 O servidor do cliente reaproveita o login guardado?

- **[F, adapter]** O `sdkMcpServers` converte um servidor `http` do ACP em `{type: "http", url, headers}`, com os headers do array virando objeto (`src/mcp-servers.ts:45-52`). Sem headers, o resultado é `undefined`, e o `headers||{}` da chave o trata igual a `{}`.
- **[I, alta]** Por isso um servidor do `session/new` com o mesmo nome, `type: "http"`, a mesma URL e os mesmos headers de um servidor em que a pessoa já fez login cai na mesma chave e usa o token guardado, sem pedir login. Isso vale com `strictMcpConfig` ou sem ele, porque a chave não depende do escopo nem do modo estrito.
- **[I, alta]** Não reaproveita o login quando:
  - o nome difere, mesmo com a mesma URL;
  - a URL difere em qualquer caractere, inclusive barra final ou caixa;
  - um header difere, por exemplo um `Authorization` que o Trama acrescenta;
  - a pessoa escreveu `"type": "streamable-http"` (alias) e o Trama manda `http`. Não confirmei se o Claude Code normaliza o alias antes do hash.
- **[F, adapter]** Um servidor do `session/new` que ainda não tem login entra no fluxo do próprio Claude Code. Depois da resposta do setup, `afterSetupResponse` (`src/v2/setup.ts:135-142`) chama `authenticateMcpServers` só para os nomes do `session/new`. O `mcp-oauth.ts:93-178` pede `mcpAuthenticate(nome)` ao SDK e mostra a URL ao cliente como elicitation ACP de URL, se o cliente anunciou `elicitation.url`.
- **[F, Trama]** O `initialize` do Trama anuncia `elicitation` em form e em url (`crates/trama-acp/src/process.rs:455-467`).
- **[I, alta]** Num turno ACP, o Claude Code faz o OAuth de um servidor que o Trama manda, e o token fica no cofre do Claude Code com o nome que o Trama usou. O Trama não ganha esse token para o turno de provider, então a I29 não muda.
- **[F, adapter]** Os servidores que o agente carrega sozinho, dos arquivos, não entram nesse fluxo do adapter. Se um deles precisar de login novo, ninguém pergunta no turno ACP: a pessoa roda `claude mcp login <nome>`.
- **[F]** Um servidor com `Authorization` em `headers`, ou com `headersHelper`, não cai para OAuth (`m4b-mcp.md` §2.9; no binário, `OQ` testa o `Authorization` e `kbe` o `headersHelper`, no mesmo trecho do `nc`).

### 1.3 O que isso corrige na I48

- **[I, alta]** O `strictMcpConfig` não tira, por si, o OAuth guardado. Um servidor com login que o Trama manda com o mesmo nome e a mesma definição continua autenticado, e um sem login é autenticado pelo adapter.
- **[I, alta]** O que o modo estrito tira:
  - os conectores (§2);
  - os servidores de plugin, cujo token fica na chave `plugin:<plugin>:<servidor>|…`. Para reaproveitá-lo, o Trama teria de mandar um `dynamic` com esse nome, que o Claude Code reserva aos plugins; o nome de um servidor configurado aceita só letras, números, `-` e `_` (`m4b-mcp.md` §2.2). **[I, média]**;
  - os campos que o ACP não leva: `headersHelper`, `oauth.*`, `alwaysLoad`, `timeout`, `tools`.

## 2. Os conectores do claude.ai

### 2.1 De onde vêm

- **[F, doc]** São os servidores que a pessoa adicionou em `claude.ai/customize/connectors`, mais os que a Anthropic fornece, como `claude.ai Claude Docs` (`mcp#use-mcp-servers-from-claude-ai`). A autenticação deles é feita e guardada no claude.ai, e não no cofre local.
- **[F, binário]** O Claude Code fala com eles pelo `mcp-proxy.anthropic.com`, como servidores do tipo `claudeai-proxy` e escopo `claudeai`, usando o token do login do claude.ai. O erro "claude.ai rejected the session token" é desse token, e não do conector.
- **[F, doc]** Só carregam quando o login ativo é uma assinatura do claude.ai. Ficam de fora com `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `apiKeyHelper`, Bedrock/Vertex/Foundry, `ANTHROPIC_PROFILE` ou um `CLAUDE_CODE_OAUTH_TOKEN` de `setup-token`.
- **[F, Trama]** O Trama sobe o agente sem a chave de API da Anthropic (`crates/trama-acp/src/shell.rs`, doc de `login_shell_environment`), então os conectores carregam se a pessoa entrou com o claude.ai.
- **[I, alta]** O Trama não consegue reproduzir os conectores no turno de provider, porque precisaria do token do claude.ai e do proxy. Logo, se o agente mantiver os conectores, o conjunto do turno ACP é o do provider mais os conectores.

### 2.2 O que liga e desliga

| Controle | Efeito | Fonte |
|---|---|---|
| `strictMcpConfig` / `--strict-mcp-config`, `--bare` | tira todos. O motivo no binário é `"restricted"`: "MCP servers are restricted to explicitly passed config here, e.g. --strict-mcp-config or --bare" | [F, binário] `y=RIe()?"lockdown":Lv()\|\|or()?"restricted":…` |
| `disableClaudeAiConnectors: true` em qualquer arquivo de settings, inclusive `--settings` | tira todos. Basta um `true` em qualquer fonte; um `false` não religa | [F] `settings-reference#disableclaudeaiconnectors` |
| `ENABLE_CLAUDEAI_MCP_SERVERS=false` | tira todos na sessão | [F] mesma entrada; binário `jJr()` |
| `managed-mcp.json` sem `allowAllClaudeAiMcps` | tira todos (`"lockdown"`) | [F] `settings-reference#allowallclaudeaimcps` |
| `--safe-mode`, ou token sem o escopo `user:mcp_servers` | tira todos (`"safe-mode"`, `"missing-scope"`) | [F, binário] |
| `deniedMcpServers` com `{"serverName": "claude.ai Slack"}` ou `serverUrl` | tira um conector | [F] `mcp#disable-claude-ai-connectors`; binário `rqs` |
| toggle do `/mcp` | grava o nome em `disabledMcpServers` do projeto no `~/.claude.json`, e o `--settings` não alcança esse arquivo (§3.2) | [F] `mcp#disable-a-server-without-removing-it` |

- **[F, binário]** Um servidor configurado com a mesma URL esconde o conector. A função é `Wht`, com o literal `Suppressing claude.ai connector "${k}": duplicates manually-configured "${z.name}"`.
  - No modo headless do SDK, a lista "configurada" que ela recebe inclui os servidores `dynamic`. O caminho é `Coa({regularMcpConfigs:rn,…})`, com `regularMcpConfigs:Eo` e `Eo` = `{...arquivos,...dynamic}` sem os `sdk`. Por isso um servidor do `session/new` com a URL de um conector suprime o conector e conecta uma vez só. Isso fecha a lacuna 1 de `m4b-agent-dedupe.md`.
  - Exceção: um servidor configurado que espera OAuth sem token guardado (`kBn`, com `oauthMetadataFound`), ou que tem o token vencido sem refresh, não esconde o conector.
  - **[I, média]** Na primeira vez, sem registro de descoberta, o servidor do Trama suprime o conector e fica pedindo login.
- **[F, binário]** Os plugins com a URL de um conector são suprimidos na carga tardia: `[MCP] Lazy dedup: suppressing … plugin server(s) that duplicate claude.ai connectors`.

### 2.3 Dá para manter os conectores com o Trama definindo o resto?

- **[F]** Dá, desde que não haja `strictMcpConfig`: nem o `mcpServers` do `session/new` nem o `settings` da camada flag mexem neles (`mcpServers: {}` não os tira, `m4b-agent-dedupe.md` §1.1).
- **[F, binário]** A trava `strictPluginOnlyCustomization: ["mcp"]` (§3.4) também os mantém. O cálculo de `"restricted"` não olha `zl("mcp")`, e o filtro de escopos da trava (`dco`) só age em `EX = {enterprise, managed, local, user, project}`, sem `claudeai` nem `dynamic`.
- **[I, alta]** O Trama pode escolher conector a conector com `deniedMcpServers` na camada flag, ou todos de uma vez com `disableClaudeAiConnectors`. Isso dá uma setting do Trama, documentada, e não uma perda imposta.

## 3. Sem `strictMcpConfig`: o que a camada flag deixa o Trama tirar

### 3.1 O que a camada flag aceita

- **[F, doc]** `--settings`, que é o `options.settings` do SDK, "can set any key your user settings file can set; it can't set `Managed` or `Global config` keys" (`settings#change-a-setting-for-one-session`). Fica acima de usuário, projeto e local e abaixo do managed.
- **[F, doc]** "Lists merge instead of overriding" (`settings#lists-merge-instead-of-overriding`). O Trama acrescenta entradas a `deniedMcpServers` e `disabledMcpjsonServers`, mas não remove as que a pessoa pôs nos arquivos dela.
- **[F, doc do SDK]** A doc do `prewarm`/`claim` em `sdk.d.ts` confirma que, na camada flag, "`disabledMcpjsonServers`, `deniedMcpServers` and `enabledPlugins` decide which of the folder's `.mcp.json` servers and plugins the claim starts".

### 3.2 As chaves, uma a uma

| Chave | Escopo | Alcança | Serve ao Trama? | Fonte |
|---|---|---|---|---|
| `disabledMcpjsonServers` | qualquer arquivo, inclusive flag | só servidores do `.mcp.json`, pelo nome; a rejeição vence a aprovação | sim, para tirar servidores de projeto sem efeito colateral | [F] `settings-reference#disabledmcpjsonservers` |
| `enabledMcpjsonServers`, `enableAllProjectMcpServers` | qualquer arquivo | aprovação do `.mcp.json`; no `-p` e no SDK eles já carregam sem aprovação | não para tirar | [F] `mcp#project-scope` |
| `deniedMcpServers` | **qualquer arquivo**, não só managed; listas somam e "nothing overrides a denylist match" | por `serverName` exato, `serverCommand` exato ou `serverUrl` com `*`. Pega usuário, local, projeto, plugin, managed, conectores **e o `--mcp-config`**, ou seja, os do próprio Trama. Só os `sdk` em processo escapam | sim, mas um `serverName` também bloqueia um servidor do Trama com o mesmo nome, e um `serverUrl` bloqueia qualquer um com aquele endpoint | [F] `settings-reference#deniedmcpservers`, `managed-mcp#how-a-server-is-evaluated`; binário `Suo` |
| `allowedMcpServers` | qualquer arquivo, mas as listas **somam** | com `serverUrl`, um remoto precisa casar uma URL; com `serverCommand`, um stdio precisa casar um comando. Built-ins e managed escapam | fraco: a lista do Trama só restringe se nenhuma outra fonte tiver uma | [F] `settings-reference#allowedmcpservers` |
| `enabledPlugins: {"p@m": false}` | qualquer arquivo; flag acima de projeto e local | o plugin inteiro: servidores, hooks, skills e agents | sim (I15, I49) | [F] `settings-reference#enabledplugins` |
| `disableClaudeAiConnectors` | qualquer arquivo | todos os conectores | sim, se a pessoa pedir | [F] |
| `disabledMcpServers`, `enabledMcpServers` | **Global config**: `~/.claude.json`, por projeto | qualquer servidor pelo nome (`Xs(nome)`), inclusive built-in | **não**: o `--settings` não escreve Global config | [F] `mcp#disable-a-server-without-removing-it`, `settings#change-a-setting-for-one-session` |
| `allowManagedMcpServersOnly`, `managedMcpServers`, `strictPluginOnlyCustomization` | Managed | — | só pelo `managedSettings` do SDK (§3.4) | [F] |

- **[F, binário]** O nome que um `serverName` casa é a chave do servidor no mapa: `g.serverName===e` em `Suo`. **[I, média-alta]** Para um servidor de plugin, essa chave é `plugin:<plugin>:<servidor>`, a mesma que o código testa com `startsWith("plugin:")`. Não testei se um `{"serverName": "plugin:p:s"}` casa.
- **[I, alta]** O `disabledMcpServers` da pessoa vale também para um servidor do `session/new` com o mesmo nome. As linhas de cliente nascem com `type: Xs(nome) ? "disabled" : "pending"`, sem olhar o escopo. Se a pessoa desligou `github` no `/mcp` daquele projeto, o `github` que o Trama mandar também fica desligado.

### 3.3 Uma armadilha: `managed-mcp.json`

- **[F, doc e binário]** Com um `managed-mcp.json` legível na máquina, qualquer servidor `dynamic` que não seja `sdk` faz o Claude Code sair no início: "You cannot dynamically configure MCP servers when an enterprise MCP config is present" (`managed-mcp#servers-passed-with---mcp-config-or---strict-mcp-config`; `Noi` no binário). O `--strict-mcp-config` também sai.
- **[I, alta]** Nessa máquina, o Trama não pode mandar servidor nenhum no `session/new`, em nenhum dos desenhos. O arquivo fica em caminho fixo (`/Library/Application Support/ClaudeCode/managed-mcp.json` no macOS, `/etc/claude-code/managed-mcp.json` no Linux), e o Trama pode conferir isso antes do turno.

### 3.4 A trava `strictPluginOnlyCustomization`, pelo `managedSettings` do SDK

O SDK tem uma camada acima da flag que o adapter deixa passar: `options.managedSettings`, as "parent settings" de quem embute o Claude Code. O adapter espalha `...client` nas `Options` (`src/v2/agent.ts:1108`), e o `managedSettings` está na tabela de opções (`src/v1/session-fingerprint.ts:36`).

- **[F, doc]** Sem uma fonte managed do administrador na máquina, as parent settings valem como o único tier de política, com um filtro que só deixa passar o que restringe. Com uma fonte de administrador (arquivo, MDM ou server-managed), são **ignoradas**, a não ser que o administrador ponha `parentSettingsBehavior: "merge"` (`managed-settings#let-an-embedding-host-add-policy`; `sdk.d.ts`, doc de `managedSettings`).
- **[F, doc]** "`strictPluginOnlyCustomization`: this key passes the filter regardless of any lock" (`claude-apps-gateway#settings-the-locks-dont-cover`). O filtro do binário também a mantém (`r[0]==="strictPluginOnlyCustomization"?l:pP(l)`).
- **[F, doc]** Com `["mcp"]`, o Claude Code "stops loading MCP servers from `~/.claude.json` and `.mcp.json`", e continua carregando o managed e os servidores de plugin (`settings-reference#strictpluginonlycustomization-mcp`).
- **[F, binário]** Em `Mk`, com a trava, `user`, `project` e `local` voltam vazios: `let R=zl("mcp"),L={servers:Vv()},{servers:z}=R?L:h("user"),…`. Plugins, `dynamic` e conectores seguem (§2.3).
  - O `MCP` do frontmatter de um agent que não vem de plugin também cai: `Skipping frontmatter MCP servers: strictPluginOnlyCustomization locks MCP to plugin-only`.
  - O `claude mcp add` é recusado.
  - O servidor embutido `claude-platform` não carrega.
- **[F, doc]** Travar qualquer superfície também deixa de carregar os "skills-directory plugins", as pastas de plugin que a pessoa guarda em `~/.claude/skills/` ou `.claude/skills/` (marketplace `skills-dir` no binário).
- **[F, doc]** A trava vale para os conectores e para o `--mcp-config` só do jeito acima: "`--strict-mcp-config` limits which configuration files load and doesn't bypass either list". As listas de allow e deny continuam valendo.

## 4. O desenho candidato: o Trama manda o que falta e desliga o que sobra

### 4.1 Como fica

1. O Trama calcula `S`, o conjunto do turno de provider, pela I27 e pela I47.
2. O Trama calcula `A`, o que o Claude Agent carregaria sozinho a partir da raiz do checkout:
   - os servidores de usuário do `~/.claude.json`;
   - os de local, em `projects[<chave do checkout>]`;
   - o `.mcp.json` do cwd;
   - os plugins do `enabledPlugins` somado;
   - o managed;
   - os conectores, que o Trama não enxerga.
3. No `session/new` vão os servidores de `S` que o agente não carrega com aquele nome e aquela definição, com o nome que o agente usaria para o mesmo endpoint. Num nome igual com definição diferente, o `dynamic` substitui o do arquivo (`m4b-agent-dedupe.md` §1.2).
4. Na camada flag vão:
   - `disabledMcpjsonServers` para os do `.mcp.json` que o Trama tirou;
   - `deniedMcpServers` por `serverName` para os de usuário e local que o Trama tirou e não manda;
   - `enabledPlugins` com as escolhas do Trama (I15);
   - os hooks (I49).
5. Os servidores de `A ∩ S` com a mesma definição não vão: o agente os carrega dos arquivos dele, com `headersHelper`, `oauth.*`, `alwaysLoad` e o login intactos.

### 4.2 O conjunto final bate com o do turno de provider?

- **[I, alta]** Bate em `S`, com três sobras esperadas, que são o que a pessoa quer manter:
  - os conectores que nenhum servidor de `S` esconde pela URL;
  - os servidores OAuth, que no turno de provider ficam indisponíveis pela I29 e no ACP funcionam;
  - o managed e os built-ins, que a I27 não lista. O Trama pode incluí-los em `S` ou negá-los na camada flag, já que o `deniedMcpServers` da pessoa alcança até o managed.
- **[F]** Nada conecta duas vezes:
  - um nome igual vale uma vez (`{...arquivos,...dynamic}`);
  - um plugin com o mesmo endpoint de um servidor configurado é suprimido;
  - um conector com a mesma URL é suprimido (§2.2).
  - Fica de fora disso o plugin "da organização", que o Claude Code deixa rodar ao lado de propósito.

### 4.3 Onde falha

| Caso | O que acontece | Remédio |
|---|---|---|
| Mesmo nome, endpoint diferente: o `x` do Trama aponta para U2 e o `x` do usuário para U1 | Funciona. O Trama manda `x`→U2, e o `dynamic` substitui o do arquivo. O login de U1 não serve, como deve ser. U2 com OAuth é autenticado pelo adapter (§1.2) | nenhum |
| Mesmo endpoint, nomes diferentes: o `github` do Trama e o `gh` do agente, mesma URL | O Claude Code compara servidores configurados só pelo nome: sem ação, os dois conectam | Se vence o do Trama, mandá-lo e negar o `gh` por `serverName`, ou por `disabledMcpjsonServers` se for de projeto; nunca por `serverUrl`, que bloquearia o do Trama também. Se vence o do agente, não mandar. Mandar o do Trama com o nome `gh` muda o `mcp__…` que os matchers dos hooks do Trama usam |
| Servidor do Trama com auth própria (bearer ou header) que repete um do agente | Com header, o hash muda, o login do agente não é usado, e não há queda para OAuth. Uma conexão, com a auth do Trama, se ele mandar com o nome que vence. O segredo passa pelo ACP | resolver quem vence pela I47 antes de mandar |
| Escopo local por pasta | A chave é `projects[Tpe()]`, com `Tpe()` = raiz git do cwd ou, sem git, o caminho real (`function Tpe(){…CI(r)…Vne(…)}`; **[I, média]** sobre o que `CI` devolve num worktree). Num checkout que não é a pasta original, o agente não vê os servidores locais da pessoa naquele repositório | O Trama os manda. O login é reaproveitado porque a chave ignora escopo e pasta (§1.1). O `disabledMcpServers` da pasta original também não vale ali, e a I27 hoje não o lê |
| `disabledMcpServers` da pessoa (toggle do `/mcp`) | O agente não conecta um servidor com aquele nome, nem um do Trama (§3.2). A I27 lê só a chave `mcpServers` | o Trama passa a ler esse campo também, pela mesma chave de projeto, ou aceita a diferença |
| Workspace com vários repositórios (ADR 0005) | O agente lê só o `.mcp.json` do cwd | o Trama manda os dos outros repositórios. O OAuth é reaproveitado se nome e definição forem os mesmos |
| `managed-mcp.json` na máquina | Qualquer servidor do `session/new` faz o Claude Code sair (§3.3) | não mandar nenhum; o agente fica só com o managed |
| Definição rica que o ACP não leva (`headersHelper`, `oauth.clientId`, `callbackPort`, `authServerMetadataUrl`, `scopes`, `alwaysLoad`, `timeout`) | Só pesa nos servidores que o Trama manda. O `http` do ACP tem `url` e `headers` | mandar pelo `_meta.claudeCode.options.mcpServers` com o JSON inteiro. **[I, baixa-média]** O tipo do SDK não declara esses campos, e não confirmei que o CLI os recebe |
| Erro no cálculo de `A` | Um servidor fica de fora (o Trama achou que o agente carregava) ou sobra (o Trama não sabia dele) | é o custo do desenho A da nota anterior. A trava do §3.4 tira a parte de arquivos desse cálculo |

## 5. Hooks

### 5.1 A camada flag soma e deduplica

- **[F, binário]** Sem trava e sem `disableAllHooks`, os hooks vêm das settings já juntadas: `let t=Ur(); … return c(t.hooks??{})`. O `Ur()` inclui a `flagSettings`.
- **[F, doc]** "If you define the same handler in more than one settings file, it runs once. A plugin's or skill's copy of the same handler stays separate" (`hooks#hook-handler-fields`).
- **[I, alta]** Juntando isso com a chave do `m4b-agent-dedupe.md` §4.1: um hook do Trama em `options.settings.hooks` igual a um do `~/.claude/settings.json` roda uma vez. Um igual ao de um plugin roda duas: por isso a I49 não manda os hooks de plugin.

### 5.2 O `disableAllHooks` na camada flag derruba também os do Trama

- **[F, binário]** Isso fecha a lacuna 4 da nota anterior. Com `disableAllHooks` verdadeiro nas settings juntadas, o resultado é só `policySettings.hooks`, salvo um caso especial.
  - O caso especial exige que nenhuma de `userSettings`, `flagSettings` e `policySettings` tenha `disableAllHooks: true`: `function Mfs(){return d.filter(en).some((o)=>ye(o)?.disableAllHooks===!0)}`, com `d=["userSettings","flagSettings","policySettings"]`.
  - Com o `true` na camada flag, sobram só os managed, os de plugin forçado pelo managed e os callbacks do SDK.
- **[F, doc]** O mesmo vale no `managedSettings`, que para os "hooks declared … in the SDK's `settings` option" (`claude-apps-gateway#how-hook-and-skill-keys-in-parent-settings-take-effect`).

### 5.3 Desligar um hook específico do agente

- **[F, doc]** "There is no way to disable an individual hook while keeping it in the configuration" (`hooks#disable-or-remove-hooks`).
- **[F]** Não existe `disableAllHooks` por fonte. A doc só descreve o alcance pelo arquivo em que a chave está.
- As alternativas:

| Caminho | O que tira | O que mantém | Custo |
|---|---|---|---|
| `settingSources` parcial, sem `"user"`, e o Trama repõe o resto na camada flag | os hooks de `~/.claude/settings.json` | projeto e local | perde também `~/.claude/CLAUDE.md` e `rules/`, as skills, commands e agents de `~/.claude/`, o `enabledPlugins` e as permissões do usuário. O Trama repõe `enabledPlugins` e permissões na flag e as skills pelo plugin do turno (I58), mas o CLAUDE.md pessoal só voltaria como texto no system prompt. Sem `"project"`, some o CLAUDE.md do projeto. Não atende "manter CLAUDE.md" |
| `managedSettings: {strictPluginOnlyCustomization: ["hooks"]}`, com os hooks do Trama num plugin do turno (`options.plugins`, o mesmo da I58, com `hooks/hooks.json`) | **[F, binário]** todos os hooks de settings, inclusive os da flag: com `zl("hooks")`, o resultado é só `policySettings.hooks`. Também os do frontmatter de skills e agents pessoais e de projeto | **[F, binário]** os hooks de plugin rodam: a regra dos `pluginHook` não olha `zl("hooks")`, e o `SSe` só bloqueia plugin do marketplace `skills-dir`, enquanto o plugin local do SDK é `inline` (`Ap="inline",…,Xm="skills-dir"`). Ficam também CLAUDE.md, skills, plugins (com hooks e servidores) e managed | o Trama passa a mandar, pelo plugin, os hooks de settings que ele quer manter, menos os de plugin (I49). As skills pessoais com `hooks` perdem os hooks e o pré-aprovado do `allowed-tools`. Os skills-directory plugins somem (§3.4). **Risco principal:** numa máquina com fonte managed de administrador, a trava é ignorada, e então os hooks do plugin do Trama e os dos arquivos rodam os dois, porque a cópia de plugin fica separada |
| `allowedHttpHookUrls` na flag, só com as URLs que o Trama mantém | os hooks `http` fora da lista | o resto | só pega `http`, e a lista soma com a de outras fontes, então só restringe se ninguém mais a definir |

## Desenho recomendado

Não decido pela pessoa. As três opções que restam:

| | MCP | Hooks | Conectores | OAuth guardado | Fonte da verdade (I52) |
|---|---|---|---|---|---|
| **C. I48** (`strictMcpConfig`) | o Trama manda tudo | camada flag | **perde** | mantém os que o Trama manda com o mesmo nome e a mesma definição; perde o dos plugins | total no MCP, somatória nos hooks |
| **A. Delta** (§4) | manda só `S \ A` e nega `A \ S` na camada flag | camada flag | mantém | mantém tudo | depende de imitar a carga do agente; nos hooks só soma |
| **B. Trava** (§3.4) | `managedSettings.strictPluginOnlyCustomization: ["mcp"]`; o Trama manda todos os servidores de arquivo de `S` com o nome e a definição do agente; os plugins pelo `enabledPlugins`; negações na camada flag para os apelidos de endpoint | camada flag (I49); `["hooks"]` com plugin do turno só se for preciso desligar hook do agente | mantém | mantém pela chave (§1.1), e o adapter autentica os que faltarem | total nos servidores de arquivo; plugins e conectores pelas chaves da flag |

**O que parece melhor é B só com `["mcp"]`, e os hooks na camada flag como diz a I49.** Por quê:

1. **Cumpre o que a pessoa pediu.** O Trama decide os servidores de arquivo, o agente mantém conectores e plugins, e o login guardado vale porque a chave não depende do escopo. É o que a I48 queria do `strictMcpConfig`, sem o custo dos conectores.
2. **Dispensa imitar a carga do agente nos arquivos.** Isso inclui a chave de projeto do `~/.claude.json`, aprovações e repositórios fora do cwd, que são a parte frágil do desenho A.
3. **A trava é documentada** como mecanismo para quem embute o Claude Code. O desenho A e o C dependem de "o `dynamic` vence pelo nome", que só aparece no binário. B também depende disso, mas só como rede de segurança.
4. **Falha sem rodar nada duas vezes.** Se a trava for ignorada, por existir um tier managed do administrador, o agente carrega também os arquivos. O Trama manda os servidores com os nomes do agente, e o mesmo nome conecta uma vez. Os apelidos de endpoint já vão negados na camada flag. O resultado é o desenho A.
5. **O `["hooks"]` não tem essa rede.** Ignorada a trava, os hooks do plugin do Trama e os dos arquivos rodam os dois. Ele só vale se o spike achar um jeito confiável de saber que a trava pegou. Enquanto isso, os hooks ficam na camada flag e somam: o Trama acrescenta e deduplica, mas não desliga um hook do agente. Para "o Trama desliga hook do agente", o caminho é a trava `["hooks"]`, e a decisão volta para a pessoa.

Custos de B que a pessoa precisa aceitar:

- os segredos de headers e `env` de todos os servidores de arquivo passam pelo ACP;
- o stdio pede caminho absoluto no v2;
- campos que o ACP não leva (`headersHelper`, `oauth.*`, `alwaysLoad`, `timeout`) se perdem, salvo se o `_meta.claudeCode.options.mcpServers` os aceitar;
- caem os skills-directory plugins, o MCP do frontmatter dos agents que não vêm de plugin e o servidor `claude-platform`;
- numa máquina com `managed-mcp.json`, nenhum servidor pode ir no `session/new` (§3.3), e isso vale para A e C também.

O que o spike da I50 precisa confirmar para B, com o adapter real, sem conta e sem servidor real:

1. O `managedSettings` passa pelo `_meta.claudeCode.options` e liga a trava: o `/mcp` ou o `system/init` sem os servidores de `~/.claude.json`.
2. Um servidor do `session/new` com o mesmo nome e a mesma URL de um com login guardado conecta sem pedir login. Testar com um servidor `rmcp` local que exige bearer de um token pré-gravado pelo próprio Claude Code, numa `CLAUDE_CONFIG_DIR` temporária.
3. A supressão do conector por URL. Exige conta, então talvez fique para teste manual da pessoa.
4. O comportamento com um `managed-settings.json` falso numa pasta de teste, para ver a trava ignorada e a rede de nomes funcionando.

## Lacunas

1. **Detectar o tier managed do administrador.** O Trama vê o `managed-settings.json` e o plist do MDM pelo caminho, mas não vê o server-managed settings, que vem da conta. Não achei como o turno ACP v2 diz ao cliente se a trava pegou. O `emitRawSDKMessages`, que traria o `system/init`, só existe no v1 do adapter.
2. **O `_` do hash da chave de OAuth.** Li só que é uma serialização de `{type, url, headers}`. Se for `JSON.stringify` puro, a ordem das chaves de `headers` muda o hash, e o Trama precisa repetir a ordem do arquivo.
3. **`streamable-http`.** Não confirmei se o alias é normalizado para `http` antes do hash.
4. **Campos ricos pelo `_meta.claudeCode.options.mcpServers`.** Não confirmei se `oauth`, `headersHelper` e `alwaysLoad` atravessam o SDK até o CLI.
5. **Onde os segredos vão no processo.** O SDK entrega os servidores por `--mcp-config` ou pelo `initialize` (`mcpServersDelivery`). Se for por argv, os headers aparecem no `ps`. Não li qual o adapter usa por padrão no v2.
6. **`serverName` de plugin em `deniedMcpServers`.** Não confirmei que `plugin:<plugin>:<servidor>` casa.
7. **`CI` no `Tpe`.** Não confirmei se a chave de projeto do `~/.claude.json` num worktree é a raiz do worktree ou a do repositório principal.
8. **Versão.** O adapter sobe o Claude Code 2.1.328 do SDK, e li o 2.1.329. A chave do OAuth, a junção por nome, a dedup do conector e a lógica da trava foram lidas em código minificado, sem doc pública, salvo a trava e o "per endpoint".
9. **`allowed-tools` das skills pessoais com hooks** sob a trava `["hooks"]`. A perda do pré-aprovado vira pedido de permissão. Não li como o adapter e o Trama tratam esse pedido num turno ACP.
10. **Nada foi executado.** Tudo veio de código, doc e strings.
