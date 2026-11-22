# M4b — Spike: Claude Agent, Gemini CLI e Antigravity reais sob o Trama (#78, I50)

Spike feito em 2026-11-20 para o ticket #78: confirmar com os agentes reais, rodando só nesta máquina e sem conta, o mecanismo da I48, da I49, da I58 e da I60 (`docs/grill/m4b-grill-with-docs.md`, ADR 0006). Parte de `m4b-agent-dedupe.md` e `m4b-claude-agent-overlay.md`, que leram código e doc sem executar nada; aqui cada ponto foi rodado, e os que não deu para rodar estão marcados.

**[O]** = observado numa execução. **[F]** = lido no código ou no binário da versão citada. **[I]** = inferência, com o grau.

## Resumo

| Ponto | Resultado | Decisão afetada |
|---|---|---|
| Hook na camada de flag e no `~/.claude/settings.json` | roda uma vez **[O]** | I49 confirmada |
| `managedSettings.strictPluginOnlyCustomization: ["mcp"]` | tira `~/.claude.json` (usuário e local) e `.mcp.json`; mantém plugins e `session/new` **[O]** | I60 confirmada |
| Managed de administrador | não observável sem root ou conta; pelo código, a trava é descartada e vale o plano B da I60 **[F]** | I60, com a rede de segurança observada **[O]** |
| OAuth de um servidor mandado no `session/new` | reaproveita o token com o mesmo nome, a mesma URL e os mesmos headers na mesma ordem **[O]** | I60 confirmada, com regras de envio |
| Gemini CLI: hooks num arquivo de sistema | a injeção e a dedup funcionam **[O]**, mas no modo ACP só disparam os eventos de modelo e o `SessionEnd`; `BeforeTool`, `AfterTool`, `BeforeAgent`, `AfterAgent` e `SessionStart` não **[O]** | **contradiz a I49 no Gemini** |
| Gemini CLI: servidores do `session/new` | trocam o de mesmo nome dentro da sessão **[O]**; os das settings conectam também no `initialize`, fora da sessão **[O]**; numa pasta não confiável, nada conecta **[O]** | I48 no Gemini precisa de ajuste |
| Antigravity | o servidor do cliente com o nome de um global é descartado; com o nome de um do workspace, vence; com o comando de um global e outro nome, conecta de novo **[O]** | I48: a regra de junção agora é conhecida |
| Skills por plugin do turno (I58) | o Claude Agent carrega como `<plugin>:<skill>`, com a trava também **[O]**; o Gemini CLI não tem caminho por turno **[F]** | I58 confirmada no Claude Agent; no Gemini, ficam de fora |

## Fontes, versões e isolamento

- **Adapter**: `@agentclientprotocol/claude-agent-acp` **0.109.0**, a versão que o registry do ACP resolvia hoje para `claude-acp` (a mesma que `crates/trama-acp/src/install/` instalaria). Instalado do npm numa pasta temporária do spike, com cache e `.npmrc` próprios, nada global. O Trama preferiria o binário da release; o npm traz o mesmo código.
- **Agent SDK**: `@anthropic-ai/claude-agent-sdk` **0.3.328**. O Claude Code embutido é o `@anthropic-ai/claude-agent-sdk-darwin-arm64/claude`, **2.1.328** (`claude --version`). Os trechos de binário citados são desse executável, lido com `strings`; os nomes minificados (`uu`, `KHi`, `Px`) só valem nessa versão.
- **Gemini CLI**: **0.41.2**, a instalação que já existia na máquina, em ACP v1 (`gemini --acp`). Para comparar, li o código da tag v0.70.0 (a `latest` do npm), que não foi executada.
- **Antigravity CLI**: `agy` **1.5.13**, a instalação que já existia, em `agy acp` (ACP v1).
- **Cliente**: um cliente ACP mínimo em JSON-RPC por linhas, porque a API do `trama-acp` ainda não manda servidores MCP nem um `_meta` livre (#98, #99). No v2 do Claude Agent, o `initialize` é o do Trama (`crates/trama-acp/src/process.rs`, `initialize_request`).
- **Isolamento** (vale para todas as execuções):
  - cada caso tem um HOME temporário próprio, e o ambiente do agente é montado do zero, sem o do Trama nem o da pessoa;
  - nenhuma chave de provider. O Gemini CLI e o Antigravity autenticam com a string falsa `spike-not-a-key`: o Gemini pelo método `gateway`, com a URL de um Gemini API falso em `127.0.0.1`; o Antigravity pelo método `gemini-api-key`, que aceita a chave sem conferir;
  - um `security` falso à frente no PATH registra cada chamada e responde como um keychain vazio. O Claude Code chama `security find-generic-password` pelo shell (`dst(...)`, [F]), então nunca chega ao keychain real; além disso, `CLAUDE_SECURESTORAGE_CONFIG_DIR` muda o nome do item (`Claude Code-credentials-<hash>`). O Gemini CLI roda com `GEMINI_FORCE_FILE_STORAGE=true`, que não carrega o `keytar`;
  - o Antigravity lê o keychain pelo `/usr/bin/security` por caminho absoluto (`zalando/go-keyring`, [F]), que o PATH não intercepta. Ele rodou dentro de um `sandbox-exec` que nega esse executável, os serviços do `securityd` e a rede fora de `127.0.0.1`. O log dele confirma a tentativa barrada: `Failed to load stored token from keyring, falling back to file: fork/exec /usr/bin/security: operation not permitted` **[O]**;
  - `HTTPS_PROXY` e `HTTP_PROXY` apontam um proxy local que só repassa para `127.0.0.1` e registra o resto. O Claude Code e o Gemini CLI não tentaram sair da máquina; o Antigravity tentou `generativelanguage.googleapis.com:443` com a chave falsa e foi recusado no proxy **[O]**;
  - cada hook e cada servidor MCP de teste registra o HOME que recebeu, e todos viram o HOME temporário **[O]**.
- **Desvio**: antes de montar o isolamento, rodei uma vez `gemini --version` e `agy --version` com o HOME real. O `gemini.js` lê `~/.gemini/settings.json` ao subir, para escolher a memória do Node [F]; não li o conteúdo, e nada foi gravado.
- Os scripts e os logs de cada execução ficaram na pasta temporária do spike, fora do repositório. Os testes `#[ignore]` de `crates/trama-acp/tests/spike_*.rs` reproduzem os pontos observáveis (§7).

---

## 1. Hooks na camada de flag do Claude Agent (critério 1)

O Trama mandou hooks em `_meta.claudeCode.options.settings.hooks`, e o `~/.claude/settings.json` do HOME temporário tinha cópias. Sem login, o turno termina em `Authentication required`, mas o `SessionStart` e o `UserPromptSubmit` disparam antes disso **[O]**.

| Caso | `SessionStart` | `UserPromptSubmit` |
|---|---|---|
| mesmo `command` na flag e no arquivo | 1 | 1 |
| mesmo `command`, `timeout: 30` só na flag | 1 | 1 |
| mesmo `command`, `matcher` diferente (`startup` no arquivo, `startup\|resume` ou `*` na flag) | 1 | 1 |
| mesmo `command` no arquivo do usuário, no `.claude/settings.json` do projeto e na flag | — | 1 |
| só na flag / só no arquivo | 1 / 1 | 1 / 1 |
| o mesmo `command` num plugin local (`options.plugins`) e na flag | — | **2** |
| `disableAllHooks: true` na flag, com hooks na flag e no arquivo | 0 | 0 |

- **Confirma a I49**: a camada de flag é mais uma fonte na dedup do Claude Code, e o `timeout` e o `matcher` ficam fora da chave, como em `m4b-agent-dedupe.md` §4.1.
- A cópia de plugin roda à parte, como diz a doc. É por isso que a I49 não manda os hooks de plugin.
- `disableAllHooks` na flag derruba também os hooks da própria flag, como previa `m4b-claude-agent-overlay.md` §5.2. Se o Trama quiser desligar os hooks do Claude Code e manter os dele, esse não é o caminho.
- **[O]** O hook de um plugin instalado de um marketplace de pasta (`claude plugin install`) não rodou no primeiro `UserPromptSubmit` em 1 de 4 execuções com a trava, e rodou nas outras 3 e nas 2 sem a trava. **[I, média]**: os plugins de marketplace carregam em paralelo com o primeiro prompt. Não é efeito da trava.

## 2. A trava `strictPluginOnlyCustomization: ["mcp"]` (critério 2)

Servidores stdio de teste em todas as fontes: `userA` no `mcpServers` do `~/.claude.json`, `localB` em `projects[<checkout>]`, `projC` no `.mcp.json` do checkout, `plugD` num plugin local do SDK, `plugI` num plugin instalado de um marketplace e `dynE` no `session/new`. A trava foi em `_meta.claudeCode.options.managedSettings`, que o adapter espalha nas opções do SDK.

| Caso | Subiram | Não subiram |
|---|---|---|
| sem a trava | `userA`, `localB`, `projC`, `plugD`, `dynE` | — |
| com a trava | `plugD`, `dynE`; num caso à parte, `plugI` | `userA`, `localB`, `projC` |
| com a trava e o Trama mandando `userA`, `localB` e `projC` no `session/new` com esses nomes | cada um uma vez | — |
| com a trava e um servidor de plugin com o mesmo comando e os mesmos argumentos de um do `session/new` | um processo só | o do plugin |
| sem a trava, `session/new` com o nome `userA` e outra definição | a do `session/new` | a do arquivo |
| sem a trava, `deniedMcpServers: [{"serverName": "userA"}]` e `disabledMcpjsonServers: ["projC"]` na flag | `localB`, `plugD`, `dynE` | `userA`, `projC` |
| com a trava, `enabledPlugins: {"spikeplug@spikemkt": false}` na flag | — | o plugin inteiro: servidor, hook e skill |

- **Confirma a I60** sem managed de administrador: a trava tira os arquivos e deixa os plugins e o `session/new`, e o Trama reenvia os servidores de arquivo com os nomes do agente sem conectar nada duas vezes.
- Também ficou observado o que a I60 usa como rede de segurança: o nome igual troca a definição, a flag nega por nome, e um plugin com o mesmo endpoint de um servidor configurado é suprimido.

### 2.1 Com um managed de administrador

- **Não observável.** Os caminhos de um managed de administrador no macOS pedem root (`/Library/Application Support/ClaudeCode/managed-settings.json` e `managed-settings.d/`, `/Library/Managed Preferences/[<usuário>/]com.anthropic.claudecode.plist`), e o server-managed vem da conta. O desvio de caminho para testes está desligado no binário: `function KHi(){return}` antes do `switch` que escolhe `/Library/Application Support/ClaudeCode` [F].
- Esta máquina não tem nenhum deles: as duas pastas não têm plist nem arquivo do Claude Code. As execuções acima rodaram sem tier de administrador.
- **Pelo código** [F]:
  - A descrição de `parentSettingsBehavior` no binário diz que, no padrão `"first-wins"`, o tier pai (`Options.managedSettings` / `--managed-settings`) "is dropped — admin tiers are the only policy source". Com `"merge"`, ele entra por baixo do do administrador, filtrado para só restringir.
  - A trava passa por esse filtro: `u=r[0]==="strictPluginOnlyCustomization"?l:Px(l)`.
  - O motivo que o Claude Code registra é `an administrator's managed settings apply and do not set parentSettingsBehavior to 'merge'`.
- **[I, alta]** Com um managed de administrador sem `merge`, a trava não vale, e o agente carrega também os servidores de arquivo. Pelo que está observado na tabela acima, o resultado ainda não duplica nada: o Trama manda os servidores com os nomes do agente (nome igual conecta uma vez) e nega na flag os apelidos de endpoint. É o plano B da I60.
- **Detectar o tier de administrador**: o ACP v2 do adapter não repassa o `system/init`, e um prompt `/mcp` sem login não devolve nada **[O]**. Sobra ao Trama olhar os caminhos acima e o cache do server-managed, `~/.claude/remote-settings.json` [F]. O server-managed só aparece depois do primeiro download, então essa checagem tem um ponto cego.

## 3. OAuth de um servidor mandado no `session/new` (critério 3)

- **Como deu para observar sem conta**: um servidor MCP Streamable HTTP local que só atende `Authorization: Bearer TOKEN-…`, e um token gravado à mão no armazenamento em texto do Claude Code no HOME temporário (`~/.claude/.credentials.json`, `mcpOAuth[<chave>]` com `accessToken` e `expiresAt`). Com o `security` falso dizendo que o item não existe, o Claude Code cai nesse arquivo [F, `readAsyncStrict`].
- **A chave**: `uu(nome, config)` = `` `${nome}|${sha256(_({type, url, headers: headers||{}})).hex[0..16]}` `` [F]. Gravei dois tokens, um com o hash do `JSON.stringify` na ordem de inserção e outro com as chaves ordenadas; o servidor recebeu o primeiro **[O]**.

| `session/new` (com a trava) | Servidor no `~/.claude.json` | Bearer recebido |
|---|---|---|
| mesmo nome, mesma URL, sem headers | `srv`, mesma URL | **o token guardado** |
| mesmo nome, mesma URL, `X-A` e `X-Extra` na mesma ordem | `srv` com os mesmos headers | **o token guardado** |
| outro nome (`srv2`) | `srv` | nenhum |
| mesma URL com `/` no fim | `srv` | nenhum |
| um header a mais | `srv` sem headers | nenhum |
| os mesmos headers em outra ordem | `srv` com `X-A`, `X-Extra` | nenhum |
| nada no `session/new`, sem a trava, arquivo com `"type": "streamable-http"`, token na chave de `"http"` | — | **o token guardado** |

- **Confirma a I60**: um servidor do Trama com o nome, a URL e os headers do arquivo usa o login que o Claude Code guardou, mesmo com a trava tirando o servidor do arquivo. A chave não depende do escopo.
- Regras de envio para o #98:
  - mandar `type: "http"`, a URL exatamente como está no arquivo e os headers na ordem do arquivo; um `streamable-http` do arquivo vira `http` antes do hash;
  - qualquer header a mais muda a chave, inclusive um `Authorization` que o Trama acrescente. Um header que não é `Authorization` não impede o OAuth **[O]**.
- Sem token, o Claude Code tenta a descoberta OAuth no próprio servidor (`/.well-known/oauth-protected-resource`, `/.well-known/oauth-authorization-server`, `/.well-known/openid-configuration`) e o registro dinâmico (`POST /register`) **[O]**. Como nada disso existia, nenhuma elicitation de URL chegou ao cliente, e o adapter mandou o `notice` `MCP server "srv2" failed to start` **[O]**. O fluxo com uma elicitation de URL até o fim não foi observado.
- **[I, alta]** No Mac da pessoa, o token fica no keychain, e não no arquivo. A busca usa a mesma função `uu` nos dois armazenamentos [F], então o resultado vale para o keychain.

## 4. Gemini CLI 0.41.2 (critério 4)

### 4.1 Hooks por um arquivo de settings gerado

- `GEMINI_CLI_SYSTEM_SETTINGS_PATH` aponta o arquivo de settings de sistema, que fica acima do usuário e do workspace [F, `getSystemSettingsPath`]. Os arrays de hooks das camadas se somam (`mergeStrategy: "concat"`) [F].
- **O arquivo vale por sessão, e não por turno.** O `session/new` lê as settings de novo (`loadSettings(cwd)`), e os hooks ficam no config da sessão até ela acabar [F]. Uma segunda sessão aberta 11 s depois de reescrever o arquivo usou os hooks novos, e a primeira ficou com os dela **[O]**. Aberta logo depois, pegou o cache: as settings de cada pasta ficam 10 s guardadas (`settingsCache`, `defaultTtl: 1e4`) [F, O].
- A variável é do processo, e o Trama tem um processo por agente. Então o arquivo é um só para todas as sessões do processo, e duas threads do mesmo checkout abertas a menos de 10 s uma da outra recebem os mesmos hooks.
- **Pasta confiável**: com `security.folderTrust.enabled` no padrão (`true`), numa pasta não confiável nenhum hook roda e nenhum servidor conecta, **nem os do `session/new`** **[O]**. `--skip-trust` ou `GEMINI_CLI_TRUST_WORKSPACE=true` confiam na pasta [F, O]. É o mesmo que a I07 decide para o `trama run`.
- **Dedup**: a chave é `${name}:${command}` [F]. O mesmo `command` sem `name` no arquivo de sistema e no do usuário rodou uma vez; com `name` num e sem no outro, rodou duas **[O]**.

### 4.2 Quais eventos disparam no modo ACP

Num turno com o Gemini API falso pedindo uma tool MCP, que o cliente aprovou e o servidor respondeu:

| Claude Code | Gemini CLI | No modo ACP da 0.41.2 | Na 0.70.0, pelo código |
|---|---|---|---|
| `PreToolUse` | `BeforeTool` | **não dispara** **[O]** | não: o `runTool` da sessão ACP chama `invocation.execute` direto, sem o `executeToolWithHooks` [F] |
| `PostToolUse` | `AfterTool` | **não dispara** **[O]** | não [F] |
| `UserPromptSubmit` | `BeforeAgent` | **não dispara** **[O]**: a sessão ACP fala com o `GeminiChat`, e o hook fica no `GeminiClient` [F] | dispara: a sessão passou a usar `geminiClient.sendMessageStream` [F] |
| `Stop` | `AfterAgent` | **não dispara** **[O]** | dispara [F] |
| `SessionStart` | `SessionStart` | **não dispara** **[O]**: só o caminho não interativo chama `fireSessionStartEvent` [F] | não [F] |
| `SessionEnd` | `SessionEnd` | dispara uma vez, quando o processo sai, com o `session_id` do config do processo, e não o da sessão ACP **[O]** | não conferido |
| `PreCompact` | `PreCompress` | não observado | — |
| `Notification` | `Notification` | não observado | — |
| — | `BeforeModel`, `AfterModel`, `BeforeToolSelection` | disparam a cada request do chat principal **[O]** | [F] |

- **Contradiz a I49 no Gemini CLI**: a injeção e a dedup funcionam, mas os eventos que importam aos hooks do Claude Code não disparam num turno ACP. A I49 previa que só um evento sem equivalente ficaria de fora; aqui o equivalente existe e não dispara.
- O teste `the_acp_mode_runs_no_session_start_and_no_tool_hooks` quebra quando uma versão nova passar a disparar esses eventos.

### 4.3 Servidores do `session/new`

- **Troca por nome, dentro da sessão** **[O]**: com `sharedG` nas settings do usuário e outro `sharedG` no `session/new`, o modelo recebeu `mcp_sharedG_ping_sharedG_session`, e não a tool do arquivo. Os servidores do `session/new` entram por cima de `settings.merged.mcpServers` pelo nome (`mergedMcpServers[server.name] = …`) [F].
- **Os servidores das settings conectam também no `initialize`** **[O]**: o handler do `initialize` inicializa o config do processo (`this.context.config.initialize()`), que sobe os servidores das settings do usuário antes de qualquer sessão. Cada sessão sobe os dela de novo. Um servidor do arquivo roda duas vezes (uma do processo, outra da sessão) sem o Trama mandar nada, e o de mesmo nome do `session/new` troca só o da sessão.
- Não há comparação por endpoint [F, `m4b-agent-dedupe.md` §2.2]; não testei.
- As tools MCP chegam ao modelo como `mcp_<servidor>_<tool>` **[O]**.

### 4.4 Skills (I58)

- [F] O Gemini CLI só procura skills em pastas fixas, sem chave de settings para acrescentar uma: as das extensões, `~/.gemini/skills` e `~/.agents/skills`, e, numa pasta confiável, `.gemini/skills` e `.agents/skills`. Vale a de maior precedência pelo nome (workspace > usuário > extensão).
- **[I, alta]** Não há caminho por turno sem instalar uma extensão na config da pessoa. As skills de `~/.agents/skills` e `.agents/skills`, que também estão no padrão da I22, o Gemini já lê sozinho. Pela I58, as outras ficam de fora no Gemini.

## 5. Antigravity 1.5.13 (critério 5)

Servidores stdio de teste: `globalB` e `shared` no `~/.gemini/config/mcp_config.json`, `wsA` no `.agents/mcp_config.json` do checkout.

- Sem `authenticate`, o `session/new` responde `Authentication required` **[O]**. Com `authenticate` pelo método `gemini-api-key` e a chave falsa em `_meta["api-key"]`, o login passa sem conferir (`Auth succeeded`), a sessão abre e o prompt termina em `end_turn`, com as chamadas ao modelo recusadas no proxy **[O]**.

| `session/new` | Subiram |
|---|---|
| `shared` (outra definição) e `dynC` | `globalB`, `shared` do arquivo, `wsA`, `dynC`; **o `shared` do cliente não sobe** |
| `shared` com a mesma definição do global | um processo só |
| `wsA` com outra definição | **a do cliente**; a do workspace não sobe |
| `alias`, com o comando e os argumentos do `shared` global | `shared` do arquivo **duas vezes** |

- **A regra de junção** **[O]**:
  - os servidores globais sobem quando o processo começa, antes de qualquer sessão;
  - os do workspace só subiram depois do primeiro prompt: sem prompt, 6 s depois do `session/new`, ainda não tinham subido;
  - num nome igual a um global, vale o do Antigravity, e o do cliente é descartado sem aviso;
  - num nome igual a um do workspace, vale o do cliente;
  - não há dedup por endpoint.
- `--include-default-customizations=false` não muda nada disso **[O]**.
- Sem `--process-per-session`, o `initialize` não traz `mcpCapabilities`, então o cliente só pode mandar stdio. Com a flag, vem `{"http": true}` **[O]**, como a doc sugeria.
- O Antigravity lê o próprio login do keychain ao subir (§ Isolamento). Um teste do Trama que suba o `agy` precisa do `sandbox-exec`.

## 6. O que isso muda para #98 e #99

- **Claude Agent (#98)**: a I49 e a I60 valem como estão. O que o código precisa respeitar:
  - mandar cada servidor de arquivo com o nome do agente, `type: "http"`, a URL exata e os headers na ordem do arquivo, para o OAuth guardado continuar valendo (§3);
  - não mandar os hooks de plugin, que rodariam duas vezes (§1);
  - um `disableAllHooks: true` na flag derruba também os hooks que o Trama manda ali (§1). Para o Trama manter os dele com os do Claude Code desligados, o caminho seria a trava `["hooks"]` com um plugin do turno (`m4b-claude-agent-overlay.md` §5.3), que este spike não testou;
  - o plano B do managed de administrador funciona com as peças observadas em §2; detectar o tier fica pela checagem de arquivos (§2.1).
- **Gemini CLI (#99)**: o mecanismo de injeção existe, mas no modo ACP da 0.41.2 os hooks do Claude Code não teriam onde rodar (§4.2). O Gemini também precisa de `--skip-trust` para usar qualquer servidor do Trama (§4.1) e conecta os servidores das settings no `initialize` por conta própria (§4.3).
- **Antigravity (#99)**: "os outros agentes recebem só os servidores do Trama" (ADR 0006) dá uma conexão por nome, mas, num nome igual a um global do Antigravity, com a definição dele. Um servidor do Trama que repete o endpoint de um do Antigravity com outro nome conecta duas vezes. Sem `--process-per-session`, só stdio.

## 7. Testes `#[ignore]` (seam 4)

Em `crates/trama-acp/tests/`, com o apoio em `tests/spike/` (o laboratório, o cliente ACP, o servidor MCP HTTP, o Gemini API falso e o proxy local). Nenhum toca o registry, o npm ou uma conta: os executáveis vêm de variáveis de ambiente, e sem elas cada teste avisa e passa.

| Arquivo | Variáveis | O que reproduz |
|---|---|---|
| `spike_claude.rs` | `TRAMA_SPIKE_CLAUDE_ACP` (o `claude-agent-acp` ou o `dist/index.js` dele) e `TRAMA_SPIKE_NODE` | §1, §2 e §3 |
| `spike_gemini.rs` | `TRAMA_SPIKE_GEMINI` (o `gemini` ou o `bundle/gemini.js`) e `TRAMA_SPIKE_NODE` | §4 |
| `spike_antigravity.rs` (só macOS) | `TRAMA_SPIKE_AGY` | §5 |

```sh
TRAMA_SPIKE_CLAUDE_ACP=/abs/claude-agent-acp/dist/index.js TRAMA_SPIKE_NODE=/abs/node \
    cargo test -p trama-acp --test integration -- --ignored --test-threads 2 spike_claude::
```

Os 22 testes passaram nesta máquina com as versões acima: 12 do Claude Agent, 6 do Gemini CLI e 4 do Antigravity. O plugin instalado de marketplace (§2, `plugI`, e o `enabledPlugins` na flag) e as skills do plugin do turno (I58) ficaram só na execução manual: o teste precisaria rodar `claude plugin install` dentro do laboratório.

## Lacunas

1. **Managed de administrador**: não observado (§2.1).
2. **Conectores do claude.ai**: exigem a conta; a supressão do conector por URL (I60) continua só lida no binário (`m4b-claude-agent-overlay.md` §2.2).
3. **Login OAuth novo pelo adapter**: a descoberta falhou localmente antes de chegar a uma elicitation de URL; o caminho feliz não foi visto.
4. **Gemini CLI 0.70.0**: só lido. A diferença do `BeforeAgent` e do `AfterAgent` vem do código.
5. **`PreCompress` e `Notification` do Gemini**: não exercitados.
6. **Hooks do Antigravity**: o critério só pedia o MCP; os hooks dele não foram testados.
7. **Hook de plugin de marketplace no primeiro prompt**: falhou 1 vez em 4, sem causa confirmada (§1).
8. **Keychain real do Claude Code**: o spike usou o armazenamento em texto; a equivalência com o keychain vem do código (§3).
