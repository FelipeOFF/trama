# Settings

As settings do Trama ficam em dois arquivos JSON (H31, H44):

- **instância**: `~/.trama/settings.json`, ou `$TRAMA_HOME/settings.json` quando `TRAMA_HOME` troca o diretório da instância. Vale para todos os workspaces.
- **workspace**: `<workspace>/.trama/settings.json`, na raiz do workspace. Sobrescreve o arquivo da instância chave por chave e é versionado junto com o `.trama/`, então vai para o time: nada pessoal nem secreto entra nele.

O arquivo do workspace sobrescreve o da instância assim: dois objetos se mesclam chave por chave, e qualquer outro valor substitui o de baixo. `null` apaga a chave, inclusive dentro de um objeto, e a setting volta ao padrão. As flags do CLI, como o `--model` e o `--sandbox` do `trama run`, passam na frente dos dois arquivos, mas só no turno que o próprio processo executa: o prompt que entra na fila de uma thread com turno aberto é lido pelo turno do outro processo, no modelo e com as settings dele.

Os segredos nunca entram nas settings. As chaves de API e os logins ficam nas credenciais cifradas da instância (`trama auth login <provider>`), e as variáveis de ambiente do provider passam na frente delas.

Os outros segredos, como o token de um servidor MCP, ficam no cofre da instância, cifrado com a mesma chave das credenciais: `trama secret set NOME` lê o valor sem eco, `trama secret import <arquivo .env>` guarda as variáveis de um `.env`, `trama secret list` mostra os nomes sem os valores e `trama secret remove NOME` apaga o valor. Um valor que começa por `op://`, como `op://Dev/GitHub/token`, é uma referência do 1Password, resolvida pelo `op read` na hora do uso. As settings da instância guardam só as opções de cada segredo, em `secrets.<NOME>`, e o agente as lê e muda pela `trama_settings` sem ver o valor.

## Schema e conferência

O schema das settings é o [`settings.schema.json`](../settings.schema.json) da raiz do repositório, um JSON Schema 2020-12. O Trama embute esse mesmo arquivo no binário e confere cada arquivo de settings contra ele ao ler. Um arquivo pode declarar o schema para o editor conferir enquanto a pessoa escreve:

```json
{
  "$schema": "https://raw.githubusercontent.com/FelipeOFF/trama/main/settings.schema.json"
}
```

Ao ler as settings, o Trama recusa o arquivo inteiro quando acha:

- uma chave que o schema não descreve, como um erro de digitação;
- um valor fora do schema, como um texto onde a chave pede `true` ou `false`;
- no arquivo do workspace, uma chave que só vale na instância (H46), como a `secrets`. As de aparência, atalhos e notificações, que vêm nos marcos seguintes, também serão;
- num provider da M3a, como `providers.anthropic`, a `api`, o `preset` ou os `headers`, que só valem num provider custom (H49).

O comando sai com 2 e diz a chave e o arquivo. Uma chave que não existe aparece no objeto que não a tem, como em:

```text
erro: a setting `sandbox` em /home/ana/.trama/settings.json não vale: a chave `enable` não existe; as que valem são `enabled`
```

O schema confere cada arquivo sozinho. O que depende dos dois arquivos mesclados fica com quem lê a chave, quando ela é usada: o `command` obrigatório de um agente declarado, o `preset` ou a `api` com `base_url` de um provider custom e o formato do `model`.

`trama settings check` confere sem rodar turno os arquivos da instância e do workspace do diretório atual. Ele confere cada arquivo contra o schema e, se os dois passam, as settings mescladas como um turno as leria: o modelo, cada provider e cada agente declarado. Sai com 0 quando tudo vale e com 2 apontando cada problema no stderr. Fora de um workspace, confere só o arquivo da instância. Com `claude_code.enabled` ligada, ele também lê os hooks do `~/.claude/settings.json` e do `.claude/settings.json` e do `.claude/settings.local.json` da raiz e de cada repositório do workspace: um arquivo que não é um objeto JSON, um hook que fica de fora e um tipo que o Trama ainda não roda saem como aviso, sem mudar o código de saída, porque esses arquivos são do Claude Code. O mesmo vale para os plugins habilitados: o que fica de fora deles, os hooks deles e as opções sensíveis que ficam vazias saem como aviso.

## O agente e as settings

Quando a pessoa pede, o agente nativo do Trama lê e muda as settings com a tool `trama_settings` (H45). Os caminhos são JSON Pointer, como `/sandbox/enabled`:

- `schema` devolve este documento, o schema e onde ficam os dois arquivos;
- `get` devolve o valor efetivo e de onde ele vem: o arquivo da instância, o do workspace, uma flag do CLI ou o padrão. Com um escopo, `instance` ou `workspace`, devolve o valor daquele arquivo;
- `set` grava o valor no arquivo do escopo pedido, no lugar do que havia, e `unset` tira a chave dele.

Antes de gravar, a tool confere o arquivo mudado como o `trama settings check`: contra o schema e como um turno leria as settings mescladas. Uma mudança que não vale é recusada sem gravar nada. A gravação é atômica, por um arquivo temporário e um `rename`, e não perde a escrita de outro processo: se o arquivo mudou entre a leitura e a gravação, a tool o relê e refaz a mudança. Ela reescreve o arquivo formatado, com as chaves em ordem alfabética, e um arquivo que é symlink continua symlink.

Os valores que podem trazer um token voltam redigidos na leitura, como `[redacted]`: os headers dos providers, as variáveis de `env` dos agentes, cada argumento de `args` dos agentes, na lista com o mesmo tamanho, e a parte `usuário:senha@` de qualquer URL, como em `https://[redacted]@llm.example.com/v1`, com o resto da URL visível. Cada um é mudado pelo próprio caminho, e um `set` que traz o valor redigido, inclusive numa lista de `args` ou no lugar do `usuário:senha` de uma URL, é recusado, para não trocar o valor escondido pelo marcador.

A mudança vale na hora, como qualquer mudança nos arquivos (abaixo). A tool só existe no turno de provider: um agente externo, como o Claude Agent, edita os arquivos pelas próprias tools, sem a conferência. Os arquivos continuam editáveis à mão. Uma edição do agente nativo num arquivo de settings pelo `edit_file` ou pelo `apply_patch` é conferida como no `trama settings check`, e os problemas voltam no resultado da tool.

## Quando a mudança vale

Uma mudança nos arquivos vale na hora no processo que está rodando, venha ela da `trama_settings`, das tools de edição, do terminal ou da pessoa (H53). O turno de provider relê os arquivos no começo de cada rodada:

- `model`: nas threads novas; o turno e as threads que já existem seguem com o modelo delas;
- `auto_resume`, `sandbox.enabled`, `terminal.max_timeout_ms` e `compaction.*`: na próxima rodada, com o terminal nas chamadas que começam nela;
- `providers.<id>`: no próximo request, com o provider montado de novo;
- `agents.<id>`: no próximo turno do agente, que sobe de novo; o turno em andamento termina no processo antigo;
- `skills.*`: no próximo turno, que lê as pastas de skills de novo;
- `hooks`, `disableAllHooks`, `claude_code.enabled` e `enabledPlugins`: na próxima rodada, que lê de novo os hooks do Trama, os dos arquivos do Claude Code e os dos plugins;
- `mcp.*`: na próxima rodada: um servidor novo ou com a declaração mudada conecta, um que saiu da lista cai, e os tempos valem nas chamadas seguintes;
- `secrets.<NOME>`: a redação, no próximo turno, junto com os valores que o `trama secret` guardou em outro processo.

Quem executa o turno também vê a mudança que chega com uma mensagem na fila. Um arquivo que muda para uma versão que não vale (JSON quebrado, chave desconhecida, valor fora do schema ou chave só da instância no workspace) não derruba o turno: o processo segue com a última versão válida dele e avisa uma vez no stderr, com a chave e o arquivo. Um valor que o turno não consegue usar, como um provider custom sem `api`, mantém o que valia, também com aviso. Sem versão válida anterior, o comando sai com 2.

## Hooks

A chave `hooks` usa o schema dos hooks do Claude Code, com os nomes dele em camelCase, para um bloco copiado do `~/.claude/settings.json` valer sem mudança. Cada evento leva uma lista de grupos, e cada grupo, um `matcher` e os `hooks` que rodam quando ele casa:

```json
{
  "hooks": {
    "PreToolUse": [
      { "matcher": "Bash", "hooks": [{ "type": "command", "command": "./scripts/confere-comando.sh" }] }
    ]
  }
}
```

Os hooks do arquivo da instância e os do arquivo do workspace se somam: o workspace acrescenta hooks, em vez de substituir os da instância. Como as outras settings, os hooks são relidos no começo de cada rodada. Um grupo com um matcher que não é uma regex válida, ou um hook `command` sem `command`, ou com um `if` que não é uma regra de permissão, fica de fora com um aviso no stderr, e o resto vale; o `trama settings check` aponta cada um como erro.

- **Fontes do Claude Code:** com `claude_code.enabled` ligada, o padrão, os hooks do `~/.claude/settings.json` e do `.claude/settings.json` e do `.claude/settings.local.json` da raiz do checkout se somam aos do Trama, relidos a cada rodada como eles. Desses arquivos o Trama só lê o `hooks` e o `disableAllHooks`; o resto é do Claude Code e não passa pelo schema do Trama. Um arquivo do Claude Code que não é um objeto JSON fica de fora com um aviso, e os outros valem.
- **Plugins:** com `claude_code.enabled` ligada, os hooks dos plugins habilitados do Claude Code também se somam, depois dos arquivos do Claude Code (veja [Plugins](#plugins)).
- **Hook repetido:** dois hooks com a mesma chave do Claude Code são o mesmo hook, venham de que fonte vierem, e rodam uma vez quando os dois casam. A chave é o tipo, o `if` e, no `command`, o `shell` (`bash` quando falta), o `command` e os `args`; no `http`, a `url`; no `mcp_tool`, o `server`, a `tool` e o `input`; no `prompt` e no `agent`, o `prompt`. Num hook de plugin, a chave vê o `command` e os `args` com `${CLAUDE_PLUGIN_ROOT}` e `${CLAUDE_PLUGIN_DATA}` já trocados, então o mesmo script em dois plugins são dois hooks. O matcher, o `timeout` e os outros campos ficam de fora da chave, e vale a cópia da fonte que vem primeiro nesta ordem: o workspace, a instância, o `.claude/settings.local.json`, o `.claude/settings.json`, o `~/.claude/settings.json` e os plugins, em ordem de id, e, num mesmo arquivo, a que aparece primeiro.
- **`disableAllHooks`:** desliga todos os hooks, os do Trama e os do Claude Code. Segue a precedência do Claude Code, com as settings do Trama na frente dos arquivos dele, como a camada de flag do Claude Code: vale o da primeira fonte que o define, nesta ordem: o workspace, a instância, o `.claude/settings.local.json`, o `.claude/settings.json` e o `~/.claude/settings.json`. Um `false` no workspace vence um `true` da instância, um `false` no `.claude/settings.json` vence um `true` do `~/.claude/settings.json`, e um `false` do Trama vence um `true` do Claude Code. Com `claude_code.enabled` desligada, o `disableAllHooks` dos arquivos do Claude Code não conta.
- **`trama hooks list`:** mostra, só para leitura, os hooks que um turno no diretório atual rodaria, da fonte que vale mais para a que vale menos: o evento, o matcher, o tipo (com o comando de um `command`), a origem e o arquivo de cada um, e de qual hook anterior ele é cópia, quando é. O que ficou de fora sai no stderr, e um `disableAllHooks` ligado é avisado. Com `--json`, a lista sai em JSON.
- **Onde rodam:** nos turnos de provider. Um turno de agente externo, como o do Claude Agent, ainda não roda os hooks do Trama.
- **Skills:** os hooks do `hooks` do frontmatter de uma skill passam a valer quando ela é invocada, pela tool `skill` ou pelo `/nome`, e continuam até o fim da thread, inclusive num turno de outro processo: a invocação grava o bloco como ele estava, e os hooks dele entram depois dos das settings. Pela tool, eles valem a partir da rodada seguinte; pelo `/nome`, já no `UserPromptExpansion` dos prompts seguintes e desde a primeira rodada do turno. Invocar a skill de novo registra os hooks dela de novo, no lugar dos anteriores. Um hook com `"once": true` sai depois da primeira execução que roda bem, isto é, que sai com um código que não é o 2 e sem falha, e isso também fica gravado; nas settings, o `once` é ignorado. Um hook da skill igual a um das settings roda uma vez, como o hook repetido entre fontes. O `disableAllHooks` desliga também os hooks das skills.
- **Eventos:** `PreToolUse`, antes de cada tool nativa, e `PostToolUse` ou `PostToolUseFailure`, depois dela, na falha e na interrupção. Tudo roda na task da chamada, sem segurar as outras chamadas da rodada. O `UserPromptSubmit` dispara no processo que recebe o prompt, antes de gravá-lo ou de pô-lo na fila, na thread nova, na ociosa, na fila e no `--now`; a mensagem que sai da fila não dispara de novo, e numa thread de agente externo o hook é do agente. Depois dele, o `UserPromptExpansion` roda antes de o `/nome` de uma skill expandir no prompt. O `PostToolBatch` dispara uma vez por rodada com tools, depois que todas terminam e antes do request seguinte. O `Stop` dispara antes de fechar um turno `completed` sem `max_tokens`, e o `StopFailure`, depois que o turno fecha `failed`, ou `completed` com `max_tokens`, no processo que o fecha; um turno cancelado não dispara nenhum dos dois. Os outros eventos são aceitos e ainda não disparam; o efeito de cada um na tabela abaixo diz quais nunca disparam e por quê.
- **Nomes das tools:** o hook vê o `terminal` como `Bash`, o `read_file` como `Read`, o `edit_file` como `Edit`, o `grep` como `Grep`, o `fetch` como `WebFetch` e a `skill` como `Skill`, com `command`, `file_path` (absoluto), `pattern`, `url` e `skill` (o nome da skill) no `tool_input`, e o matcher casa esses nomes. As outras tools, como o `apply_patch`, seguem com o nome e o input do Trama.
- **Handlers:** roda o `command`. O `http`, o `mcp_tool`, o `prompt` e o `agent` são aceitos e ainda não rodam: cada tipo avisa uma vez por turno, quando um hook dele casa, e o `trama settings check` avisa cada um.
- **Matchers:** `*`, vazio ou ausente casam tudo; um texto só com letras, dígitos, `_`, `-`, espaço, `,` e `|` é um nome exato ou uma lista de nomes; qualquer outro texto é uma regex sem âncora. No `FileChanged` e no `StopFailure`, hífen, espaço e vírgula já levam para regex. Num evento sem matcher (`UserPromptSubmit`, `Stop`, `PostToolBatch` e outros), o matcher do grupo é ignorado.
- **`if`:** uma regra de permissão do Claude Code filtra a chamada, nos eventos de tool. `Bash(git *)` confere cada subcomando, inclusive os de `$()` e de crases, sem as atribuições `VAR=x` do começo; um comando que não dá para quebrar roda o hook. `Edit(*.ts)`, `Read(/src/**)` e `Read(~/.env)` conferem o caminho no estilo do `.gitignore` (`/` é a raiz do checkout, `//` a do disco e `~/` o HOME), `WebFetch(domain:example.com)` confere o host, e `mcp__servidor` casa todas as tools do servidor. Em outro evento, um hook com `if` não roda.
- **Processo:** a forma shell roda o `command` com `bash -c`, ou `pwsh -Command` com `"shell": "powershell"`; com `args`, a forma exec roda o executável sem shell, com `${CLAUDE_PROJECT_DIR}` trocado nos argumentos. O cwd é a raiz do checkout, a entrada vai no stdin e a saída volta por pipes, sem terminal, num grupo de processos próprio. O ambiente é o do processo do Trama sem as variáveis de credencial dos providers, com `CLAUDE_PROJECT_DIR` e `TRAMA_PROJECT_DIR` na raiz do checkout. Os hooks que casam rodam ao mesmo tempo e até o fim. Cancelar o turno, como no Ctrl-C, mata os hooks que rodam, com o que eles abriram no grupo.
- **Prazos:** o `timeout` padrão é de 600 s no `command`, 30 s no `UserPromptSubmit`, no `PreModelSwitch` e no `PostModelSwitch` e 10 s no `MessageDisplay`. Os hooks do `SessionEnd` dividem 1,5 s, ou o maior `timeout` deles, até 60 s. O fim do prazo mata o hook e deixa a ação seguir, menos no `PreModelSwitch`, em que ele mantém o modelo. O `statusMessage` aparece no stderr do `trama run` quando o hook começa.
- **Em segundo plano:** um `command` com `async` roda sem o evento esperar, sem prazo e sem decidir nada. Quando ele termina, o `additionalContext` e o `systemMessage` dele chegam ao modelo no request seguinte da thread, como lembrete, e ficam no transcript; os que ainda rodam no fim do `trama run` morrem. O `asyncRewake` roda do mesmo jeito, mas com prazo, e o exit 2 manda o stderr dele, ou o stdout sem stderr, ao modelo no request seguinte.
- **Entrada:** um JSON no stdin com `session_id` (o id da thread), `cwd`, `hook_event_name`, `tool_name`, `tool_input` e `tool_use_id`. O `PostToolUse` leva também `tool_response`, o texto do resultado, e `duration_ms`; o `PostToolUseFailure`, `error`, `is_interrupt` e `duration_ms`. O `UserPromptSubmit` leva `prompt`, o texto do prompt. O `PostToolBatch` leva `tool_calls`, uma lista com o `tool_name`, o `tool_input`, o `tool_use_id` e o `tool_response` de cada chamada da rodada, com o resultado em texto, como o modelo o recebe. O `Stop` leva `stop_hook_active`, verdadeiro quando um `Stop` já continuou o turno, e `last_assistant_message`, o texto da última resposta. O `StopFailure` leva `error`, o tipo de erro, `last_assistant_message`, o texto `API Error: …` da falha ou a resposta cortada pelo `max_tokens`, e, numa falha, `error_details`, o status e a mensagem do provider. O `UserPromptExpansion` leva `expansion_type` (`slash_command`), `command_name`, `command_args` (os argumentos como a pessoa os escreveu), `command_source` (`personal`, `project` ou `plugin`) e `prompt`, o texto do prompt como foi escrito. Numa thread nova, o `session_id` dos dois já é o id que ela vai ter.
- **Saída:** a tabela é a do Claude Code.
  - O exit 0 aplica o JSON do stdout, quando ele é um objeto só, com nada além de espaço em volta. Outro texto, um array ou um texto JSON são texto puro, que chega ao modelo só no `UserPromptSubmit`, no `UserPromptExpansion`, no `SessionStart` e no `PostModelSwitch`, e vira instrução do resumo no `PreCompact`. Um JSON que não parseia, várias linhas de JSON ou um campo conhecido com o tipo errado são uma falha.
  - O exit 2 bloqueia os eventos que bloqueiam (`PreToolUse`, `UserPromptSubmit`, `Stop`, `PostToolBatch`, `PreCompact`, `PreModelSwitch`, `ConfigChange` e outros), com o stderr como motivo, ou o `reason` de um JSON que também bloqueia; um `allow` junto não desfaz o bloqueio. Depois da tool, ele mostra o stderr ao modelo; no `SessionStart`, no `SessionEnd`, no `PostCompact` e no `PostModelSwitch`, só à pessoa; no `StopFailure`, no `Notification` e no `InstructionsLoaded`, é ignorado.
  - Outro código com um JSON válido deixa o JSON decidir; sem JSON, é uma falha. Uma falha, como não começar, um sinal ou o fim do prazo, deixa a ação seguir, salvo com `"onFailure": "block"`, em que ela vale como o exit 2 do evento, menos no `Stop` e nos hooks em segundo plano.
  - No `PreToolUse`, o `permissionDecision: "deny"` nega a tool, e o modelo recebe o motivo; `ask` e `defer` também negam, com a nota de que o Trama não pede confirmação; o `updatedInput` troca o input, pelos mesmos campos do `tool_input`; e o `additionalContext` chega ao modelo junto do resultado. No `PostToolUse`, o `updatedToolOutput` troca o resultado. Entre vários hooks, vence `deny`, depois `defer`, `ask` e `allow`, e todos os contextos chegam.
  - No `UserPromptSubmit`, o `decision: "block"`, o exit 2 ou o `continue: false` recusam o envio: nada é gravado, e o `trama run` sai com 3, com o motivo no stderr. O `additionalContext` e o texto puro com exit 0 entram no prompt como lembretes e ficam gravados com ele, então valem também quando a thread é retomada.
  - No `UserPromptExpansion`, o `decision: "block"`, o exit 2 ou o `continue: false` recusam o prompt: nada é gravado, e o `trama run` sai com 3, com o motivo no stderr. O `additionalContext` e o texto puro com exit 0 entram no prompt depois da skill.
  - No `PostToolBatch`, o `decision: "block"`, o exit 2 ou o `continue: false` encerram o turno sem outro request, como `completed`, e o motivo fica nos avisos; o `additionalContext` chega ao modelo antes do request seguinte.
  - No `Stop`, o `decision: "block"` ou o exit 2 continuam o turno: a resposta fica, o motivo vira uma mensagem `user` (`Stop hook feedback:` e o motivo) e o modelo faz mais uma rodada. Um `additionalContext` também continua o turno, como lembrete. Isso vale até `max_stop_hook_continuations` vezes seguidas, contadas desde a última rodada com tools; na seguinte, e num turno que o freio de repetição ou um hook já parou, o turno fecha mesmo assim, com um aviso no stderr. O freio de repetição continua valendo por cima.
  - O `continue: false` pede para o agente parar, com o `stopReason`, e num `Stop` vence o bloqueio de outro hook. Num hook de tool, ele não nega a tool: as tools da rodada terminam, e o turno fecha `completed` sem mandar outro request ao modelo. O `systemMessage` é um aviso à pessoa. O `suppressOutput` não tem efeito, como no Claude Code.
- **Limite:** o `additionalContext`, o `systemMessage` e o texto puro têm até 10.000 caracteres cada. Acima disso, o texto inteiro vai para um arquivo em `<instância>/files/<thread>/`, junto dos outros arquivos da thread, e no lugar dele fica o caminho com os primeiros 2.000 caracteres. No `PreCompact`, o texto é cortado no limite.
- **Avisos:** um bloqueio, um contexto, um `systemMessage`, um pedido de parada, uma reescrita, uma falha, um tipo que não roda ou um pedido de mais trabalho que o Trama não seguiu aparecem no stderr do `trama run` e ficam no transcript, com os valores das credenciais dos providers trocados por `[redacted]` e os segredos do cofre com a redação ligada por `[redacted:NOME]`. O `statusMessage` só aparece no stderr. Uma execução calada não deixa nada.
- **Confiança:** o `trama run` roda os hooks do workspace sem perguntar, como o `claude -p`. O arquivo do workspace é versionado, então um hook nele roda no computador de quem clona o repositório.

## Plugins

Com `claude_code.enabled` ligada, o Trama carrega os plugins que o Claude Code instalou e habilitou, sem instalar nada. Ele lê o `~/.claude/plugins/installed_plugins.json`, que aponta a pasta de cada versão instalada no `cache/`. Uma instalação de projeto ou local só vale no checkout do `projectPath` dela, e, entre as que valem, a local vence a de projeto, que vence a do usuário. Um plugin cuja pasta não existe, ou cujo `.claude-plugin/plugin.json` não é um objeto JSON, fica de fora com um aviso.

- **Habilitado:** o `enabledPlugins` se soma chave a chave, como no Claude Code: para cada id `nome@marketplace`, vale o da primeira fonte que o cita, nesta ordem: o workspace, a instância, o `.claude/settings.local.json`, o `.claude/settings.json` e o `~/.claude/settings.json`. Sem nenhuma, vale o `defaultEnabled` do manifesto, ligado por padrão. O `enabledPlugins` das settings do Trama fica por cima dos arquivos do Claude Code, como a camada de flag dele: um `false` ali desliga o plugin só no Trama, sem mudar o Claude Code.
- **Hooks:** os do `hooks/hooks.json` e os da chave `hooks` do manifesto se somam. A chave aceita o caminho de um arquivo como o `hooks/hooks.json` (começando por `./`, dentro da pasta do plugin), um bloco de eventos sem o envoltório `hooks` ou uma lista dos dois. O `${CLAUDE_PLUGIN_ROOT}` e o `${CLAUDE_PLUGIN_DATA}` são trocados no `command` e nos `args`, e o hook roda com `CLAUDE_PLUGIN_ROOT`, a pasta da versão instalada, e `CLAUDE_PLUGIN_DATA`, `~/.claude/plugins/data/<id>` (o id com tudo fora de letras, dígitos, `_` e `-` trocado por `-`), no ambiente, e com os equivalentes `TRAMA_PLUGIN_ROOT` e `TRAMA_PLUGIN_DATA`. A pasta de dados é criada antes de o plugin rodar hooks. O `disableAllHooks` desliga também os hooks dos plugins. Um arquivo de hooks sem a chave `hooks`, um caminho fora da pasta ou que não existe fica de fora com um aviso, e o resto do plugin vale.
- **Opções:** cada opção do `userConfig` do manifesto chega aos hooks do plugin em `CLAUDE_PLUGIN_OPTION_<CHAVE>`, com a chave em maiúsculas, e o `${user_config.CHAVE}` é trocado nos `args` dos hooks (só na forma exec: na forma shell, ele faz o hook falhar, como no Claude Code) e no corpo das skills e dos commands. O valor é o que a pessoa deu no Claude Code, que ele guarda em `pluginConfigs.<id>.options` do `~/.claude/settings.json`, senão o `default` do manifesto, senão vazio; uma lista vira os itens separados por vírgula. Uma opção `sensitive` fica vazia, com um aviso, porque o Claude Code a guarda no cofre do sistema, que o Trama não lê; no corpo das skills, o marcador dela fica como está.
- **Skills e commands:** entram no catálogo das skills com o nome do plugin na frente, `plugin:nome`, como `/kit:deploy`, e não disputam o nome com as outras skills. O nome do plugin é o `name` do manifesto, ou o nome do id sem o marketplace. As skills vêm da pasta `skills/` e das pastas que a chave `skills` do manifesto acrescenta (um caminho, `.` para a raiz, ou uma lista); um plugin sem nenhuma delas e com `SKILL.md` na raiz é uma skill só, com o nome do plugin. Os commands, o formato antigo, são os `.md` da pasta `commands/`, com o nome do arquivo e o frontmatter sem o `name`; a chave `commands` do manifesto troca a pasta pelos arquivos e pastas que lista, ou por um mapa de nome para `source` (o arquivo) ou `content` (o corpo), com `description` e `argumentHint` opcionais. Num nome repetido dentro do plugin, a skill vence o command. O `${CLAUDE_PLUGIN_ROOT}` e o `${CLAUDE_PLUGIN_DATA}` são trocados no corpo e nos hooks do frontmatter. Os agents do plugin ficam de fora, porque o turno de provider não tem subagente.
- **Servidores MCP:** os do `.mcp.json` do plugin e os da chave `mcpServers` do manifesto se somam aos outros servidores MCP, como `plugin:<plugin>:<servidor>` (veja [Servidores MCP](#servidores-mcp)).
- **Relidos:** os plugins são relidos com as outras fontes: os hooks a cada rodada, e as skills e os commands a cada turno, com o catálogo.
- **`trama plugins list`:** mostra, só para leitura, os plugins que o Claude Code instalou para o checkout do diretório atual, em ordem de id: se estão ligados e onde isso foi decidido (o arquivo do `enabledPlugins`, ou o manifesto), a versão, a pasta e o que cada um traz: quantos hooks, as skills e os commands, os servidores MCP e os agents, que o Trama não carrega. O que ficou de fora sai no stderr. Com `--json`, a lista sai em JSON, com a pasta de dados e as opções. Com `claude_code.enabled` desligada, nada carrega, e o stderr avisa.

## Servidores MCP

Os servidores de `mcp.servers` valem no turno de provider, no formato do `mcpServers` do Claude Code. Um servidor stdio sobe o `command` com os `args` quando o runtime começa a thread, em paralelo com o primeiro request, na raiz do checkout, fora do sandbox e com o ambiente do Trama sem as credenciais dos providers. O processo morre quando o `trama` sai. Um servidor http fala Streamable HTTP com o `url`, primeiro na revisão 2026-07-28 do protocolo e, num servidor antigo, pelo `initialize` da 2025-06-18, com os `headers` em cada request; um bearer vai em `"Authorization": "Bearer <token>"`. Sem `type`, o `command` diz que o servidor é stdio, e o `url`, que é http. O modelo não vê cada tool do servidor: ele acha as tools por `search_mcp_tools`, que espera os servidores que ainda conectam, e chama uma por `invoke_mcp_tool`, com o id `<servidor>__<tool>`. As imagens que um servidor devolve ficam em `files/<thread>` no diretório da instância.

- **SSE e WebSocket:** um servidor `sse` ou `ws` fica de fora, e o `trama run` e o `trama settings check` avisam. O transporte SSE antigo saiu do MCP; troque por `http` quando o servidor também fala Streamable HTTP.
- **OAuth:** um servidor que responde 401 sem um `Authorization` nos `headers` pede OAuth, que o Trama ainda não tem (issue #76). Ele fica indisponível, e o motivo, que o modelo vê na busca, aponta a issue. Um 401 com o `Authorization` declarado quer dizer que o servidor recusou o token.
- **Fontes:** com `claude_code.enabled` ligada, os servidores do Claude Code se somam aos de `mcp.servers`: os do `mcpServers` do `~/.claude.json`, o de usuário, no topo, e o local do checkout, em `projects["<checkout>"]` (do `~/.claude.json` o Trama só lê essas duas chaves), os do `.mcp.json` da raiz do checkout e os dos plugins habilitados. Desligada, só valem os de `mcp.servers`. As fontes são relidas a cada rodada, como as settings.
- **Nome repetido:** vale a entrada inteira da fonte mais próxima, sem mesclar campos, nesta ordem: o workspace, a instância, o local do `~/.claude.json`, o `.mcp.json`, o de usuário do `~/.claude.json` e os plugins, em ordem de id. As settings do Trama ficam na frente, como a camada de flag do Claude Code.
- **Endpoint repetido:** dois servidores com o mesmo endpoint, a mesma URL (sem contar a caixa do esquema e do host, a porta padrão e a barra do fim) ou o mesmo comando com os mesmos `args`, conectam uma vez, com o nome da fonte mais próxima, como na I47. O `trama mcp list` mostra o outro nome, que também vale numa referência `@nome:uri`.
- **Id das tools:** dois servidores cujos nomes dão o mesmo id de tool, como `a.b` e `a_b`, não convivem: vale o da fonte mais próxima, e o outro fica de fora, com um aviso. Uma tool cujo id passa de 128 caracteres fica de fora, como no Claude Code.
- **Servidores do projeto:** o `trama run` confia no checkout, como o `claude -p`: os servidores do `.mcp.json` sobem sem pergunta. O `disabledMcpjsonServers` tira um deles pelo nome, venha dos arquivos do Claude Code (`.claude/settings.local.json`, `.claude/settings.json` e `~/.claude/settings.json`) ou das settings do Trama; a recusa de qualquer um vale. O `enabledMcpjsonServers` dos arquivos do Claude Code, com que ele grava a aprovação, não muda nada no `trama run`: fica para a UI do M6, que vai perguntar ao abrir um workspace, como o Claude Code numa sessão interativa, e gravar as duas listas.
- **Plugins:** um servidor de plugin entra como `plugin:<plugin>:<servidor>`, e as tools dele, como `plugin_<plugin>_<servidor>__<tool>`. O `${CLAUDE_PLUGIN_ROOT}`, o `${CLAUDE_PLUGIN_DATA}` e o `${user_config.CHAVE}` das opções não sensíveis são trocados nos textos da declaração, e um servidor stdio sobe com as variáveis do plugin no ambiente (`CLAUDE_PLUGIN_ROOT`, `CLAUDE_PLUGIN_DATA`, os equivalentes `TRAMA_*` e as opções), por baixo do `env` dele.
- **O que fica de fora:** um arquivo do Claude Code que não é um objeto JSON e um servidor que não vale ou de um transporte que o Trama não fala ficam de fora com um aviso no `trama run`, no `trama mcp list` e no `trama settings check`, e os outros valem.
- **`trama mcp list`:** mostra, só para leitura e sem conectar, os servidores que um turno no diretório atual usaria, da fonte mais próxima para a mais distante: o nome, o transporte, o endereço (a URL, ou o comando com os `args`) e o arquivo de onde vem cada um, com os outros nomes do mesmo endpoint numa linha recuada. O que fica de fora sai no stderr. Com `--json`, a lista leva a fonte e os nomes das variáveis e dos headers, sem os valores.
- **`trama mcp add <nome>`:** grava um servidor em `mcp.servers` das settings da instância, ou nas do workspace com `--workspace`: um http com `--url` e `--header 'Nome: valor'`, ou um stdio com o comando e os argumentos depois de `--` e `--env NOME=valor`. Um nome que já está no arquivo é recusado, e os valores ficam no arquivo como foram dados.
- **`trama mcp remove <nome>`:** tira o servidor de `mcp.servers` das settings da instância, ou das do workspace com `--workspace`. Um servidor que vem do Claude Code ou de um plugin não muda; o erro diz de onde ele vem.
- **`trama mcp test <nome>`:** conecta ao servidor como um turno no diretório atual, mesmo com `mcp.enabled` desligado, e lista no stdout os ids das tools dele. Sai com 1 e o motivo quando ele não conecta, como um servidor que pede OAuth.

Diferente do resto das settings, `mcp.servers.<id>` não se mescla campo a campo: num nome que os dois arquivos declaram, vale inteira a entrada do workspace, como no Claude Code, e nenhum campo da entrada da instância passa para ela. Um `null` no workspace tira o servidor. O `trama run` confia no workspace, como o `claude -p`: os servidores do arquivo do workspace sobem sem pergunta.

## Chaves

Escopo **instância** quer dizer que a chave só vale no arquivo da instância; **instância e workspace**, que vale nos dois, com o workspace na frente. Em `<id>` entra o id do provider, do agente ou do servidor MCP, e em `<nome>`, o nome do header ou da variável.

<!-- A tabela abaixo é conferida contra o settings.schema.json pelos testes do trama-runtime
     (tests/settings_schema.rs). Mude o schema e copie a tabela que o teste mostra. -->
<!-- chaves:início -->
| Chave | Tipo | Padrão | Escopo | Efeito |
|---|---|---|---|---|
| `$schema` | texto | nenhum | instância e workspace | O endereço deste schema, para o editor conferir o arquivo. O Trama não o usa. |
| `agents` | objeto: `<id>` → objeto | — | instância e workspace | Os agentes ACP declarados, pelo id; `<id>/<modelo>` roda o turno no agente. O id não pode ser de um provider, do `claude-agent` nem de uma credencial do Trama, como `typesafe`. O Trama não instala o agente. |
| `agents.<id>` | objeto | — | instância e workspace | Um agente ACP: o comando que o sobe, os argumentos e o ambiente extra. |
| `agents.<id>.args` | lista de texto | `[]` | instância e workspace | Os argumentos do comando, sem o byte NUL. |
| `agents.<id>.command` | texto | nenhum; obrigatório | instância e workspace | O executável do agente: um caminho com `/`, usado como está, ou um nome procurado no PATH com que o agente sobe, o de `env` quando ele o troca, senão o do login shell. |
| `agents.<id>.env` | objeto: `<nome>` → texto | `{}` | instância e workspace | As variáveis que entram por cima do ambiente do login shell, que sobe sem a ANTHROPIC_API_KEY. O nome não tem `=` nem o byte NUL, e o valor não tem o byte NUL. |
| `auto_resume` | bool | `true` | instância e workspace | Num limite de uso com horário de volta, o turno espera em `waiting` e retoma no horário. Desligada, o turno termina `failed` com o horário da volta. |
| `claude_code` | objeto | — | instância e workspace | O que o Trama lê dos arquivos do Claude Code. |
| `claude_code.enabled` | bool | `true` | instância e workspace | Lê as fontes do Claude Code: os hooks e o `disableAllHooks` do `~/.claude/settings.json` e do `.claude/settings.json` e do `.claude/settings.local.json` do checkout, que se somam aos das settings do Trama e são relidos a cada rodada, os servidores MCP do `mcpServers` do `~/.claude.json`, de usuário e local do checkout, e do `.mcp.json` do checkout, e os plugins que o Claude Code instalou e habilitou. Desses arquivos o Trama só lê essas chaves, o `enabledPlugins`, o `disabledMcpjsonServers` e o `pluginConfigs`, sem conferir o resto contra este schema. Desligada, o Trama não lê esses arquivos nem carrega plugin nenhum, e só valem os servidores de `mcp.servers`. |
| `compaction` | objeto | — | instância e workspace | A compactação da thread perto do limite de contexto do modelo. |
| `compaction.jev` | objeto | — | instância e workspace | Os parâmetros do Jev. A seção é conferida mesmo com o método `reference`. |
| `compaction.jev.keep_threshold` | número | `0.5` | instância e workspace | O limiar da resposta `noul` a partir do qual a tool call, ou o resultado dela, fica na thread. |
| `compaction.jev.max_request_tokens` | número | `30000` | instância e workspace | O maior request, em tokens, mandado ao System One. |
| `compaction.jev.max_state_tokens` | número | `25000` | instância e workspace | O maior estado, em tokens, mandado ao System One. |
| `compaction.jev.model` | texto | `"jev-latest"` | instância e workspace | O modelo do System One. |
| `compaction.jev.preserve_recent_messages` | número | `6` | instância e workspace | Quantas mensagens mais novas ficam fixas, fora da decisão do Jev. A primeira mensagem também fica. |
| `compaction.jev.timeout_secs` | número ≥ 0 | `120` | instância e workspace | O prazo da resposta do System One, em segundos; vencido, a compactação segue pelo método `reference`. 0 desliga o prazo. |
| `compaction.jev.truncate_head_chars` | número | `300` | instância e workspace | Quantos caracteres do começo ficam num resultado truncado. |
| `compaction.jev.url` | texto | `"https://api.typesafe.ai/v1/systemone"` | instância e workspace | O endereço do System One. |
| `compaction.method` | `reference` \| `jev` | `"reference"` | instância e workspace | O método da compactação. `reference` usa a compactação nativa na Anthropic e na OpenAI e um resumo nos outros providers. `jev` usa o fast-jev-compaction em todos os providers e cai no `reference` quando o Jev falha, a chave da TypeSafe falta, o estado não cabe ou a redução fica abaixo de 25%. A chave vem de TYPESAFE_API_KEY ou de `trama auth login typesafe`. |
| `disableAllHooks` | bool | `false` | instância e workspace | Desliga todos os hooks, os do Trama e os do Claude Code. Segue a precedência do Claude Code, com as settings do Trama na frente dos arquivos dele: vale o da primeira fonte que o define, na ordem workspace, instância, `.claude/settings.local.json`, `.claude/settings.json` e `~/.claude/settings.json`. Um `false` no workspace vence um `true` da instância, e um `false` do Trama vence um `true` do Claude Code. |
| `disabledMcpjsonServers` | lista de texto | `[]` | instância e workspace | Os servidores do `.mcp.json` do checkout que ficam de fora, pelo nome, como no Claude Code. Os nomes de todos os arquivos se somam, os das settings do Trama e os do `disabledMcpjsonServers` dos arquivos do Claude Code, e a recusa de qualquer um vale. Só tira servidores do `.mcp.json`: um servidor de mesmo nome de outra fonte continua valendo. |
| `enabledPlugins` | objeto: `<id>` → bool | `{}` | instância e workspace | Liga ou desliga, só no Trama, cada plugin que o Claude Code instalou, pelo id `nome@marketplace`. Vale por cima do `enabledPlugins` dos arquivos do Claude Code, como a camada de flag dele: para cada id, vale o da primeira fonte que o cita, na ordem workspace, instância, `.claude/settings.local.json`, `.claude/settings.json` e `~/.claude/settings.json`, e, sem nenhuma, o `defaultEnabled` do manifesto, ligado por padrão. O Trama não instala nada e não muda os arquivos do Claude Code. |
| `hooks` | objeto | — | instância e workspace | Os hooks, no schema do Claude Code e com os nomes dele em camelCase: cada evento leva uma lista de grupos `{matcher, hooks}`, e cada hook do grupo roda quando o matcher casa. Os hooks da instância, os do workspace e os dos arquivos do Claude Code se somam, em vez de uma fonte sobrescrever a outra, e um hook repetido entre elas roda uma vez. Só rodam nos turnos de provider. A seção Hooks de docs/settings.md descreve o contrato. |
| `hooks.ConfigChange` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.CwdChanged` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o cwd da thread é sempre a raiz do checkout. |
| `hooks.DirectoryAdded` | lista de objeto | — | instância e workspace | Aceito e sem disparar: os diretórios do turno são o checkout e os repositórios dele. |
| `hooks.Elicitation` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.ElicitationResult` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.FileChanged` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não vigia os arquivos. |
| `hooks.InstructionsLoaded` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.MessageDisplay` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o `trama run` mostra o texto em pedaços, sem uma mensagem inteira exibida. |
| `hooks.Notification` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.PermissionDenied` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não pede confirmação. |
| `hooks.PermissionRequest` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não pede confirmação. |
| `hooks.PostCompact` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.PostModelSwitch` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.PostToolBatch` | lista de objeto | — | instância e workspace | Uma vez por rodada com tools de um turno de provider, depois que todas terminam e antes do request seguinte, com o `tool_name`, o `tool_input`, o `tool_use_id` e o `tool_response` de cada chamada em `tool_calls`. Um bloqueio encerra o turno sem outro request, e o `additionalContext` chega ao modelo antes do request. |
| `hooks.PostToolUse` | lista de objeto | — | instância e workspace | Depois de cada tool nativa que deu certo, na task da chamada, sem segurar a rodada. Acrescenta contexto ao resultado ou o troca (`updatedToolOutput`). |
| `hooks.PostToolUseFailure` | lista de objeto | — | instância e workspace | Depois de cada tool nativa que falhou ou foi interrompida, na task da chamada. Acrescenta contexto ao resultado. |
| `hooks.PreCompact` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.PreModelSwitch` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.PreToolUse` | lista de objeto | — | instância e workspace | Antes de cada tool nativa de um turno de provider, na task da chamada. O matcher casa o nome da tool como o Claude Code a vê (`Bash`, `Read`, `Edit`, `Grep`, `WebFetch`, `Skill`) ou o nome do Trama das outras. Nega a chamada, reescreve o input ou acrescenta contexto ao resultado. |
| `hooks.SessionEnd` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.SessionStart` | lista de objeto | — | instância e workspace | Aceito; ainda não dispara. |
| `hooks.Setup` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não tem preparação por `--init`. |
| `hooks.Stop` | lista de objeto | — | instância e workspace | Antes de fechar um turno de provider `completed` sem `max_tokens`, com `stop_hook_active` e `last_assistant_message`. Um bloqueio continua o turno com o motivo numa mensagem `user`, e um `additionalContext` também, como lembrete, até `max_stop_hook_continuations` vezes seguidas. Um turno que o freio de repetição ou um hook já parou fecha mesmo com o bloqueio. Um turno cancelado não dispara. |
| `hooks.StopFailure` | lista de objeto | — | instância e workspace | Depois que um turno de provider fecha `failed`, ou `completed` com `max_tokens`, no processo que o fecha, inclusive no que encerra o turno de reserva vencida de outro processo. O matcher casa o `error`: `rate_limit`, `authentication_failed`, `billing_error`, `invalid_request`, `model_not_found`, `server_error`, `max_output_tokens` ou `unknown`. Só observa: o que o hook responde não muda nada. Um turno cancelado não dispara. |
| `hooks.SubagentStart` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o turno de provider não abre subagente. |
| `hooks.SubagentStop` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o turno de provider não abre subagente. |
| `hooks.TaskCompleted` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não tem tool de tarefas. |
| `hooks.TaskCreated` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não tem tool de tarefas. |
| `hooks.TeammateIdle` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama não tem equipes de agentes. |
| `hooks.UserPromptExpansion` | lista de objeto | — | instância e workspace | Antes de expandir o `/nome` de uma skill no começo de um prompt para um provider, depois do `UserPromptSubmit`, no processo que recebe o prompt e antes de gravá-lo. O matcher casa o nome do comando. Recusa o prompt sem gravar nada, com `decision: "block"`, exit 2 ou `continue: false`, e o `trama run` sai com 3; ou acrescenta contexto ao prompt, também com texto puro no stdout. |
| `hooks.UserPromptSubmit` | lista de objeto | — | instância e workspace | No processo que recebe o prompt de um turno de provider, antes de gravá-lo ou de pô-lo na fila: na thread nova, na ociosa, na fila e no `--now`, com o `prompt` em texto. Um bloqueio, ou um `continue: false`, recusa o envio com o motivo, e o `trama run` sai com 3 sem gravar nada. O `additionalContext` e o texto puro com exit 0 ficam gravados com o prompt, e a mensagem que sai da fila não dispara de novo. |
| `hooks.WorktreeCreate` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama ainda não cria checkout por thread. |
| `hooks.WorktreeRemove` | lista de objeto | — | instância e workspace | Aceito e sem disparar: o Trama ainda não cria checkout por thread. |
| `max_stop_hook_continuations` | inteiro ≥ 0 | `8` | instância e workspace | Quantas vezes seguidas um hook `Stop` continua o turno de provider, contadas desde a última rodada com tools. Na seguinte, o turno fecha mesmo com o bloqueio, e o stderr avisa. 0 tira o limite; o freio de repetição continua valendo. |
| `mcp` | objeto | — | instância e workspace | Os servidores MCP do turno de provider. O modelo acha as tools deles por `search_mcp_tools` e as chama por `invoke_mcp_tool`. |
| `mcp.connect_timeout_ms` | inteiro ≥ 0 | `30000` | instância e workspace | Quanto um servidor tem para subir e abrir o protocolo, em milissegundos. Vencido, o servidor fica indisponível. 0 é sem prazo. |
| `mcp.enabled` | bool | `true` | instância e workspace | Liga o MCP. Desligado, nenhum servidor conecta, e o modelo não recebe as tools MCP. |
| `mcp.http_idle_timeout_ms` | inteiro ≥ 0 | `300000` | instância e workspace | Quanto a chamada de uma tool de um servidor http espera sem resposta nem progresso, em milissegundos; cada notificação de progresso recomeça a contagem, e a chamada inteira não tem teto. 0 é sem prazo. |
| `mcp.max_reconnects` | inteiro ≥ 0 | `5` | instância e workspace | Quantas vezes seguidas o Trama tenta reconectar um servidor que caiu depois de conectar, com espera de 1 s, que dobra a cada tentativa. 0 não reconecta. |
| `mcp.request_timeout_ms` | inteiro ≥ 0 | `60000` | instância e workspace | Quanto cada request ao servidor que não é a chamada de uma tool, como a listagem das tools, espera a resposta, em milissegundos. 0 é sem prazo. |
| `mcp.servers` | objeto: `<id>` → objeto | `{}` | instância e workspace | Os servidores MCP, pelo nome. Cada um conecta em paralelo quando o runtime começa a thread, sem segurar o primeiro request, e morre quando o processo do Trama sai. O nome entra no id das tools, `<nome>__<tool>`, e precisa ter uma letra ou um número ASCII. Num nome que o workspace e a instância declaram, vale inteira a entrada do workspace, sem mesclar campos. |
| `mcp.servers.<id>` | objeto | — | instância e workspace | Um servidor MCP, no formato do `mcpServers` do Claude Code: stdio, com o comando que o sobe, os argumentos e o ambiente extra, ou http, com o endereço e os headers. |
| `mcp.servers.<id>.args` | lista de texto | `[]` | instância e workspace | Os argumentos do comando. |
| `mcp.servers.<id>.command` | texto | nenhum; obrigatório no stdio | instância e workspace | O executável do servidor stdio: um caminho, ou um nome procurado no PATH do processo do Trama. |
| `mcp.servers.<id>.env` | objeto: `<nome>` → texto | `{}` | instância e workspace | As variáveis que entram por cima do ambiente do servidor stdio, que é o do Trama sem as credenciais dos providers, com HOME e CLAUDE_PROJECT_DIR, a raiz do checkout. |
| `mcp.servers.<id>.headers` | objeto: `<nome>` → texto | `{}` | instância e workspace | Os headers de cada request ao servidor http, como `Authorization: Bearer <token>`. |
| `mcp.servers.<id>.type` | `stdio` \| `http` \| `streamable-http` \| `sse` \| `ws` | `stdio` com `command`, `http` com `url` | instância e workspace | O transporte do servidor. `stdio` sobe o comando como um processo local, com cwd na raiz do checkout, fora do sandbox e sem as variáveis das credenciais dos providers, e fala MCP pelo stdin e pelo stdout. `http`, ou `streamable-http`, fala Streamable HTTP com o `url`, nas revisões 2026-07-28 e 2025-06-18 do protocolo. Um servidor `sse` ou `ws` fica de fora, com um aviso, porque o Trama não fala esses transportes. |
| `mcp.servers.<id>.url` | texto | nenhum; obrigatório no http | instância e workspace | O endereço do servidor http, como `https://exemplo.com/mcp`. Um servidor que responde 401 sem um `Authorization` nos `headers` pede OAuth, que o Trama ainda não tem (issue #76): ele fica indisponível, e o motivo aponta a issue. |
| `mcp.stdio_idle_timeout_ms` | inteiro ≥ 0 | `1800000` | instância e workspace | Quanto a chamada de uma tool de um servidor stdio espera sem resposta nem progresso, em milissegundos; cada notificação de progresso recomeça a contagem, e a chamada inteira não tem teto. 0 é sem prazo. |
| `model` | texto | o padrão do catálogo do primeiro provider com credencial, ou o da tabela local quando o catálogo falha ou vem vazio; sem nenhum provider com credencial, `anthropic/claude-opus-5-5` | instância e workspace | O modelo das threads novas, `provider/model-id` ou `provider/model-id[effort=LEVEL]`, com LEVEL entre minimal, low, medium, high, xhigh e max. O `--model` do `trama run` passa na frente, e o modelo de uma thread vale para os turnos seguintes dela. |
| `providers` | objeto: `<id>` → objeto | — | instância e workspace | A configuração de cada provider, pelo id. Um id da M3a (anthropic, openai, chatgpt, google, grok, copilot, openrouter, opencode-go, opencode) só troca os endereços dele e recusa `api`, `preset` e `headers`. Qualquer outro id declara um provider custom, que precisa de `preset`, ou de `api` com `base_url`, e é usado como `<id>/<modelo>`. |
| `providers.<id>` | objeto | — | instância e workspace | Um provider: os endereços de um da M3a, ou a API, o preset, o endereço e os headers de um custom. |
| `providers.<id>.api` | `chat_completions` \| `responses` \| `messages` | nenhuma | instância e workspace | A API de um provider custom sem `preset`, que também precisa de `base_url`. Recusada num provider da M3a. |
| `providers.<id>.base_url` | texto | o do provider ou do preset | instância e workspace | O endereço da API do provider. Na Anthropic, a variável ANTHROPIC_BASE_URL passa na frente. |
| `providers.<id>.catalog_url` | texto | o do provider | instância e workspace | O endereço do catálogo de modelos. Vale no openai, no opencode e no opencode-go. |
| `providers.<id>.github_api_url` | texto | https://api.github.com | instância e workspace | O endereço da API do GitHub do login do copilot. |
| `providers.<id>.github_url` | texto | https://github.com | instância e workspace | O endereço web do GitHub do login do copilot. |
| `providers.<id>.headers` | objeto: `<nome>` → texto | `{}` | instância e workspace | Os headers de cada request de um provider custom, pelo nome. Um segredo vai nas credenciais (`trama auth login custom:<id>`), não aqui. Recusados num provider da M3a. |
| `providers.<id>.issuer` | texto | o do provider | instância e workspace | O emissor do login por assinatura. Vale no chatgpt e no grok. |
| `providers.<id>.preset` | `ollama` \| `lm_studio` \| `litellm` \| `deepseek` \| `mistral` \| `zai` \| `xai` \| `baseten` | nenhum | instância e workspace | O preset de um provider custom, com a API e o endereço do serviço. Passa na frente de `api`. Recusado num provider da M3a. |
| `providers.<id>.usage_url` | texto | o do provider | instância e workspace | O endereço do uso do plano. Vale no opencode e no opencode-go. |
| `providers.<id>.websocket_url` | texto | o do provider | instância e workspace | O endereço do WebSocket da Responses API. Vale no openai e no chatgpt. |
| `sandbox` | objeto | — | instância e workspace | O sandbox da tool `terminal`. |
| `sandbox.enabled` | bool | `false` | instância e workspace | Roda cada comando da tool `terminal` no sandbox do macOS: o comando lê tudo e usa a rede, mas só escreve no checkout, na pasta temporária e nos caches de pacote, e a config, os hooks e os attributes do git ficam só leitura. Onde não há sandbox, o terminal recusa rodar. O `--sandbox` do `trama run` liga o sandbox no processo. |
| `secrets` | objeto: `<NOME>` → objeto | — | instância | As opções de cada segredo do cofre, pelo nome, com letras, dígitos e `_`, começando por letra ou `_`. O valor, ou a referência `op://cofre/item/campo` do 1Password, fica só no cofre cifrado da instância (`trama secret set NOME`), nunca aqui. Um segredo declarado aqui sem valor no cofre fica pendente no `trama secret list`. |
| `secrets.<NOME>` | objeto | — | instância | Um segredo do cofre: a descrição, a redação e os workspaces liberados. |
| `secrets.<NOME>.description` | texto | nenhuma | instância | Para que serve o segredo, para a pessoa e o agente lerem. O `trama secret list` a mostra. |
| `secrets.<NOME>.redact` | bool | `true` | instância | Troca o valor por `[redacted:NOME]` no conteúdo da thread, que fica gravado e que o modelo lê, e nos avisos de hook. Um valor com menos de 8 caracteres não é redigido, para não trocar palavras comuns da thread. |
| `secrets.<NOME>.workspaces` | lista de texto | `[]` | instância | Os workspaces para os quais o segredo está liberado, pelo id ou pela raiz, em caminho absoluto ou começando por `~/`. Nas fontes de um workspace e do projeto, só um segredo liberado para ele expande. |
| `skills` | objeto | — | instância e workspace | As skills que o modelo vê no prompt de sistema e carrega pela tool `skill`, e que a pessoa invoca com `/nome args` no começo do prompt, com os argumentos no lugar de `$ARGUMENTS`, `$ARGUMENTS[N]`, `$N` e dos nomes de `arguments`. |
| `skills.directories` | lista de texto | `["~/.agents/skills","~/.claude/skills",".trama/skills",".agents/skills",".claude/skills"]` | instância e workspace | As pastas de skills. Uma com caminho absoluto ou começada por `~` é pessoal; uma relativa é do projeto, procurada na raiz do checkout e na de cada repositório dele. Cada pasta com `SKILL.md` dentro delas, em qualquer profundidade, é uma skill, e a busca não desce além dela. Num nome repetido, a skill do projeto vence a pessoal, e dentro de cada nível vale a ordem da lista. A mesma pasta real achada por dois caminhos conta uma vez. A busca segue symlinks, mas do projeto só entra a skill cujo arquivo real fica dentro da raiz onde foi achada. A lista é lida de novo a cada turno. |
| `skills.listing_budget` | número ≥ 0 | `0.01` | instância e workspace | A fração da janela de contexto do modelo que a listagem das skills ocupa no prompt de sistema, contando 4 caracteres por token, ou 200 mil tokens quando o catálogo do provider não informa a janela. Acima dela, saem as descrições das skills menos invocadas em todas as threads, e os nomes ficam todos. |
| `terminal` | objeto | — | instância e workspace | A tool `terminal`. |
| `terminal.max_timeout_ms` | inteiro ≥ 0 | `0` | instância e workspace | O maior tempo de cada comando da tool `terminal`, em milissegundos; o `timeout_ms` da chamada só encurta esse limite. 0 é sem limite. |
<!-- chaves:fim -->

## Exemplo

Um arquivo da instância:

```json
{
  "$schema": "https://raw.githubusercontent.com/FelipeOFF/trama/main/settings.schema.json",
  "model": "anthropic/claude-opus-5-5[effort=high]",
  "terminal": { "max_timeout_ms": 600000 },
  "sandbox": { "enabled": true },
  "compaction": { "method": "jev", "jev": { "preserve_recent_messages": 8 } },
  "providers": {
    "ollama-local": { "preset": "ollama" },
    "gateway": { "api": "chat_completions", "base_url": "https://llm.example.com/v1" }
  },
  "agents": {
    "antigravity": { "command": "agy", "args": ["acp"] }
  }
}
```

Um arquivo do workspace que fixa o modelo do projeto e desliga o sandbox que a instância liga:

```json
{
  "model": "openai/gpt-5.6-sol",
  "sandbox": { "enabled": null }
}
```
