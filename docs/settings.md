# Settings

As settings do Trama ficam em dois arquivos JSON (H31, H44):

- **instância**: `~/.trama/settings.json`, ou `$TRAMA_HOME/settings.json` quando `TRAMA_HOME` troca o diretório da instância. Vale para todos os workspaces.
- **workspace**: `<workspace>/.trama/settings.json`, na raiz do workspace. Sobrescreve o arquivo da instância chave por chave e é versionado junto com o `.trama/`, então vai para o time: nada pessoal nem secreto entra nele.

O arquivo do workspace sobrescreve o da instância assim: dois objetos se mesclam chave por chave, e qualquer outro valor substitui o de baixo. `null` apaga a chave, inclusive dentro de um objeto, e a setting volta ao padrão. As flags do CLI, como o `--model` e o `--sandbox` do `trama run`, passam na frente dos dois arquivos, mas só no turno que o próprio processo executa: o prompt que entra na fila de uma thread com turno aberto é lido pelo turno do outro processo, no modelo e com as settings dele.

Os segredos nunca entram nas settings. As chaves de API e os logins ficam nas credenciais cifradas da instância (`trama auth login <provider>`), e as variáveis de ambiente do provider passam na frente delas.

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
- no arquivo do workspace, uma chave que só vale na instância (H46). Nenhuma chave de hoje é só da instância; as de aparência, atalhos e notificações, que vêm nos marcos seguintes, serão;
- num provider da M3a, como `providers.anthropic`, a `api`, o `preset` ou os `headers`, que só valem num provider custom (H49).

O comando sai com 2 e diz a chave e o arquivo. Uma chave que não existe aparece no objeto que não a tem, como em:

```text
erro: a setting `sandbox` em /home/ana/.trama/settings.json não vale: a chave `enable` não existe; as que valem são `enabled`
```

O schema confere cada arquivo sozinho. O que depende dos dois arquivos mesclados fica com quem lê a chave, quando ela é usada: o `command` obrigatório de um agente declarado, o `preset` ou a `api` com `base_url` de um provider custom e o formato do `model`.

`trama settings check` confere sem rodar turno os arquivos da instância e do workspace do diretório atual. Ele confere cada arquivo contra o schema e, se os dois passam, as settings mescladas como um turno as leria: o modelo, cada provider e cada agente declarado. Sai com 0 quando tudo vale e com 2 apontando cada problema no stderr. Fora de um workspace, confere só o arquivo da instância.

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
- `agents.<id>`: no próximo turno do agente, que sobe de novo; o turno em andamento termina no processo antigo.
- `mcp.*`: na próxima rodada: um servidor novo ou com a declaração mudada conecta, um que saiu da lista cai, e os tempos valem nas chamadas seguintes.

Quem executa o turno também vê a mudança que chega com uma mensagem na fila. Um arquivo que muda para uma versão que não vale (JSON quebrado, chave desconhecida, valor fora do schema ou chave só da instância no workspace) não derruba o turno: o processo segue com a última versão válida dele e avisa uma vez no stderr, com a chave e o arquivo. Um valor que o turno não consegue usar, como um provider custom sem `api`, mantém o que valia, também com aviso. Sem versão válida anterior, o comando sai com 2.

## Servidores MCP

Os servidores de `mcp.servers` valem no turno de provider. Um servidor stdio sobe o `command` com os `args` quando o runtime começa a thread, em paralelo com o primeiro request, na raiz do checkout, fora do sandbox e com o ambiente do Trama sem as credenciais dos providers. O processo morre quando o `trama` sai. O modelo não vê cada tool do servidor: ele acha as tools por `search_mcp_tools`, que espera os servidores que ainda conectam, e chama uma por `invoke_mcp_tool`, com o id `<servidor>__<tool>`. As imagens que um servidor devolve ficam em `files/<thread>` no diretório da instância.

Como o resto das settings, `mcp.servers.<id>` no arquivo do workspace se mescla campo a campo com o mesmo id da instância, e `null` tira o servidor. O `trama run` confia no workspace, como o `claude -p`: os servidores do arquivo do workspace sobem sem pergunta.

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
| `mcp` | objeto | — | instância e workspace | Os servidores MCP do turno de provider. O modelo acha as tools deles por `search_mcp_tools` e as chama por `invoke_mcp_tool`. |
| `mcp.connect_timeout_ms` | inteiro ≥ 0 | `30000` | instância e workspace | Quanto um servidor tem para subir e abrir o protocolo, em milissegundos. Vencido, o servidor fica indisponível. 0 é sem prazo. |
| `mcp.enabled` | bool | `true` | instância e workspace | Liga o MCP. Desligado, nenhum servidor conecta, e o modelo não recebe as tools MCP. |
| `mcp.max_reconnects` | inteiro ≥ 0 | `5` | instância e workspace | Quantas vezes seguidas o Trama tenta reconectar um servidor que caiu depois de conectar, com espera de 1 s, que dobra a cada tentativa. 0 não reconecta. |
| `mcp.request_timeout_ms` | inteiro ≥ 0 | `60000` | instância e workspace | Quanto cada request ao servidor que não é a chamada de uma tool, como a listagem das tools, espera a resposta, em milissegundos. 0 é sem prazo. |
| `mcp.servers` | objeto: `<id>` → objeto | `{}` | instância e workspace | Os servidores MCP, pelo nome. Cada um conecta em paralelo quando o runtime começa a thread, sem segurar o primeiro request, e morre quando o processo do Trama sai. O nome entra no id das tools, `<nome>__<tool>`, e precisa ter uma letra ou um número ASCII. |
| `mcp.servers.<id>` | objeto | — | instância e workspace | Um servidor MCP stdio: o comando que o sobe, os argumentos e o ambiente extra. |
| `mcp.servers.<id>.args` | lista de texto | `[]` | instância e workspace | Os argumentos do comando. |
| `mcp.servers.<id>.command` | texto | nenhum; obrigatório | instância e workspace | O executável do servidor: um caminho, ou um nome procurado no PATH do processo do Trama. |
| `mcp.servers.<id>.env` | objeto: `<nome>` → texto | `{}` | instância e workspace | As variáveis que entram por cima do ambiente do servidor, que é o do Trama sem as credenciais dos providers, com HOME e CLAUDE_PROJECT_DIR, a raiz do checkout. |
| `mcp.servers.<id>.type` | `stdio` | `"stdio"` | instância e workspace | O transporte do servidor. `stdio` sobe o comando como um processo local, com cwd na raiz do checkout, fora do sandbox e sem as variáveis das credenciais dos providers, e fala MCP pelo stdin e pelo stdout. |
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
