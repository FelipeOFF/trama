# M4b — Cofre de segredos ("vault") no app de referência

Data: 2026-11-20

Escopo: confirmar se a referência tem um cofre de segredos nomeados, separado das credenciais de provider e das settings cifradas, e como um segredo chega a MCP, runners, terminal e hooks. Pedido do grill do M4b: guardar ali o bearer e os headers dos servidores MCP e, por tabela, os de hooks `http` e de ambientes remotos. Só referência de comportamento (ADR 0001): descrevo com minhas palavras e cito evidência, sem transcrever código.

Esta nota aprofunda e não repete:

- `m3-reference-auth-transports.md` §1a e §1b: o documento de settings cifrado com `settings-key-v1` no keychain, o `SecretString` e o `redaction::global_secrets`;
- `remote-envs-reference.md` §3: o `native.runners.env` cifrado e sincronizado, e quem o lê no Cloud Runner;
- `m4-reference-tools-deep.md` (seção de segredos): o `redaction::SecretSet`, o `checkout_secrets` e os padrões conhecidos;
- `m4b-mcp.md` §1.1, §1.5 e §1.7: o relay MCP pela nuvem, o resultado com imagem, os modos de autenticação e os headers;
- `settings-reference.md` §2.6 (as linhas de `native.custom_providers[i].headers[]`) e §2.13 (MCP).

Decisões do Trama que esta nota toca: F19 (`docs/grill/m3-grill-with-docs.md`, credenciais cifradas com a chave no keychain, sem sync), R08 e R17/R21 (`docs/grill/remote-envs-grill-with-docs.md`, segredo do ambiente nas credenciais cifradas, `trama auth login env:<nome>`).

Convenções:

- **[F]** é fato visto no decompilado, nas strings ou no grafo. **[I]** é inferência, com o grau quando importa.
- Os arquivos citados ficam em `~/Projects/delta/decompiled/`, no formato `arquivo:linha`. No corpus os crates aparecem como `trama_*`; no binário, como `delta_*`.
- `str@0x…` é o offset da linha no `strings -t x` do `delta-app`, a mesma convenção das notas anteriores. Quando a frase citada fica no meio de um bloco longo, o offset é o do começo do bloco.
- Busca: o `jg` devolveu "0 relevant files" na raiz (discovery incompleta, limite de requests) e de novo, reformulado, em `_trama_settings_ui`. O resto saiu do dump de strings, de `grep` com saída integral, do índice FTS e das arestas do grafo de chamadas, sempre por igualdade exata. Não rodei o app nem o CLI. Não li keychain, `~/.trama` nem `~/.delta`.

---

## Resumo

- **A referência não tem cofre de segredos nomeados.** Não há página "Secrets" ou "Vault", nem comando `delta secret`, nem sintaxe de referência a segredo (`${secret:…}`, `{{…}}`, seletor). Em todo o binário, a palavra "vault" aparece uma vez só: o `.vault-token` do HashiCorp Vault, na lista de arquivos de credencial de outras ferramentas que a redação lê para mascarar. [F]
- **Cada segredo mora inline no campo de quem o usa.** São cinco lugares, cada um com sua cifra e seu escopo:
  - `native.runners.env`, as variáveis dos Cloud Runners;
  - a chave de API de cada provider;
  - a chave e os valores de header dos providers custom;
  - o bearer e os headers de cada servidor MCP, que vão para a nuvem;
  - a sessão da conta, no keychain.
- **O mais perto de um cofre é a página "Environment Variables"** (`native.runners.env`). Ela tem nome e valor, importa de `.env`, nunca mostra o valor de novo e tem um "Redact in Threads" por variável. A busca das settings acha essa página pela palavra "secret". Mas ela só serve aos Cloud Runners, e nada mais aponta para ela.
- **A redação junta os segredos das settings num conjunto global.** Entram o `runners.env`, as chaves de provider e os valores de header custom. Esse conjunto (`SecretSet`) mascara o transcript, o terminal e as saídas de tool. No transcript, a ocorrência é guardada como trecho mais id do valor, e o valor não vai junto. O bearer e os headers do MCP ficam fora, porque o aparelho não os guarda depois de configurar o servidor.
- **O MCP não se liga a cofre nenhum.** O bearer e os headers sobem para a conta na nuvem ao configurar o servidor. A nuvem os usa no relay, e o app não os lê de volta. A imagem de um resultado MCP é gravada na thread como imagem dela. "MCP image was not persisted" é uma checagem interna: acusa um bloco de imagem que ficou sem a imagem gravada correspondente.

---

## 1. Existe um cofre distinto?

**Não.** [F] O que existe:

| Onde | O que guarda | Escopo | Cifra e lugar | Evidência |
|---|---|---|---|---|
| `native.runners.env` | variáveis `NOME=valor` para Cloud Runners | pessoa (conta), em todos os aparelhos | dentro do documento de settings da conta; valor `SecretString` | `str@0xa496380`, `str@0x958dcdc` |
| `native.model_providers.<id>.api_key` | chave de API de provider embutido | pessoa (conta) | idem | `str@0xa496380` ("API keys are redacted on reads") |
| `native.custom_providers[i].api_key` e `.headers[].value` | chave e headers de provider custom | pessoa (conta) | idem; a tela diz "Stored in the system keychain" para a chave | `str@0x91dc37e`, `str@0xa4995e7` |
| servidor MCP (nuvem) | bearer, headers, client secret do OAuth | conta, no servidor da referência | "Stored encrypted in your Delta account.", "Header values are stored encrypted." | `str@0x998812d` |
| keychain | sessão da conta e a chave `settings-key-v1` | aparelho | Keychain do macOS | `str@0x9fd3fd3`, `str@0x9fc751a`; m3 §1a e §1b |

Detalhes:

- **Nome e UI.** [F] Não há tipo, rota nem página chamada "secret", "vault" ou "credential store" além do keychain da sessão. Procurei `secret:`, `${secret`, `{{secret`, `secret_ref`, `SecretRef`, `secret_name`, `secret_id`, `SecretStore`, `secret store` e `Secrets` no dump: zero ocorrências. A única ocorrência de "vault" é `.vault-token` / "Vault token", na lista de `global_secrets` (`str@0xb3ac08f`).
- **A página que faz as vezes de cofre.** [F] `runner_settings::RunnerEnvironmentSettingsPage`, com título "Environment Variables". As palavras de busca da página incluem `env`, `secret` e `runner` (`str@0xa496380`; também `str@0x9d32bb8`, "variables env secret token"). Os textos da tela:
  - "Add Environment Variable"; "Adding a name that already exists replaces its value. Stored values cannot be viewed after saving."; os campos `runner-environment-name` e `runner-environment-value`; a caixa "Redact in Threads" (`str@0x958bae8`);
  - "No environment variables are configured."; "Import Variables from File"; "Pull variables from a .env file into encrypted user settings. Values are never shown again. Cloud Runners read these settings. Older Cloud-managed variables are not imported, listed, or used." (`str@0x958dcdc`).
- **CLI.** [F] Não há `delta secret` nem `delta env`. O CLI tem `auth`, `org`, `mcp search`, `integration`, `runner serve`, `thread`, `worktree`, `note`, `blame`, `update`, `open` e `db` (`~/Projects/delta/cli-help.txt:7-18`). O caminho programático é a tool `delta_settings` do agente (§4).
- **Escopo.** [F] "encrypted user settings": é por pessoa, no documento da conta. Não achei variável por workspace, por organização ou por repositório. [I média] "Older Cloud-managed variables" sugere que antes houve um cadastro de variáveis na nuvem, por runner ou por conta, e que ele foi trocado pelas settings cifradas. O binário não lê mais esse cadastro.
- **Cifra.** [F] O documento de settings tem a chave `settings-key-v1` no keychain (`ReadSettingsKey`, `CreateSettingsKey` e `ReadExistingSettingsKey`, em `str@0x9fc751a`; "the settings encryption key version is unsupported", "settings cache was unreadable; restored settings from cloud", em `str@0x9fd3fd3`). A chave protege o cache local (`trama_settings::encrypted_cache::{CachedSettingsDocument, BootSettings, StoredSettings}`, `_trama_settings/encrypted_cache/`). A AEAD vem do `aws-lc` (`~/Projects/delta/rust-crates-all.txt`); o algoritmo exato eu não fechei.
  - [I média] A cópia na nuvem precisa ser legível pelo Cloud Runner ("Cloud Runners read these settings"). Então ela é cifrada em repouso no servidor, mas não ponta a ponta contra ele. Isso corrige a leitura "cifrado ponta a ponta" de `settings-reference.md` §1.1. Não segui o lado do servidor.
- **`SecretString`.** [F] "A settings secret whose debug representation never reveals its value." (`str@0xa909818`).

## 2. Como um segredo é referenciado de outro lugar

**Não é.** [F] Nenhum consumidor aponta para um segredo por nome: cada um guarda o próprio valor.

- **Runner.** O nome da variável é o nome no ambiente do processo. Não há indireção (`str@0x958dcdc`).
- **Provider custom.** O valor do header aceita um só marcador, `{thread_id}`, trocado pelo id da thread: "Use {thread_id} in a header value to identify the requesting thread." (`str@0x91d94dc`). Não há `${VAR}` nem referência a segredo.
  - [F] "Paste API key from environment variable" (`paste-environment-api-key`, mesmo bloco). [I alta] A tela copia o valor da variável para o campo no momento da configuração; não guarda uma referência viva.
- **Tool `delta_settings`, `import`.** [F] Copia um valor de `from_file` (arquivo absoluto, `~/` ou relativo ao worktree) ou de `from_env` (variável do processo local da referência) para um caminho das settings, sem mostrar o valor. É uma cópia no momento do import, não uma referência (`str@0xa0b5b72`, `str@0xa0b6dc2`-`0xa0b708c`, `str@0x95b93df`).
- **MCP.** O bearer e os headers ficam no registro do servidor na nuvem (§5). Não há seletor de segredo na tela; os campos são de texto: "Bearer token (without the Bearer prefix)", "Header name", "Header value" (`str@0x998812d`, `str@0x99886a4`).
- **Hooks.** A referência não tem motor de hooks próprio (`m4b-reference-hooks.md` §1 e §3). Nada a resolver ali.
- **Prompts e terminal local.** [F por ausência] Não achei interpolação de segredo em prompt nem injeção do `runners.env` no terminal local. O ambiente do terminal local vem do shell e do `direnv` (`tools::direnv::*`, `symbols/tools-api.txt:103-106`).
- **Falso positivo.** [F] A `redaction::global_secrets` entende `${VAR}` e `$VAR` (`str@0xb3ab188`, "a variable reference captures its name"). [I alta] Isso serve para resolver referências dentro dos arquivos de config de outras ferramentas, como o `mcpServers.env` do Claude ou do Continue (as structs `McpConfig`, `McpServer` e `ContinueMcpServer` em `__redaction/global_secrets/`), e mascarar os valores resolvidos. Não é sintaxe da referência.

## 3. Como o segredo chega ao processo e como é mascarado

**Entrega.**

- [F] `runners.env`: "Cloud Runners read these settings." Como chega ao sandbox está em `remote-envs-reference.md` §3, com certeza média, e não aprofundei.
- [F] Header custom: vai no request ao provider, com `{thread_id}` substituído (`str@0x91d94dc`; "custom provider header values were validated", `str@0xa03ff18`).
- [I alta] Bearer MCP: quem põe o `Authorization` é a nuvem, no relay (`m4b-mcp.md` §1.1). O app manda o JSON-RPC por `CloudSession::proxy_mcp_request` sem o token.

**Conjunto de redação vindo das settings.** [F] `trama_app::app::refresh_environment_redactions` (`_misc/refresh_environment_redactions_001f0914.c`) faz quatro coisas:

1. Monta um `Vec<SecretValue>` a partir de quatro fontes encadeadas (`:159-160`):
   - um `BTreeMap<String, SecretString>`, que é o `runners.env` [I alta: é a única mapa nome→segredo e dá nome à função];
   - a `api_key` de cada `ModelProviderSettings`;
   - a `api_key` e os `CustomProviderHeader` de cada `CustomProviderSettings`;
   - uma fonte vazia.
2. Ordena e tira as duplicatas (`:163-183`).
3. Funde no global `redaction::Redactions` com `SecretSet::merged_with` (`:187-192`).
4. Entrega o conjunto ao `BackgroundTerminalOutputStore::set_secret_set`, para a saída dos terminais em segundo plano (`:338-370`).

Quem chama (grafo, arestas `CALLS`):

- `AppState::new` (`_misc/new_001e168c.c`), que também chama `load_global_secret_values`;
- `RunnerEnvironmentSettingsPage::save` (`_misc/save_0042cf5c.c:173`);
- o import de arquivo da página (`_misc/_closure_0__003814d0.c`);
- o botão de remover (`_misc/_closure_0__00393f04.c`);
- `settings_tool::execute` e `execute_or_import` (`_misc/execute_005dfc5c.c`, `_misc/execute_or_import_005def14.c`).

O bearer e os headers do MCP não estão entre as fontes. [F]

**As outras fontes do mesmo `SecretSet`** estão em `m4-reference-tools-deep.md`: os arquivos de credencial globais, o `checkout_secrets` e os padrões conhecidos com `(?P<secret>…)` em `str@0xb3ade92`. Acrescento:

- [F] O watcher do checkout lê também `mise/config.toml`, `.mise/config.toml`, `.config/mise.toml` e `.config/mise/config.toml` (`str@0xb3afcc8`-`0xb3afd3d`).
- [F] `redaction::is_secret_name` passa o nome para snake_case e testa cada palavra contra `key`, `keys`, `auth`, `token`, `tokens`, `secret`, `secrets`, `passwd`, `password`, `access`, `private`, `credential`, `credentials` e `authorization` (`_misc/is_secret_name_072191ec.c:31-107`). [I média] É a heurística para decidir quais variáveis de um `.env` ou de uma config são segredo. O grafo não mostra quem a chama; deve estar inline.

**"Redact in Threads".** [F]

- Ao salvar uma variável nova, a página valida nome e valor (`trama_settings::validate_runner_environment_variable`, `save_0042cf5c.c:88-98`). As regras: o nome começa por letra ou `_` e só tem letras, dígitos e `_`; o valor não tem NUL (`str@0xa90916a`).
- Depois grava nas settings (`:162-171`), atualiza o conjunto (`:173`) e aplica a caixa ao valor: `SecretSet::redact` se marcada, `SecretSet::unredact` se não (`:174-181`).
- Cada linha já salva tem um botão que alterna o estado, consultando `SecretSet::is_unredacted_value` (`_misc/_closure_0__00393f90.c:97-104`; os ids `redact-environment-<nome>` e `remove-environment-<nome>` em `_misc/render_variable_0042b164.c`).
- O estado "não redigir" é desta máquina:
  - ele fica na lista `unredacted_values` do estado do workspace (`StoredUnredactedValue`, `str@0x9fc95ad`, `str@0x9fc9ff1`; "field id 51", `str@0xb665ee9`);
  - o workspace observa o `Redactions` global (`_redaction/Redactions__trama_app_b53028327637f4cc_/workspace/Workspace_/new/_closure_7___02464074.c`);
  - o erro de carga é "could not restore unredacted values" (`str@0xb688218`).

**No transcript.** [F]

- Uma ocorrência redigida é um `redaction::RedactionStub` com três campos: `range` (`start` e `end` como `BufferAnchorStub`), `value_id` e `value_offset`. O texto do segredo não vai no stub (`_redaction/RedactionStub__redaction_2231a22165d53176_/…/versioned_schema/_closure_0___0724063c.c:187-194`, `:315-326`, `:494`, `:507`).
- As ocorrências ficam num `MapStub<RedactionOccurrenceIdStub, RedactionStub>` da thread (`str@0xb38f236`), que é replicado com ela.
- Na tela, o trecho aparece como `********`, com a ação "Unredact" (`str@0xa4a8f47`). O aviso: "Stop redacting this value on this computer. The text will be visible to collaborators and models. This cannot be undone." (`str@0xa4a96a7`). Quem aplica é `Thread::unredact_values`, chamado também por `repair_shared_transcript_on_load` (grafo); o erro é "could not restore the unredacted value in this thread" (`str@0xb6b096c`).
- [I alta] Enquanto um trecho está redigido, o modelo e os colaboradores não veem o valor; é o que o aviso diz. Não achei o texto que substitui o valor no request ao modelo.

**Leitura pelo agente.** [F]

- `settings_tool::redact_custom_provider_secrets` troca a `api_key` e cada `headers[].value` por `[REDACTED]` antes de devolver (`_misc/redact_custom_provider_secrets_005df9ac.c:31-65`).
- `settings_tool::contains_redaction_marker` reconhece o literal `[REDACTED]` num valor (`_misc/contains_redaction_marker_005df894.c:19-23`) e é chamado por `AgentSettings::write_projection`. [I alta] É para não gravar o marcador por cima do segredo guardado.
- A doc da tool diz que `/runners/env` e `/model_providers` voltam redigidos, assim como as chaves e os headers dos providers custom. Ela avisa que outras settings legíveis podem revelar um valor importado num `get` posterior, e manda nunca usar terminal, `read_file` nem edição direta do arquivo para chegar às settings (`str@0xa0b6f47`-`0xa0b708c`). A tool fica fora de perfis só leitura, da web e dos Cloud Runners (`str@0xa0b7152`).

**ACP.** [F] O log de conexão do ACP troca os valores de `headers` e `env` dos `mcpServers` do `session/new` por `[REDACTED]` (`str@0xa0e0dd8`). As permissões ACP passam pelo `redaction::secret_set` (`m3b-reference-acp.md`, linha 162).

## 4. Ciclo de vida

| Ação | `runners.env` | Provider (chave, header) | MCP (bearer, headers) |
|---|---|---|---|
| Criar | "Add Environment Variable" com nome, valor e "Redact in Threads"; "Import Variables from File" (`.env`); tool `delta_settings` com `set` ou `import` (`from_file` lê todas as atribuições do `.env`; `from_env` importa uma variável para um caminho de string) | campo na tela; `set` na tool; "Paste API key from environment variable" | formulário do servidor: modo "Bearer token" ou "Additional Headers" |
| Trocar | adicionar de novo com o mesmo nome substitui o valor (`str@0x958bae8`) | `set` explícito: "Redacted on reads; set a key explicitly…" e "…set a value explicitly to replace it." (`str@0xa4995e7`) | o bearer não se troca: "Remove and re-add this server with a new bearer token to reconnect." (`str@0x9988d82`) |
| Apagar | "Remove" por linha, que atualiza o conjunto de redação; `unset` na tool | `unset` | "Remove Server" (`str@0x99886a4`) |
| Listar sem revelar | a página mostra só os nomes; "Stored values cannot be viewed after saving"; o `get` volta redigido | `[REDACTED]` no `get` | a tela mostra estado e nomes, nunca o valor [I alta]; a resposta `McpServerMetadata` tem 5 campos (`str@0x9fce550`), com os estados `authorization_required`, `connected` e `reauthorization_required` (`str@0x9fcc4b4`) |
| Sincronizar | vai com o documento de settings da conta para todos os aparelhos; o estado "não redigir" fica por máquina | idem | fica na nuvem; vale em qualquer aparelho logado |
| Rotação ou validade | não existe [F por ausência] | não existe | não existe; OAuth tem reautorização |

[F] Os campos que o configurar do MCP manda à nuvem: `server` (`url`, `display_name`), `authentication`, `headers`, `oauth` (`client_id`, `client_secret`), `bearer`, `loopback_port`, `state` e `code` (`str@0x9fcc562`, `0x9fcc575`, `0x9fcc57c`). [I média] O agrupamento exato desses campos em structs não decodifiquei.

## 5. MCP: bearer, headers e a imagem persistida

**Bearer e headers.** [F]

- A tela grava o bearer ("Bearer token (without the Bearer prefix)") e os headers ("Header values are stored encrypted.") e diz "Stored encrypted in your Delta account." (`str@0x998812d`).
- Os nomes de header são únicos sem contar maiúsculas: "Enter a name for each MCP header." e "MCP header names must be unique, ignoring case." (`str@0x99886a4`).
- O modo de autenticação é um `McpAuthenticationMode` com Automatic Detection, OAuth, Bearer token e nenhum (`str@0x9988eac`, `str@0x997f04c`).
- Nada disso passa pelo documento de settings nem pelo `refresh_environment_redactions` (§3).
- [I alta] Depois de configurado, o segredo fica só na nuvem, que o usa no relay (`m4b-mcp.md` §1.1). Por isso o app não precisa redigi-lo: ele não o tem.

**A imagem de um resultado MCP.** [F] O fluxo, no `DiscoveryTool::run_any`:

1. `trama_runner::mcp::ingest_mcp_images` decodifica o base64 de cada bloco `image`. Ele recusa mais de 16 imagens ou mais de 32 MiB preparados, e os erros são "MCP result contains more than … images" e "MCP result images exceed the byte…" (`_misc/_closure_0__02ee33fc.c:895-1067`, já em `m4b-mcp.md` §1.5).
2. Depois prepara cada imagem num `tools::thread_image::PreparedThreadImage`, numa task de fundo.
3. Cada `PreparedThreadImage::persist` grava a imagem na thread, por `Thread::add_image` ou `ToolEnvironment::add_thread_image_with_display_source` (`_misc/persist_0428ee54.c:66`, `:111`). O resultado é o id da imagem, um `Arc<str>` (`…/ingest_mcp_images/_closure_0_/_closure_3___…Arc_str___02ddf5e8.c:52`). Falha quando a timeline é só leitura (`ViewOnlyTimelineError`, `persist_0428ee54.c:69`) e quando não há thread corrente: "no current thread is available to store the image in" (`_misc/add_thread_image_041e94c8.c`).
4. Na formatação do resultado (`_misc/_closure_5__02ee64c8.c:352-394`), cada bloco `image` consome o próximo id da lista de gravadas e vira `![MCP image](<id>)` (`str@0xb67cd50`). Se a lista acabou antes dos blocos, o resultado falha com "MCP image was not persisted" (`:356-360`). Blocos `text` passam; os outros tipos viram JSON formatado e cercado por `fenced_mcp_content`.
5. As imagens da thread usam o esquema `delta-img://` (`str@0xa51d6c1`, `str@0xb385f16`). Para um modelo sem visão, o texto é "[Tool responded with an image, but this model doesn't support images]" (`str@0xb385f16`).

[I média] O texto do resultado entra no `redact_secrets_from` das saídas de tool (`m4-reference-tools-deep.md`). A imagem não passa por redação nenhuma.

---

## Leitura para o grill do M4b

- **O que a pessoa chamou de "vault" é provavelmente a página "Environment Variables".** [I média] É a única tela que se acha pela palavra "secret" e se comporta como cofre: nome e valor, valor nunca mais visível, import de `.env`, "Redact in Threads". Mas é uma lista plana para os Cloud Runners, sem referência por nome a partir de outros lugares.
- **Um cofre nomeado no Trama seria divergência da referência, não cópia.** A referência resolve o MCP com o segredo na nuvem. O Trama não tem nuvem, então o bearer e os headers precisam morar localmente. Há dois caminhos:
  - **(a) Campo inline, como a referência.** Cada servidor MCP, hook `http` ou ambiente guarda o próprio valor cifrado.
  - **(b) Cofre com nomes.** Um segredo com nome nas credenciais cifradas (F19), referenciado pelas settings. O R17/R21 já aponta para isso com `env:<nome>`.
  - O (b) combina com duas regras já escritas: a do `CLAUDE.md`, de que toda configuração mora nos JSON de settings (o nome do segredo é configuração), e o princípio de que o valor do segredo nunca entra nesses arquivos (`settings-reference.md` §5.1, item 2). O (a) obriga cifra campo a campo dentro do arquivo de settings, que é o que a referência faz no documento dela.
- **O que vale copiar de qualquer jeito.** [F, na referência]
  - Valor nunca relido pela UI nem pelo agente (`[REDACTED]` no `get`), com a recusa de gravar o marcador de volta.
  - Import de `.env` e de variável do processo sem ecoar o valor.
  - Todo segredo guardado entra no conjunto de redação do transcript e do terminal.
  - "Redact in Threads" por segredo, com o "não redigir" guardado por máquina.

## Lacunas

- Como o Cloud Runner recebe e decifra o `runners.env`, e se o runner de máquina local (`delta runner serve`) também o recebe. Fica com a certeza média de `remote-envs-reference.md` §3.
- O algoritmo AEAD e o formato do cache cifrado com `settings-key-v1`. Só vi que a cripto vem do `aws-lc`.
- Se a cópia das settings na nuvem é cifrada ponta a ponta ou só em repouso. Inferi "só em repouso" pelo acesso do Cloud Runner, sem ver o servidor.
- O texto que substitui um trecho redigido no request ao modelo. Achei o stub do transcript e o `********` da tela, não o marcador do prompt.
- O valor padrão da caixa "Redact in Threads".
- Quem chama `redaction::is_secret_name` (inline, fora do grafo).
- O "Older Cloud-managed variables": onde morava e por que saiu.
- Se existe um registro MCP por organização, além do da conta.
- O rótulo "Secret" perto da UI de permissões e elicitation do ACP (`str@0xa49d3ed`, `str@0xa4a96a7`). [I baixa] É um campo mascarado num formulário de elicitation; não segui.
