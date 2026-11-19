# Settings do app de referência: inventário e proposta para o Trama

Pesquisa só de leitura, feita em 2026-11-19. Ela serve de base para o Trama guardar todas as settings em arquivos JSON documentados, que o agente do Trama possa ler e editar. A ADR 0001 vale aqui: o binário e o decompilado são só referência de comportamento.

## Fontes e legenda

- Strings do binário `/Applications/Delta.app/Contents/MacOS/delta-app` (`strings`, `nm -C`). Os nomes de campo do serde, as descrições do JSON Schema das settings, os ids de navegação da tela de Settings e as instruções que o app dá ao agente estão todos ali.
- Decompilado em `~/Projects/delta/decompiled/` (`_trama_settings/`, `__trama_settings/`, `_misc/`). No corpus, `delta` aparece trocado por `trama`. Por exemplo, o crate `delta_settings` aparece como `trama_settings`. Os arquivos vêm truncados, então serviram mais para tipos (drop glue) e para os portões de feature flag.
- Arquivos de dados da referência (só nomes de chave e tipos, sem valores sensíveis): `~/Projects/delta/example-settings.json` e a estrutura dos `settings.json` no diretório de dados do app.
- Pesquisa anterior do Trama: `docs/research/m4-reference-tools-deep.md` (sandbox), `m3-reference-llm.md` e as decisões em `docs/grill/`.

Certeza:

- **alta**: nome de campo do serde, descrição do schema ou rótulo da UI ligado ao caminho da setting (`portable.x` seguido do rótulo e da descrição).
- **média**: inferido de strings vizinhas, da ordem dos campos ou de um único indício.
- **baixa**: hipótese plausível sem indício direto.

"Padrão" com *(observado)* é o valor gravado no `settings.json` legado de uma instalação real. Esse arquivo serializa todos os campos, então o valor provavelmente é o padrão. Mesmo assim, não está confirmado, porque a pessoa pode ter mudado. O schema que a referência entrega ao agente traz o padrão de cada chave, mas ele é montado em runtime e não aparece como string.

## 1. Onde a referência guarda as settings

### 1.1 O documento de settings

- É um documento JSON versionado, `{ "version": 1, "portable": {…}, "native": {…} }`. Os tipos são `StoredSettings`, `PortableSettings` e `NativeSettings`, do crate `delta_settings`. Certeza alta.
- **`portable`** vale para a conta em todos os clientes: desktop, web e mobile. Inclui aparência, composer, sidebar, subagentes, modelos e diffs.
- **`native`** vale para a conta só nos clientes desktop. Inclui notificações, shell, proxy, keymap, chaves de provider, providers custom, runners e sandbox. O texto do sandbox diz "Applies to every Mac signed in to this account". Exceções declaradas: `node_path` é "machine-local" e o keymap muda "only this desktop OS". Certeza média para a fronteira exata de escopo.
- **Na nuvem**: o documento fica por conta, cifrado ponta a ponta ("cloud settings"). A chave de cifra fica no keychain (`settings-key-v1`). A escrita é otimista: se a nuvem recusa, a edição fica na sessão local ("Your edits were retained locally"), e há limite de tamanho ("Your settings exceed the cloud size limit"). As chaves de provider ficam "in the encrypted account document". Certeza alta.
- **Cache local**: `~/Library/Application Support/<app>/user_<id>/settings.json`, com dois campos. `boot` traz em claro os 13 campos que a janela precisa antes de decifrar: `appearance`, `light_theme`, `dark_theme`, `app_icon`, fontes, tamanhos, `ligatures`, `thread_layout` e `proxy`. `secure` é o documento cifrado (`CachedSettingsDocument`: `cloud_version`, `content`, `pending_base`). Certeza alta.
- **Legado**: o `settings.json` em claro na raiz do diretório de dados (`LegacySettings`, version 1) é migrado na carga ("persisting migrated settings"). Chaves antigas: `subagent_delegation` (hoje `subagent_delegation_level`), `subagents_enabled`, `code_font_size`, `font_size` (`smaller`/`larger`) e `LegacyModelRoleSettings`. As chaves de provider antigas em `~/.config/<app>/.env` (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`…) também são migradas. Os perfis de agente antigos em TOML (`LegacyProfileSettings`, com `system_prompt_file`) são importados para `portable.subagents.profiles`.

### 1.2 O que fica fora do documento

| Onde | O quê |
|---|---|
| Arquivos do usuário | AGENTS.md pessoal (`thread.global-rules`), skills em `~/.agents/skills/` |
| Arquivos do repositório | regras (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.rules`, `.cursorrules`, `.windsurfrules`, `.clinerules`, `.github/copilot-instructions.md`), `.agents/prepare` (legado `.delta/prepare`), `.agents/skills/` e `.delta/skills/`, `.agents/linked` (arquivos ligados nos worktrees, certeza baixa) |
| Conta no servidor | servidores MCP e seus segredos, GitHub App e organizações, org selecionada, tags, plano e assinatura, feature flags e configuração da org |
| Keychain | chave de cifra das settings e credenciais de login |
| Estado local que não é setting | `window_bounds.json`, `installation_record.json` (onboarding), `system_id`, `current-user`, cache do registro ACP (`acp/registry.json`) e instalação dos agentes (`acp/<agente>/`) |
| Ambiente | variáveis `DELTA_*` (seção 3.4) |

### 1.3 Como o agente da referência mexe nas settings

O agente tem uma tool `<app>_settings` (`DeltaSettingsSchema`), e o app instrui o modelo a não ler nem editar settings pelo terminal ou por arquivo. Esse contrato é o modelo mais próximo do que o Trama quer:

- `schema` é só leitura. Devolve o schema de dados de cada setting acessível, já com o padrão embutido, a documentação de uso e `navigation` (`home` e `destinations`, com `id`, `page`, `title` e `url` `<app>://settings/...`).
- `get` com caminho `""` devolve só o que a pessoa mudou em relação ao padrão. Um caminho mais fundo devolve o valor efetivo.
- `set` troca o valor. Num objeto, os campos omitidos voltam ao padrão. A raiz não aceita escrita.
- `unset` restaura o padrão. Num perfil embutido restaura os padrões dele; num perfil custom, apaga.
- `import` copia um valor de `from_file` ou de uma variável `from_env` sem expor o conteúdo. Um `.env` pode ser mesclado em `/runners/env`.
- `models` lista provider e modelo, incluindo os ocultos, para editar `/model_picker/hidden_models`.
- `keymap_search`, `keymap_check`, `keymap_set` (com `allow_conflicts` depois de a pessoa aceitar o aviso) e `keymap_reset`.
- Os caminhos são JSON Pointer sobre um espaço achatado, sem `portable` nem `native`: `/appearance`, `/subagents/profiles`, `/model_providers/<id>/api_key`, `/custom_providers/<i>/name`, `/runners/env/<NOME>`.
- Os segredos (API key, valores de header, env de runner) voltam redigidos na leitura. São editados um a um por caminho, para não perder os valores escondidos.
- Settings marcadas como "unavailable" ficam fora do alcance da tool. Mudanças de perfil valem para os próximos spawns; o resto vale na hora.

## 2. Inventário por área

As chaves usam o caminho no documento (`portable.` ou `native.`). O rótulo vem com o id de navegação entre parênteses. A coluna "Trama" diz se o Trama já tem a chave (seção 4).

### 2.1 Aparência e temas

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.appearance` | Color mode (`appearance.color-mode`) | `system` \| `light` \| `dark` | `system` *(observado)* | conta | alta | — |
| `portable.light_theme` | sem controle próprio | enum `LightThemeName`, um valor só: `Delta One Light` | `Delta One Light` | conta | média | — |
| `portable.dark_theme` | Dark Theme (`appearance.dark-theme`) | enum `DarkThemeName`; só `Delta One Dark` foi visto | `Delta One Dark` | conta | média | — |
| `portable.app_icon` | Change Build Icon (`appearance.app-icon`) | `default` \| `dev` \| `trunk` \| `nightly` \| `midnight` \| `vermillion` \| `white` | `default` *(observado)* | conta | alta | — |
| `portable.ui_font_family` | UI Font Family | string ou `null`; `null` usa a fonte embutida (IBM Plex Sans, certeza média) | `null` | conta | alta | — |
| `portable.ui_font_size` | UI Font Size (px) | número | 16 *(observado)* | conta | alta | — |
| `portable.font_family` | Prose Font Family | string ou `null` | `null` | conta | alta | — |
| `portable.prose_font_size` | Prose Font Size (px) | número | 15 *(observado)* | conta | alta | — |
| `portable.buffer_font_family` | Code Font Family (monoespaçada) | string ou `null`; embutida Lilex (média) | `null` | conta | alta | — |
| `portable.code_font_size_px` | Code Font Size (px): código, diffs e terminal | número | 15 *(observado)* | conta | alta | — |
| `portable.ligatures` | Font Ligatures | bool | `true` *(observado)* | conta | alta | — |
| `portable.diff_color_scheme` | Diff Colors | `green_red` \| `blue_orange` | `green_red` *(observado)* | conta | alta | — |
| `portable.diff_signs` | Diff Markers (`+`/`-` nas linhas) | bool | `false` *(observado)* | conta | alta | — |
| `portable.thread_layout.width` | Content Width | `default` \| `full` \| `custom` | `default` *(observado)* | conta | alta | — |
| `portable.thread_layout.custom_width_hundredths` | régua de largura (arrastar grava aqui) | inteiro ou `null` | `null` | conta | alta | — |
| `portable.thread_layout.constrain_wide_content` | Constrain Wide Content | bool | `false` *(observado)* | conta | alta | — |
| `portable.thread_layout.centered` | Center Content | bool | `false` *(observado)* | conta | alta | — |
| `portable.thread_layout.collapse_images` | Collapse Images by Default | bool | ? | conta | alta | — |
| `native.show_thread_tag_names` | Show Tag Names | bool | ? | conta (desktop) | alta | — |

Temas: um único par selecionável, `Delta One Light` e `Delta One Dark`. Os temas declaram paletas de diff (`ThemeDiffPalettes`, "declares no diff_color_schemes"). O `Zed (Default)` e o `One Dark` do crate `theme` embutido são fallback interno e não aparecem como opção (certeza média).

### 2.2 Thread e composer

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.send_message_with_modifier` | Send With Modifier: `Cmd+Enter` envia e `Enter` quebra linha | bool | `true` *(observado)* | conta | alta | — |
| `portable.cursor_after_send` | Cursor After Send | `agent_response` \| `next_user_message` | `agent_response` *(observado)* | conta | alta | — |
| `portable.collapse_tool_activity` | Collapse All Tools | bool | `false` (média) | conta | alta | — |
| `portable.default_compaction_method` | Default Compaction Method | `soft` (corta resultados de tool antigos, sem LLM) \| `provider` (resumo por LLM) | ? | conta | alta | `compaction.method` decidida (H25), não lida |
| `portable.agent_thread_creation` | Agent Thread Creation: o agente pode criar conversas top-level | bool | ? | conta | alta | — |
| `portable.pull_request_thread_links` | Open in Delta Links: link da thread no corpo da PR | bool | `true` *(observado)* | conta | alta | — |
| `portable.maximum_terminal_timeout_ms` | Maximum Terminal Timeout (ms) | inteiro; 0 = sem limite global; o agente só pode encurtar | ? (0 provável) | conta | alta | `terminal.max_timeout_ms` |
| `portable.default_thread_visibility` | Default Visibility, para threads enviadas à nuvem | `private` \| `organization` | `private` *(observado)* | conta | alta | — (sem nuvem) |
| `portable.delta_models_on_acp_threads` | Summarize Claude Agent and Other Agent Threads (tag "privacy"): resumos e busca de threads ACP com um modelo dos LLM Providers | bool | ? | conta | alta | — |
| `portable.chat_mode` | Chat Mode (experimental): rascunhos dos outros escondidos e menções decidem se o agente responde | bool | `false` | conta | alta | — |
| `portable.roundtable` | Roundtable (experimental): turnos de rascunho em threads compartilhadas | bool | `false` | conta | alta | — |

### 2.3 Editor, painel de arquivos e diffs

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.file_pane.line_numbers` | Line Numbers (`pane.line-numbers`) | bool | `true` *(observado)* | conta | alta | — |
| `portable.file_pane.soft_wrap` | Soft Wrap; não vale na aba Changes | bool | `false` *(observado)* | conta | alta | — |
| `portable.default_diff_base` | Default Diff Base | `branch` \| `uncommitted` \| `last_turn` | `branch` *(observado)* | conta | alta | — |

### 2.4 Sidebar e lista de threads (`portable.thread_list`)

| Chave | Rótulo (id) | Tipo e valores | Padrão | Certeza |
|---|---|---|---|---|
| `group_by` | Group By | `project` \| `time` \| `state` \| `owner` \| `tag` | `project` (média) | alta |
| `sort_by` | Sort By | `creation` \| `last_prompted` \| `last_response` \| `manual` | ? | alta |
| `owners` | Owners | `anyone` \| `me` | ? | alta |
| `threads_per_project` | Threads Per Project | `5` \| `10` \| `25` \| `50` \| `all` | ? | alta |
| `subthreads_per_thread` | Subthreads Per Thread | os mesmos valores | ? | alta |
| `subthreads` | Subthreads | objeto `SubthreadVisibility` com `plain`, `reviews`, `land` e `subagents` | ? | média |
| `tags` | Tag Filter | lista de UUID de tag; vazia = todas | `[]` | alta |
| `favorite_tags` | Favorite Tags | lista de UUID ou `null` (`null` mantém os atalhos de cor) | `null` | alta |
| `hidden_projects` | Hidden Projects | lista de chaves de remote git normalizadas ou `local:<uuid>` | `[]` | alta |
| `history_archived_only` | Archived History Only (na view History) | bool | `false` | alta |
| `history_project` | History Project (na view History) | referência de projeto ou `null` | `null` | alta |

Fora desse objeto: `native.show_thread_diff_stats` (Show Branch Diff Stats, bool, desktop, certeza alta). Escopo do bloco: conta. Trama: nada.

### 2.5 Modelos

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.model_picker.favorites` | favoritos do picker | lista de `{provider_id, model_id}` | `[]` *(observado)* | conta | alta | — |
| `portable.model_picker.hidden_models` | Hidden Models: somem do picker e das listas de subagente | lista de `{provider_id, model_id}`; vazia = todos visíveis | `[]` *(observado)* | conta | alta | — |
| `portable.model_picker.custom_models` | Additional Models: id exato do catálogo de um provider | lista (formato não confirmado) | `[]` | conta | média | — |
| `portable.model_picker.sources_collapsed` | estado de UI do picker | ? | — | conta | média | — |
| `portable.model_preferences.provider_roles` | por provider: o "Fast model" (títulos, resumos de busca, de turno e de veredito de review, Ask da paleta, welcome) e o modelo de cada perfil de subagente quando o pai roda nesse provider | mapa por provider | `{}` | conta | média | — |
| `portable.model_preferences.expanded_providers` | estado de UI | lista | — | conta | média | — |
| `portable.open_router_routing.allowed_providers` | Allowed Providers (slugs do OpenRouter) | lista de string; vazia = padrão da conta OpenRouter | `[]` | conta | alta | — |
| `portable.open_router_routing.sort` | Provider Order | `default` (rótulo "Default") \| `throughput`; talvez outros | `default` | conta | média | — |
| `portable.model_access_organizations` | qual org dá acesso a modelos para cada usuário | mapa `user_id` → `org_id` | — | conta | alta | — |
| `portable.subagent_defaults.model`, `.thinking_effort` | modelo e esforço padrão dos subagentes | `ModelIdentifier` / string | ? | conta | média | — |

O modelo de cada thread é estado da thread (`model_key` = provider + model), não setting (seção 2.17). A referência não tem uma chave de "modelo padrão das threads novas"; o Trama tem (`model`).

### 2.6 Providers

| Chave | Rótulo | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `native.model_providers.<provider_id>.api_key` | API Key ("Stored in the system keychain" na UI; cifrada na conta) | segredo, redigido na leitura | — | conta (desktop) | alta | credenciais cifradas (F19), fora das settings |
| `native.model_providers.anthropic.workspace_id` | Anthropic workspace (chaves com escopo de org) | string | — | conta (desktop) | alta | — |
| `native.model_providers.copilot_chat.enterprise_url` | GitHub Enterprise URL; vazio = github.com | URL | — | conta (desktop) | alta | `providers.copilot.github_url` / `github_api_url` |
| `native.custom_providers[i].name` | Provider name | string não vazia | — | conta (desktop) | alta | o `<id>` de `providers.<id>` |
| `native.custom_providers[i].base_url` | API URL | URL http(s) com host, sem query, fragment nem userinfo | — | conta (desktop) | alta | `providers.<id>.base_url` |
| `native.custom_providers[i].api_mode` | API Mode | `open_ai_chat_completions` \| `open_ai_responses` \| `anthropic` | — | conta (desktop) | alta | `providers.<id>.api` (`chat_completions` \| `responses` \| `messages`) |
| `native.custom_providers[i].api_key` | API Key; pode colar de variável de ambiente | segredo | — | conta (desktop) | alta | credenciais |
| `native.custom_providers[i].headers[]` | Additional headers; `{thread_id}` vira o id da thread | lista de `{name, value}`; nomes únicos sem diferenciar caixa; valor cifrado | `[]` | conta (desktop) | alta | `providers.<id>.headers` (mapa) |
| `native.custom_providers[i].models[]` | modelos do provider custom | `{id, context_window, max_output_tokens, reasoning_efforts, parallel_tool_calls, interleaved_reasoning, anthropic_prompt_cache}` | `[]` | conta (desktop) | alta | — (o Trama lê o catálogo do provider) |
| `…models[].anthropic_prompt_cache` | Prompt Caching | `disabled` \| `explicit` (marcadores de 5 min) \| `automatic` (cache_control top-level, 1 h) | ? | conta (desktop) | alta | — |

Ids de provider vistos: `anthropic`, `open_ai`, `openai-subscribed` (assinatura ChatGPT), `google`, `x_ai`, `x_ai-subscribed` (assinatura Grok/X), `copilot_chat`, `open_router`, `opencode` (planos Go e Zen) e os custom. Presets da tela de provider custom: Ollama, LM Studio, LiteLLM, xAI, Baseten, Mistral e DeepSeek. Certeza média para a lista exata.

### 2.7 Agente, subagentes e perfis

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.subagent_delegation_level` | Delegation; "níveis mais altos gastam mais tokens e tempo" | `never` \| `on_request` \| `automatic` \| `max` | `automatic` *(observado na chave legada)* | conta | média (o `max` vem de string colada) | — |
| `portable.subagent_concurrency.maximum_per_parent` | Max Agents Per Thread; 0 pausa | inteiro | 4 *(observado)* | conta | alta | — |
| `portable.subagent_concurrency.maximum_total` | Max Agents Overall, por processo; 0 pausa | inteiro | 8 *(observado)* | conta | alta | — |
| `portable.subagent_defaults.allow_parent_model_override` | Allow Model Overrides | bool | `true` *(observado)* | conta | alta | — |
| `portable.subagents.profiles.<id>` | Agent Profiles (`subagents.profiles`) | `ProfileSettings`, abaixo | embutidos `worker`, `scout`, `reviewer` | conta | alta | — |

`ProfileSettings`, com certeza alta. São overrides esparsos: guardam só o que a pessoa escreveu, sem os padrões resolvidos.

- `name`: uma linha, até 64 bytes.
- `description`: quando delegar ao perfil. Obrigatória num perfil custom, até 1.000 bytes.
- `worktree`: `shared` (o checkout vivo do pai) ou `isolated` (fork que faz merge no sucesso). O padrão é `shared` no scout e `isolated` no worker, no reviewer e nos perfis custom.
- `prompt` é instrução extra depois do prompt base; `system_prompt` substitui o prompt base. Os dois são exclusivos e vão até 64 KiB.
- `model`: `provider/model-id`. Sem ele, vale o tier padrão do perfil.
- `thinking`: esforço, e exige `model`.
- `overrides.<provider>`: `{model, thinking}`, usado quando o pai roda naquele provider.
- Limites: ids com `[a-z0-9_-]`, até 64 bytes; no máximo 10 perfis ativos, contando os embutidos.

Fora do documento:

- **AGENTS.md pessoal** (`thread.global-rules`): "Rules that apply to every thread on this machine". O app relê o arquivo no início de cada turno e o põe antes das regras do projeto, que vencem num conflito. Arquivo da máquina, certeza alta.
- **Regras do projeto**: lista fixa `RULES_FILE_NAMES` (seção 1.2), sem setting.
- **Prepare script** (`thread.prepare-script`): `.agents/prepare` no repositório, rodado em todo checkout gerenciado. Arquivo do repo, certeza alta.

### 2.8 Terminal e sandbox

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `native.default_shell` | Default Shell, dos terminais interativos locais | string ou vazio (vazio = shell do sistema) | vazio | conta (desktop) | alta | — (o Trama usa `/bin/sh` nas tools) |
| `native.sandbox.enabled` | Terminal Sandbox (`thread.terminal-sandbox`): comandos do agente num sandbox que limita onde escrevem | bool | `false` | conta (desktop), atrás de flag (3.1) | alta | `sandbox.enabled` |
| `portable.maximum_terminal_timeout_ms` | ver 2.2 | | | | | `terminal.max_timeout_ms` |

Não há sandbox por thread nem por perfil (pesquisa M4).

### 2.9 Git, checkouts e worktrees

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `native.new_thread_checkouts.<projeto>` | New Thread Checkout (`general.delta-worktrees`, "Project Checkouts") | enum com tag `kind`: `isolated` ("Isolated Delta Worktree", padrão) \| `local` ("Local Checkout"); aparecem também `path`, `local_path` e `git_worktree` | `isolated` | conta (desktop), por projeto | média (forma exata) | — |
| `portable.repository_settings.<repo>.default_worktree_branch` | Delta Worktree Starting Branch | nome de branch; sem valor = branch padrão do repo | branch padrão | conta, por repositório | alta | — |
| `portable.note_tools` | Note Tools (experimental): o agente deixa, lê e remove notas em linhas de código | bool | `false` | conta, atrás de flag | alta | — |

Comportamento fixo, sem setting: os scripts git rodam com `core.hooksPath=/dev/null` e `http.followRedirects false`, e a credencial vem por askpass (`GIT_ASKPASS`, `SSH_ASKPASS`).

### 2.10 Notificações, energia e update

| Chave | Rótulo (id) | Tipo | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `native.os_notifications` | Agent Notifications, quando o agente termina ou pede atenção com o app em segundo plano | bool | `true` *(observado)* | conta (desktop) | alta | — |
| `native.mention_notifications` | Mention and Invitation Notifications | bool | ? | conta (desktop) | alta | — |
| `native.play_sound_when_agent_done` | Agent Completion Sound | bool | ? | conta (desktop) | alta | — |
| `native.prevent_system_sleep` | Keep Computer Awake, com thread rodando e janela aberta | bool | `true` *(observado)* | conta (desktop) | alta | — |
| `native.automatic_update_restart` | Restart to Update When Inactive (5 min sem trabalho) | bool | `true` *(observado)* | conta (desktop) | alta | — |
| `native.dismissed_notification_alerts_card`, `native.dismissed_conductor_import_card` | estado de UI (cards dispensados) | bool | `false` | conta (desktop) | alta | — |
| — | Desktop notifications (`general.browser-notifications`): permissão do navegador, cliente web | só UI | — | — | média | — |
| — | System Notifications (`general.system-notifications`): status da permissão do macOS e "Send Test Notification" | só UI | — | — | alta | — |

### 2.11 Rede e sistema

| Chave | Rótulo (id) | Tipo | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `native.proxy` | Proxy, de todas as requisições de rede | URL (`http`, `https`, `socks5`, `socks5h`) ou vazio | vazio | conta (desktop), copiado no `boot` | alta | — |
| `native.node_path` | Node Executable, dos agentes ACP instalados por npm (Node 22+); vazio = Node do PATH do login shell | caminho ou vazio | vazio | máquina | alta | — |
| `native.account_thread_sync` | Sync Threads Across Devices (experimental) | bool | `false` *(observado na chave legada)* | conta (desktop) | alta | — (sem nuvem) |

### 2.12 Runners e máquinas

| Chave | Rótulo (id) | Tipo e valores | Padrão | Escopo | Certeza | Trama |
|---|---|---|---|---|---|---|
| `portable.cloud_runner_size` | Preferred Runner Size | `small` (2 CPU, 4 GiB, 15 GiB) \| `medium` (4/8/30) \| `large` (8/16/50) | ? | conta | alta | — |
| `portable.local_machine_runners.<máquina>` | Run Turns on This Machine e Machine Name ("aparece no seletor de runner dos seus outros dispositivos") | `{name, unregister_on_exit}` | — | conta, por máquina | média | — |
| `native.runners.env.<NOME>` | Environment Variables / Configured Variables / Import from Files | mapa de segredos; nomes `[A-Za-z_][A-Za-z0-9_]*`; valores sem NUL; redigidos na leitura | `{}` | conta (desktop) | alta | `environments.<nome>` decidida (R17), outra semântica |

### 2.13 MCP

| Item | Onde | Tipo e valores | Certeza |
|---|---|---|---|
| `portable.mcp_enabled`, "Enable MCP Servers": o agente usa tools dos servidores MCP remotos conectados | documento | bool, padrão ? | alta |
| servidores instalados | conta no servidor (`ListMcpServers`, `ConfigureMcpServer`, `CompleteMcpAuthorization`) | só HTTPS remoto, sem stdio; autenticação `automatic` \| OAuth 2.1 (client id e client secret opcional, redirect URI) \| bearer token \| nenhuma; headers extras com valor cifrado | alta |
| catálogo de presets | binário | Notion, Linear, Figma, Cloudflare, Atlassian, Sentry, PostHog, Hugging Face, Todoist, Stripe, GitHub, GitLab, LaunchDarkly, Zapier, Vercel, Buildkite, Neon, Axiom, Mobbin, Supabase, Context7, PlanetScale, DeepWiki e Firecrawl, com URL fixa cada | alta |

### 2.14 Skills

Não há chave no documento. As skills vivem em arquivo (certeza alta):

- pessoais em `~/.agents/skills/<nome>/SKILL.md`, só na máquina local;
- do projeto em `.agents/skills/<nome>/SKILL.md`; uma skill em `.delta/skills/` com o mesmo nome de frontmatter vence.

A página Skills lista as duas origens e tem um seletor de escopo (`SkillScope`).

### 2.15 Agentes ACP (Agent Connections)

| Chave | Rótulo (id) | Tipo | Escopo | Certeza | Trama |
|---|---|---|---|---|---|
| `native.registry_agents.<agent_id>` | Agent Connections (`agents.registry-agents`) | `{enabled: bool, favorite_config_values: …}` | conta (desktop) | média | `agents.<id>` decidida (#71), outra semântica |

Os agentes vêm de um registro ACP baixado (`acp/registry.json`) e são instalados pelo app. O Trama vai na direção oposta: a pessoa declara o comando, e o Trama não instala nada (#71).

### 2.16 Hooks, privacidade e telemetria

- **Hooks**: a referência não tem setting de hooks nem dispara hooks próprios. O git roda com hooks desligados, e o Claude Agent roda os hooks do Claude Code. Certeza média-alta (nenhuma string de evento de hook no binário).
- **Telemetria**: o documento de settings não tem opt-out. A lista de campos de `PortableSettings` e `NativeSettings` está completa, e nenhum trata de telemetria. Os eventos vão com `is_staff`, `release_channel`, `os_*` e `installation_id`, e há crash report (Sentry), também sem setting. Certeza alta para o documento. Isso corrige o "opt-out em settings" do `CAPABILITIES.md` da análise.
- **Privacidade**: a única chave com tag "privacy" é `portable.delta_models_on_acp_threads`. A `default_thread_visibility` controla quem vê as threads enviadas.

### 2.17 Escopo thread: estado que funciona como configuração

Não são settings. Ficam no documento replicado da thread, mas a pessoa escolhe por thread:

- modelo e esforço (`model_key`, seletor de thinking, `ToggleFastMode`);
- modo do agente (`CycleAgentMode`);
- runner (`ToggleRunnerSelector`: esta máquina, outra máquina da conta ou Cloud Runner);
- visibilidade e compartilhamento;
- tags, pin, bookmark e "não lida";
- worktrees anexados e checkout;
- diff base da thread (`CycleDiffBase`), que sobrescreve `default_diff_base`.

Certeza alta para a existência; o formato fica de fora desta pesquisa.

### 2.18 Conta, organização e integrações (servidor)

Org selecionada e troca de org, criação de org e convites, GitHub App (GitHub Account Access, GitHub Organizations), tags ("Manage All Tags"), Account and Subscription por provider, Usage (staff only) e Production Database (staff only, `DatabaseTarget`). Tudo fica no servidor ou é UI, sem chave no documento. Certeza alta.

### 2.19 Atalhos de teclado (keymap)

Como fica guardado: `native.keymap`, um mapa (a chave provável é o SO) para uma lista de `BindingOverride {binding, keystrokes}`. `BindingId` tem `action`, `context`, `action_input` e `slot`. Cada binding tem de 1 a 3 strokes no formato GPUI, como `cmd-k cmd-c`. Uma binding concorrente exige aceite, e o contexto mais específico continua vencendo. "Reset" volta ao padrão atual, que pode ser "sem atalho". Escopo: desktop, só o SO atual. Certeza alta para os tipos e média para a chave do mapa.

Contextos que a tela de keymap mostra: No context restriction, Agent log, Embedded input focused, Send with modifier, Send with Enter, Fork picker, Changes panel, Project panel, Keybinding editor, Command palette, About window, Settings window, Text field, File pane, Text editor e Keymap.

Ações configuráveis: as ~410 actions GPUI registradas. Na lista abaixo, o prefixo é o módulo Rust. O nome que vai no keymap pode usar outro namespace, como `delta::OpenProject`.

- **App e janela** (`delta_app`, 99): About, CloseWindow, Hide, HideOthers, Minimize, Zoom, Quit, RestartToUpdate, InstallCli, SendFeedback, WhatIsNew, RestartWelcomeGuide, ToggleTheme, ToggleSidebar, ToggleCommandPalette e as buscas da paleta (SearchAllPaletteItems, SearchPaletteCommands, SearchPaletteFiles, SearchPaletteThreads, TogglePaletteAskMode), ToggleKeyboardShortcuts, ToggleThreadFinder, ToggleThreadHistory, ToggleBookmarkedThreads, Activate{Next,Previous}{Thread,RecentThread,FileTab}, NewThread, NewEmptyThread, ArchiveThread, ReopenArchivedThread, DeleteThread, RenameThread, RegenerateThreadTitle, Toggle{ThreadPinned,ThreadBookmarked,ThreadUnread}, PinThread, UnpinThread, EditThreadTags, ManageTags, {Collapse,Expand}ChildThreads, FoldAllSidebarGroups, JoinThread, OpenThreadShare, ViewThreadDetails, OpenProject, CloneProject, RemoveWorktree, OpenInZed, EditAgentProfiles, EditGlobalRules, CreatePrepareScript, ImportConductorChats, CreateOrganization, ManageOrganization, SwitchOrganization, OpenInviteMembers, OpenOrganizationOverview, PauseConnectivity, FocusFileEditor, FocusThreadEditor, ToggleFilePaneFocus, LandChanges, AddFolder, OpenParentThread, Toggle{Branch,Project}Picker, e as de modais (feedback, convites, sign-in, ACP log, history inspector, usage, tag manager, menu da aplicação, troca de banco).
- **Thread** (`thread_view`, 61): SendMessage, CancelGeneration, CompactNow, ForkThread, StartReview, MergeIntoParent, PullFromSubthread, SendMessageToSubthread, RevertConversationToCursor, RevertToCursor, MoveTo{Next,Prev}Message, Indent/OutdentMessage, CopyAgentResponse, CopyShareLink, CopyThreadAsJson, CopyThreadContent, CopyThreadTitle, ShareThread, OpenInClaudeCode, OpenClaudeConfigurationFolder, OpenInteractiveShell(AtLineStart), StopAllBackgroundTerminals, Toggle{ModelSelector,RunnerSelector,AgentModeSelector,FastMode,CenteredContent,LineWidthRuler}, ResetLineWidth, MakeContentFullWidth, CycleAgentMode, CycleFavoriteModels, ConfigureModelProviders, CheckForUpdates, FollowNextCollaborator, HighlightSelection(WithNote), AddProject, AddressDraftToAgent, SignInToAgent, MentionPicker{Invoke,Next,Prev,Confirm,ConfirmAndSend,Cancel,DismissOnNav}, highlights::{Open,SelectFirst,SelectLast,SelectNext,SelectPrevious}, model_picker::{ToggleModelPickerPane,ToggleModelPickerSources}, subthread_picker::{FilterSubthreads,ToggleArchivedSubthreads,ViewAllSubthreads}.
- **Comum** (`delta_common`, 25): paleta de comandos, inbox (ToggleInbox, Show{All,Unread}InboxNotifications, MarkAllInboxNotificationsRead), permissões e elicitation (ChoosePermissionOption, FocusPermissionRequest, FocusElicitationRequest, Submit), thinking (CycleThinkingEffort, ToggleThinking, ToggleThinkingSelector), painéis (Toggle{RightSidebar,ChangesPanel,ChangesPanelFocus,HighlightsPanel,ProjectPanel,ProjectPanelFocus}, CloseRightSidebar), subagentes (OpenSubagentAsPrimary, OpenSubagentInTab, PullReviewChanges, OpenAgentMessage) e overlay de FPS.
- **Painel e abas** (`pane`, 30): ActivatePane{Up,Down,Left,Right}, SplitPane{Up,Down,Left,Right}, ActivateTab, Backtab, CloseFile, CloseAllTabs, CloseOtherTabs, CloseTabsToThe{Left,Right}, ToggleZoom, ToggleFileFinder, ToggleOutline, ToggleLineNumbers, ToggleSoftWrap, ToggleCommentMode, ToggleCommentVisibility, ToggleAttributionHighlights, CycleDiffBase, Open{Branch,LastTurn,Uncommitted}Diff, ReviewChanges, InsertTab.
- **Editor**: `editor_actions` (57) traz as ações de edição e movimento de texto; `editor6` (12) traz CopyLinkToLocation, CycleCursorPosition, Indent/OutdentListItem, MoveTo{Next,Previous}TableCell, Newline, OpenLinkAtCursor, ToggleMarkdown{Bold,Italic,InlineCode} e ViewComment; `editor_search_bar` (4) traz Find, FindNext, FindPrevious e UseSelectionForFind; `buffer_font_size` (3) traz Increase, Decrease e Reset do tamanho de fonte; `text_input` (33) traz o campo de texto.
- **Árvore de arquivos** (`project_panel`, 21): Open, OpenWithSystem, OpenInZed, RevealInFileManager, NewFile, NewDirectory, Delete, CopyPath, CopyRelativePath, Collapse/Expand e Fold/Unfold, Select{First,Last,Next,Prev}(Directory).
- **Diff e changes** (`diff_view` 10, `changes_panel` 7): MoveTo{Next,Previous}File, ToggleFold(All), ToggleSeen(All), ExpandExcerpts, OpenFile, CopyLinkToLocation, Newline, e a navegação do painel de mudanças.
- **Tools e terminal** (`tools_ui`, 10): EnterTerminal, TerminalEscape, OverrideTerminalEscape, PasteTerminal, SwitchTerminal, ToggleBackgroundShell, WriteTerminalInput, OpenToolFileAtCursor, OpenSubthreadAsPrimary, OpenSubthreadInTab.
- **Settings, menus e outros**: `delta_settings_ui` (12, OpenSettings, OpenSettingsLink, OpenSettingsPage e navegação), `menu` (11), `inspector` (10), `log_viewer` (4), `markdown` (5, diagramas Mermaid e imagem em aba), `document_ui::ToggleFold`, `licenses_ui::OpenLicenses`, `system_specs::CopySystemSpecsIntoClipboard`, `gpui::NoAction` e `gpui::Unbind`.

## 3. Feature flags e experimentos (não são settings da pessoa)

### 3.1 Flags do servidor

- O usuário autenticado traz `feature_flags: [String]` (`set_server_flags`). Sem resposta do servidor, vale `DEFAULT_FEATURE_FLAGS`, com tudo desligado. Certeza alta.
- Portões que existem como função:

| Portão | O que libera | Combina com setting? |
|---|---|---|
| `chat_mode_enabled` | Chat Mode | sim, `portable.chat_mode` |
| `roundtable_enabled` | Roundtable | sim, `portable.roundtable` |
| `note_tools_enabled` | Note Tools | sim, `portable.note_tools` |
| `terminal_sandbox_enabled` | Terminal Sandbox | sim, `native.sandbox.enabled` (os dois precisam estar ligados) |
| `draft_submission_scope` | escopo do envio de rascunhos (provável Chat Mode e Roundtable) | média |
| `enroute_git_enabled` | flag `delta-enroute-git` (string decodificada) | não |

- A página "Experimental" agrupa Chat Mode, Note Tools, Roundtable e Sync Threads Across Devices. São settings da pessoa, mas aparecem só com a flag.

### 3.2 Configuração da organização (servidor)

`OrganizationConfiguration` e `ui_permissions` trazem `is_zed_model_provider_enabled`, `is_agent_thread_feedback_enabled`, `is_collaboration_enabled`, `edit_prediction.{is_enabled,is_feedback_enabled}`, `can_install_github_app` e `can_manage_organization`. Certeza alta para os nomes.

### 3.3 Staff

`set_is_staff` (do servidor ou de `DELTA_IS_STAFF`) libera as páginas "Usage (staff only)" e "Production Database".

### 3.4 Variáveis de ambiente

- Desenvolvimento e diagnóstico: `DELTA_PREVIEW_DECORATIONS`, `DELTA_PREVIEW_ANNOUNCEMENT_VERSION`, `DELTA_ENABLE_MERMAID_COMMENTS`, `DELTA_EMOJI_LOADING_DELAY`, `DELTA_DISABLE_OPENAI_WEBSOCKET`, `DELTA_IMPERSONATE`, `MOCK_AUTH`, `DELTA_FIRST_RUN` e `DELTA_WINDOW_BOUNDS`.
- Operação: `DELTA_CONFIG_DIR`, `DELTA_DATABASE_DIR`, `DELTA_STATELESS`, `DELTA_SCRATCH_DIR`, `DELTA_REMOTE_URL`, `DELTA_AUTHCLOUD_URL`, `DELTA_SITE_URL`, `DELTA_CLAUDE_ACP_EXECUTABLE`, `DELTA_AUTOMATION_SOCKET`, `DELTA_UPDATE_INSTALL_ONLY`, `DELTA_INITIAL_CWD` e `DELTA_WORKTREE_PREFIX`.
- Contexto passado ao processo filho: `DELTA_CURRENT_THREAD_ID`, `DELTA_CLI_INTEGRATION`, `DELTA_THREAD_TITLE`, `DELTA_GIT_{TOKEN,PROTOCOL,HOST}` e `DELTA_RUNNER_*`.

### 3.5 Canais

`stable`, `trunk`, `dev` e `nightly` são apps separados, cada um com diretório de dados próprio. O `app_icon` só muda o ícone.

## 4. No Trama hoje

Código lido na worktree `feat/trama_runtime` (`crates/trama-runtime/src/`).

### 4.1 Como as settings são lidas

- Camadas, da mais fraca para a mais forte (H31): `settings.json` da instância (`$TRAMA_HOME` ou `~/.trama`), depois `<workspace>/.trama/settings.json`, depois os valores dados na hora (flags do CLI, `Options::with_setting`).
- A mescla vai chave por chave. Dois objetos se mesclam; qualquer outro valor substitui o de baixo; `null` apaga a chave, e um valor que não é objeto no meio do caminho troca tudo abaixo dele.
- A chave é o caminho separado por pontos (`sandbox.enabled`). Os ids de provider com ponto são lidos por partes (`get_at`), para não quebrar.
- Um tipo errado vira `SettingsError::Invalid` com a chave e o arquivo. Um arquivo que não é objeto JSON vira `Malformed`. Não há schema publicado, e só a seção `providers.<id>` recusa campo desconhecido (`deny_unknown_fields`).
- As credenciais não passam pelas settings. Ficam cifradas no diretório da instância, com a chave no keychain ou em `TRAMA_CREDENTIALS_KEY_FILE` (F19), e as variáveis de ambiente do provider passam na frente.

### 4.2 Chaves implementadas

| Chave | Tipo | Padrão | Onde | Na referência |
|---|---|---|---|---|
| `model` | string `provider/model-id[effort=LEVEL]` | sem valor: padrão fixo do primeiro provider com credencial (H17) | `model.rs`, `MODEL_SETTING` | não há equivalente global; a thread herda o modelo |
| `auto_resume` | bool | `true` | `provider_turn.rs`, `AUTO_RESUME_SETTING` (D17) | não há equivalente |
| `terminal.max_timeout_ms` | inteiro (ms); ausente ou 0 = sem limite | sem limite | `tools/terminal.rs`, `MAX_TERMINAL_TIMEOUT_SETTING` | `portable.maximum_terminal_timeout_ms` |
| `sandbox.enabled` | bool; também `--sandbox` no `trama run` | `false` | `tools/terminal.rs`, `SANDBOX_SETTING` (H13) | `native.sandbox.enabled` (+ flag) |
| `providers.<id>` | objeto: `api` (`chat_completions` \| `responses` \| `messages`), `preset` (`ollama` \| `lm_studio` \| `litellm` \| `deepseek` \| `mistral` \| `zai` \| `xai` \| `baseten`), `base_url`, `websocket_url`, `catalog_url`, `usage_url`, `issuer`, `github_url`, `github_api_url`, `headers` (mapa) | — | `providers.rs`, `SECTION` | `native.model_providers` + `native.custom_providers` |

Em `providers.<id>`, um id embutido (`anthropic`, `openai`, `chatgpt`, `google`, `grok`, `copilot`, `openrouter`, `opencode-go`, `opencode`) só troca endereços. Qualquer outro id declara um provider custom, que precisa de `preset`, ou de `api` com `base_url`. `ANTHROPIC_BASE_URL` passa na frente de `providers.anthropic.base_url`.

Variáveis de ambiente do Trama que hoje fazem papel de setting: `TRAMA_HOME`, `TRAMA_CREDENTIALS_KEY_FILE`, `TRAMA_CLAUDE_ACP_EXECUTABLE`, `TRAMA_CHATGPT_ISSUER`, `TRAMA_CHATGPT_CALLBACK_PORT`, `TRAMA_GROK_ISSUER`, `TRAMA_GITHUB_URL`, `TRAMA_GITHUB_API_URL` e `ANTHROPIC_BASE_URL`.

### 4.3 Decididas e ainda não implementadas

| Chave | Decisão | Forma decidida |
|---|---|---|
| `agents.<id>` | #71 (H35) | `{"command": "agy", "args": ["acp"], "env": {…}}`. `--model <id>/<modelo>` roda o turno no agente. O Trama não instala; um comando que não existe falha com o motivo. O ambiente segue a G06 (login shell limpo, sem `ANTHROPIC_API_KEY`) mais o `env` da setting. |
| `environments.<nome>` | #72, R17 e R21 | Definição nas settings da instância e do workspace. O estado fica no banco da instância: chave do host aceita, último teste e o caminho por workspace (R07). Os segredos ficam nas credenciais cifradas (`trama auth login env:<nome>`). Tipos `ssh <destino>` e `docker <container>` (R03, R10, R11). O CLI `trama env add|list|remove|path|test` grava ali. |
| `compaction.method` | H25 (M4) | `reference` (padrão) \| `jev` |
| opções do Jev | H26 (M4) | `keepThreshold` 0,5, `preserveRecentMessages` 6, `maxStateTokens` 25k, `maxRequestTokens` 30k, `truncateHeadChars` 300 e modelo `jev-latest`. Os nomes da lib estão em camelCase; nas settings, a proposta usa snake_case (seção 5). |
| hooks de `.trama` | G09 (M3b) | Valem só para turnos de provider (M4b); a forma ainda não foi definida. |

## 5. Proposta de organização das chaves JSON para o Trama

### 5.1 Princípios

1. **Os dois arquivos que já existem** continuam: `~/.trama/settings.json` (instância) e `<workspace>/.trama/settings.json` (workspace), com a mescla por chave que já está no código. Cada chave declara um escopo:
   - **instância**: vale só no arquivo da instância. O Trama recusa a chave no arquivo do workspace e diz o arquivo e a chave. São preferências da pessoa e da máquina: aparência, notificações, proxy, keymap e caminhos locais.
   - **instância e workspace**: o workspace sobrescreve. São coisas que um projeto pode querer fixar: modelo, agente, terminal, sandbox, compactação, ambientes, providers sem segredo.
   - O `.trama/` do workspace é versionado (só o `checkout.local.json` fica fora do git). Então o arquivo do workspace é compartilhado pelo time, e nada pessoal nem secreto deve ir para lá.
2. **Segredos nunca entram nas settings.** Ficam nas credenciais cifradas, como hoje (F19). A setting só aponta para eles por nome, como `env:<nome>` ou o id do provider. A referência redige segredos na leitura; o Trama nem os guarda no arquivo.
3. **Uma área por objeto de primeiro nível**, em snake_case, mantendo as chaves que já existem (`model`, `auto_resume`, `terminal.max_timeout_ms`, `sandbox.enabled` e `providers.<id>`).
4. **Schema publicado e documentado.** Um `settings.schema.json` (JSON Schema 2020-12) gerado dos tipos Rust traz descrição, tipo, valores, padrão e escopo de cada chave. Os arquivos podem referenciá-lo por `"$schema"`. O agente lê o schema antes de editar, como a operação `schema` da referência.
5. **Validação na carga, com recusa explícita.** Uma chave desconhecida ou um valor fora do enum falha com a chave e o arquivo, como o `SettingsError::Invalid` já faz, e todas as seções passam a usar `deny_unknown_fields`. Isso impede que um erro de digitação do agente passe calado.
6. **O estado de UI fica fora das settings**: largura da sidebar, providers expandidos, cards dispensados, tamanho da janela e onboarding. Vai para um `state.json` da instância, sem documentação para edição, como o `window_bounds.json` da referência.
7. **Edição pelo agente.** O agente edita o JSON pelas tools de arquivo e chama `trama settings check` (ou um `schema`/`get`/`set` no estilo da referência). Assim, o erro aparece antes do próximo turno. `get` sem caminho mostra só o que difere do padrão, e `unset` volta ao padrão, como na referência.

### 5.2 Árvore proposta

Escopo: **I** = só instância; **I+W** = instância e workspace. ✓ = já existe no Trama, ◐ = decidida e não implementada.

| Chave | Tipo e valores | Padrão | Escopo | De onde vem |
|---|---|---|---|---|
| `version` | inteiro | 1 | I+W | `StoredSettings.version` |
| **`model`** ✓ | `provider/model-id[effort=LEVEL]` | — | I+W | Trama H17 |
| **`auto_resume`** ✓ | bool | `true` | I+W | Trama D17 |
| `appearance.mode` | `system` \| `light` \| `dark` | `system` | I | `portable.appearance` |
| `appearance.light_theme`, `appearance.dark_theme` | nome de tema | tema embutido | I | `light_theme`, `dark_theme` |
| `appearance.fonts.ui_family`, `.prose_family`, `.code_family` | string ou `null` (= embutida) | `null` | I | `ui_font_family`, `font_family`, `buffer_font_family` |
| `appearance.fonts.ui_size`, `.prose_size`, `.code_size` | número (px) | 16, 15, 15 | I | `*_font_size*` |
| `appearance.fonts.ligatures` | bool | `true` | I | `ligatures` |
| `appearance.diff.colors` | `green_red` \| `blue_orange` | `green_red` | I | `diff_color_scheme` |
| `appearance.diff.signs` | bool | `false` | I | `diff_signs` |
| `appearance.thread_layout.width` | `default` \| `full` \| `custom` | `default` | I | `thread_layout.width` |
| `appearance.thread_layout.custom_width_hundredths` | inteiro ou `null` | `null` | I | idem |
| `appearance.thread_layout.constrain_wide_content`, `.centered`, `.collapse_images` | bool | `false` | I | idem |
| `composer.send_with_modifier` | bool | `true` | I | `send_message_with_modifier` |
| `composer.cursor_after_send` | `agent_response` \| `next_user_message` | `agent_response` | I | `cursor_after_send` |
| `thread.collapse_tool_activity` | bool | `false` | I | `collapse_tool_activity` |
| `thread.agent_thread_creation` | bool | `true` | I+W | `agent_thread_creation` |
| `thread.pull_request_links` | bool | `true` | I+W | `pull_request_thread_links` |
| `editor.line_numbers`, `editor.soft_wrap` | bool | `true`, `false` | I | `file_pane.*` |
| `editor.default_diff_base` | `branch` \| `uncommitted` \| `last_turn` | `branch` | I+W | `default_diff_base` |
| `sidebar.group_by`, `.sort_by`, `.owners`, `.threads_per_project`, `.subthreads_per_thread` | os enums de 2.4 | iguais à referência | I | `thread_list.*` |
| `sidebar.subthreads.{plain,reviews,merges,subagents}` | bool | `true` | I | `thread_list.subthreads` |
| `sidebar.show_tag_names`, `sidebar.show_diff_stats` | bool | ? | I | `show_thread_*` |
| `sidebar.hidden_projects` | lista de ids de projeto | `[]` | I | `thread_list.hidden_projects` |
| `models.picker.favorites`, `models.picker.hidden` | lista de `provider/model-id` | `[]` | I | `model_picker.*` (string no lugar de `{provider_id, model_id}`, como o `model` do Trama) |
| `models.fast` | `provider/model-id` ou `null` (= padrão do provider) | `null` | I+W | `model_preferences.provider_roles` ("Fast model") |
| **`providers.<id>`** ✓ | campos de 4.2, mais `models` (lista de `{id, context_window, max_output_tokens, reasoning_efforts, parallel_tool_calls, interleaved_reasoning, prompt_cache}`) e `routing.{allowed_providers, sort}` no OpenRouter | — | I+W (endereço e headers sem segredo) | `custom_providers`, `open_router_routing` |
| **`agents.<id>`** ◐ | `{command, args, env}` | — | I+W | #71 |
| `subagents.delegation` | `never` \| `on_request` \| `automatic` \| `max` | `automatic` | I+W | `subagent_delegation_level` |
| `subagents.max_per_thread`, `subagents.max_total` | inteiro; 0 pausa | 4, 8 | I | `subagent_concurrency.*` |
| `subagents.allow_parent_model_override` | bool | `true` | I+W | `subagent_defaults.*` |
| `subagents.profiles.<id>` | `{name, description, worktree, prompt, system_prompt, model, thinking, overrides.<provider>}` com os limites de 2.7 | embutidos `worker`, `scout`, `reviewer` | I+W | `subagents.profiles` |
| **`compaction.method`** ◐ | `reference` \| `jev` | `reference` | I+W | H25 |
| `compaction.jev.keep_threshold`, `.preserve_recent_messages`, `.max_state_tokens`, `.max_request_tokens`, `.truncate_head_chars`, `.model` | números e string | 0,5, 6, 25000, 30000, 300, `jev-latest` | I+W | H26 |
| **`terminal.max_timeout_ms`** ✓ | inteiro; 0 = sem limite | 0 | I+W | `maximum_terminal_timeout_ms` |
| `terminal.shell` | caminho ou `null` (= shell do sistema) | `null` | I | `default_shell`; vale para terminais interativos (M6); a tool continua no `/bin/sh` |
| **`sandbox.enabled`** ✓ | bool | `false` | I+W | `sandbox.enabled` |
| `git.new_thread_checkout` | `isolated` \| `local` | `isolated` | I+W | `new_thread_checkouts.<projeto>` (no Trama, por workspace via o arquivo do workspace) |
| `git.starting_branch` | nome de branch ou `null` (= padrão do repo) | `null` | I+W | `repository_settings.*.default_worktree_branch` |
| **`environments.<nome>`** ◐ | `{kind: "ssh" \| "docker", destination \| container, …}`; caminho por workspace e chave do host no banco, segredo nas credenciais | — | I+W | R17, R21 |
| `notifications.agent_done`, `.mentions` | bool | `true` | I | `os_notifications`, `mention_notifications` |
| `notifications.sound` | bool | `false` | I | `play_sound_when_agent_done` |
| `system.prevent_sleep` | bool | `true` | I | `prevent_system_sleep` |
| `system.proxy` | URL ou `null` | `null` | I | `proxy` |
| `system.node_path` | caminho ou `null` | `null` | I | `node_path` |
| `system.auto_update_restart` | bool | `true` | I | `automatic_update_restart` |
| `rules.personal_file` | caminho | `~/.trama/AGENTS.md` (proposta) | I | AGENTS.md pessoal |
| `mcp.enabled` | bool | `true` | I+W | `mcp_enabled` |
| `mcp.servers.<id>` | `{url, auth: "oauth" \| "bearer" \| "none", headers}`; token nas credenciais | — | I+W | servidores da conta (no Trama, sem servidor, vão para o arquivo) |
| `hooks.<evento>` | lista de comandos | — | I+W | G09 (M4b), forma em aberto |
| `keymap.bindings` | lista de `{action, context, keys}`; `keys` com 1 a 3 strokes | `[]` | I | `native.keymap` |

O que fica fora da proposta:

- **Telemetria**: o Trama não tem, então não há chave.
- **Coisas que dependem da nuvem**: `default_thread_visibility`, `account_thread_sync`, `cloud_runner_size`, `local_machine_runners`, `model_access_organizations`, Chat Mode e Roundtable.
- **Skills e regras do projeto**: seguem por caminho fixo (`~/.agents/skills`, `.agents/skills`, `AGENTS.md`…), como na referência, até alguém pedir outra coisa.

### 5.3 Exemplo de arquivo da instância

```json
{
  "$schema": "./settings.schema.json",
  "version": 1,
  "model": "anthropic/claude-opus-5.5[effort=high]",
  "appearance": { "mode": "system", "fonts": { "code_size": 14 } },
  "composer": { "send_with_modifier": true },
  "terminal": { "max_timeout_ms": 600000 },
  "sandbox": { "enabled": true },
  "providers": {
    "ollama": { "preset": "ollama" }
  },
  "agents": {
    "antigravity": { "command": "agy", "args": ["acp"] }
  },
  "environments": {
    "minha_vps": { "kind": "ssh", "destination": "deploy@vps.example.com" }
  },
  "keymap": {
    "bindings": [{ "action": "thread::CompactNow", "context": "ThreadView", "keys": "cmd-k cmd-c" }]
  }
}
```

### 5.4 Pontos para decidir antes de implementar

- Se uma chave com escopo I que aparece no workspace deve ser recusada (proposta) ou ignorada com aviso.
- Se as chaves antigas `terminal.max_timeout_ms` e `sandbox.enabled` ficam onde estão (proposta) ou passam para um bloco `tools`.
- Se o agente edita o arquivo direto, com `trama settings check` depois, ou só por uma tool `trama_settings` (`schema`/`get`/`set`/`unset`), como na referência. A tool facilita a validação e evita ler segredo; o arquivo direto é o que o Felipe pediu.
- Se `mcp.servers` entra agora ou espera o MCP do Trama.
