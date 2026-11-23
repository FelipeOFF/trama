# M5: prompt cache, redaction e uso diário por modelo (pesquisa para o grill)

Convenções: `[F]` fato lido no arquivo citado; `[I alta|média|baixa]` inferência. Caminhos do decompilado são relativos a `~/Projects/delta/decompiled/`. O app de referência também se chama "Trama" nos símbolos (`trama_app`, `trama_runner`).

Método: o `jg` falhou nas duas tentativas com erro do provider (`HTTP 402, max concurrent requests: 32`, "discovery incomplete"); a busca seguiu com `rg`/`grep`/Read e o grafo de chamadas (igualdade exata). Nada foi executado do app nem do CLI de referência.

---

## 1. Prompt cache na referência

### 1.1 Tipos e modos

- [F] O crate `anthropic` tem `CacheControl { type, ttl }` (`__mut_serde_json/ser/Serializer__mut_alloc_cc4db322bb1ac55d_/vec/Vec_u8____03185990.c`, campos `"type"`, `"ttl"`), `CacheControlType` com o único valor `"ephemeral"` (`_str_anthropic/CacheControlType__031ef654.c`) e `Option<CacheTtl>` com `"5m"` e `"1h"` (`_str_core/option/Option_anthropic_dcca88fd66b1b1d2_/CacheTtl___031ed1c4.c`).
- [F] `StreamingRequest` serializa um `cache_control` no topo do request, ao lado de `system`, `tools`, `messages`, `context_management` e `speed` (`…/vec/Vec_u8____0334da08.c`). É o cache automático da Anthropic (marcador no topo).
- [F] Setting por modelo de provider custom: `trama_settings::AnthropicPromptCacheMode`, gravado como `"anthropic_prompt_cache"` (`_trama_settings/AnthropicPromptCacheMode__0603f148.c:24`), com os valores `disabled`, `explicit`, `automatic` (`_str_trama_settings/AnthropicPromptCacheMode__060a0694.c`). Há um dropdown na tela do modelo custom (`__trama_settings_ui/components/SettingsDropdown_…AnthropicPromptCacheMode…`).
- [F] Textos da UI (só pelos docs, sem dump de strings no repositório): `LLM-INTEGRATION.md:33-36` cita "Automatic — Trama sends no prompt-cache markers.", "custom-model-prompt-cache — Trama marks explicit conversation cache points with a 5 minute lifetime." e "custom-model-prompt-cache-focus — Provider must support 1-hour cache lifetime (cache control top-level)". `docs/research/settings-reference.md:159` traduz como `disabled` | `explicit` (5 min) | `automatic` (top-level, 1 h). Os dois documentos divergem no rótulo "Automatic" (sem marcadores × top-level 1 h). [I média] A divergência é de rótulo da UI; o código tem três modos: nenhum, explícito e top-level.

### 1.2 Onde os breakpoints entram (Anthropic)

- [F] `anthropic::completion::into_anthropic` recebe o modo no 8º argumento (`param_8`, `_misc/into_anthropic_070ca388.c:24-26`).
  - Modo 1: o último bloco de conteúdo de cada mensagem com a flag `cache` de `LanguageModelRequestMessage` ganha `cache_control` (`:1058-1090`). [I média] O valor gravado (`'\x02'`) é o `CacheControl` sem `ttl`, ou seja, 5 min.
  - Modo 2: se alguma mensagem tem a flag `cache` (`:292`, `:1172`), o `system` vira bloco com `cache_control` (`:1185-1200`), a última tool ganha `cache_control` (`:1219-1221`) e o `cache_control` do topo é preenchido (`:1345-1348`). [I média] System e tools com `ttl` de 1 h; o topo sem `ttl`.
  - Modo 0: nada é marcado.
- [F] O provider Anthropic embutido sempre chama `into_anthropic` com modo 2 (`_misc/into_anthropic_request_031c6eac.c:74-76`, argumento literal `2`). [I alta] O modo do custom só vale para os providers custom compatíveis com a Messages API.
- Não encontrado: a regra que escolhe quais mensagens ganham a flag `cache` (quantos breakpoints de conversa). O número de breakpoints do request é medido na telemetria (`cache_breakpoint_count`, §1.4), mas a regra não foi decodificada. O limite da API (4 breakpoints) não aparece como constante.
- [F] `PrefixMismatchBehavior` (`drop_block`) e `ThinkingBlockBinding` são do beta `thinking-binding-controls` (`_anthropic/PrefixMismatchBehavior__023a0874.c`; `docs/research/m3-reference-auth-transports.md:440`). Tratam do thinking quando o prefixo muda, não do cache em si.

### 1.3 Outros providers

- OpenAI (Responses): [F] `LanguageModelRequest` tem o campo `prompt_cache_key` (`…/vec/Vec_u8____02e0e23c.c`, `…02e0e118.c`). [I alta] O request da Responses serializa uma `Option<String>` com chave de 16 caracteres entre `tool_choice`/`tools` e `reasoning` (`…/vec/Vec_u8____030d7400.c:143-145`, `&DAT_109989fc0,0x10`), que é o `prompt_cache_key`. Não encontrado: qual valor vai (id da thread? da sessão?).
- OpenRouter: [F] `into_open_router_request` injeta `"cache_control"` com `"ephemeral"` no JSON (`_misc/into_open_router_request_031c33c8.c:1659`, `:1696`).
- Gemini: não encontrado. Nenhuma referência a `cachedContent`/`cached_content` no decompilado (busca `rg` sem resultado). [I alta] O Gemini fica com o cache implícito, e só a contagem lida conta.
- Chat Completions: [F] o uso lê `prompt_tokens_details.cached` e `cache_write_tokens` (`docs/research/m3-reference-auth-transports.md:278`). Sem marcadores.
- Setting que liga ou desliga o cache nos providers embutidos: não encontrada. Só o modo por modelo custom.

### 1.4 Medição e detecção de quebra de cache

- [F] Uso por request: input, output, `cache_creation_input` e `cache_read_input` (Anthropic, com soma das `usage.iterations`), emitidos como `UsageUpdate` (`docs/research/m3-reference-llm.md:280-284`).
- [F] **Há detecção de quebra de cache**, no módulo `trama_runner::prompt_cache`:
  - `PromptCacheState::{begin_request, record_baseline, discard_request, inherit_parent_predecessor, clear_predecessor_for_unattributable_request}` (`_misc/begin_request_02eb8708.c`, `record_baseline_02eb89fc.c`, `discard_request_02eb897c.c`, `inherit_parent_predecessor_02eb8a44.c`, `clear_predecessor_for_unattributable_request_02eb8c38.c`). O `inherit_parent_predecessor` é chamado por `run_turn` (grafo, `_misc/run_turn_02d09618.c`): uma sub-thread herda o request anterior da mãe como base.
  - Cada request gera um `PromptCacheFingerprint` (parâmetros, tools, seções do system prompt, hash por mensagem). `compare_with_predecessor` (`_misc/compare_with_predecessor_02eb8cac.c`) devolve:
    - os parâmetros que mudaram (lista de `PromptCacheParameter`, 7 tipos, `:82-191`);
    - as tools adicionadas, removidas e mudadas (`:198-285`) e se a ordem mudou (`:361-364`);
    - as seções do system prompt adicionadas, removidas e mudadas (`PromptCacheSystemSectionChange`, `:368-438`). A ordem das seções é a chave do fingerprint (`docs/research/m4-reference-runtime.md:179`);
    - o tipo de mudança nas mensagens pelo prefixo comum de hashes (`:439-599`).
  - `turn::agent_prompt_cache_event` (`_misc/agent_prompt_cache_event_02f4a364.c`) monta um evento de telemetria "Agent Prompt Cache" (`:1370-1377`) com 31 propriedades: `thread_id`, `cache_schema_version`, `round_number`, `fingerprint_available`, `comparison_available`, `predecessor_thread_relationship` (`same_thread` | `parent_thread`, `:781-783`), `changed_parameters`, `tool_definition_changes`, `tool_order_changed`, `system_section_changes`, `message_change` (`appended` | `edited` | `truncated` | `inserted` | `replaced`, `:436-496`), `message_change_start_index`, `removed_message_count`, `added_message_count`, `changed_message_count`, `image_presence_changed`, `cache_breakpoint_count`, `predecessor_baseline_input_tokens`, `predecessor_baseline_kind` (`observed_cache_activity` | `inferred_from_prompt_tokens`, `:1017-1019`), `expected_cache_read_input_tokens`, `cache_read_shortfall_input_tokens`, `input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens` e `milliseconds_since_predecessor_request_started` (`:1124-1156`). Os nomes saem dos símbolos `s_…_10a01…` do mesmo arquivo.
  - [F] O evento vai só para a telemetria: `PromptCacheRoundReport::emit` → `trama_telemetry::emit_flexible_event` → `Telemetry::ingest_event_for_batch` (`__trama_runner/turn/PromptCacheRoundReport_/emit/_closure_0___02c48694.c`). Um `PromptCacheRoundReport` descartado emite com `"canceled"` (`_trama_runner/turn/PromptCacheRoundReport__02c87e14.c:69-74`).
  - [I alta] Não é mostrado na UI nem gravado no banco local: os únicos callers de `agent_prompt_cache_event` são o `emit` e ele mesmo (grafo). Não há alerta para a pessoa.
- [F] O modo headless (`eval run`) imprime no `RunSummary` os tokens com `cache_efficiency` (`docs/research/m4-reference-runtime.md:52`).

---

## 2. Redaction na referência

### 2.1 O que é redigido

- [F] `redaction::SecretSet` junta:
  - os valores dos arquivos de credencial globais (AWS, Claude, Codex, Docker, Gemini, Fly, Firebase, mkcert…, `redaction::global_secrets::*`), que também resolvem `${VAR}`/`$VAR` dentro de configs de MCP de outras ferramentas;
  - um watcher dos segredos do checkout (`checkout_secrets::watch_checkout_secrets`, inclusive `mise.toml`);
  - padrões conhecidos com `(?P<secret>…)` (`str@0xb3ade92`);
  - as variáveis de ambiente dos runners, as `api_key` dos providers e os headers dos providers custom (`refresh_environment_redactions`).
  Fontes: `docs/research/m4-reference-tools-deep.md:119-124`, `docs/research/m4b-reference-vault.md:86-110`.
- [F] Heurística de nome: `redaction::is_secret_name` (palavras `key`, `token`, `secret`, `password`, `auth`, `credential`, `private`, `access`, `authorization`…, `_misc/is_secret_name_072191ec.c:31-107`). Uma segunda, do Zed: `util::redact::should_redact` testa se o nome termina em `KEY`, `TOKEN`, `PASSWORD`, `SECRET`, `PASS`, `CREDENTIALS` ou `LICENSE` (`_misc/should_redact_083cfac4.c:8-47`), usada por `util::redact::redact_command` para trocar valores de env num comando logado (`_misc/redact_command_083cfc04.c`, símbolo `s____REDACTED___`).
- [F] Paths: `trama_common::error_report::redact_paths` troca trechos por um marcador `redacted` com regex (`_misc/redact_paths_04ee6678.c:102-128`, símbolo `s__redacted__`), junto com `ErrorReport::redacted_message` e `sentry_event::redacted_metadata` (`_misc/redacted_message_04f0b580.c`, `redacted_metadata_04f12ea4.c`). [I alta] É redação do relatório de erro/Sentry, não do transcript. Não encontrado: redação do home no transcript.

### 2.2 Onde é aplicada

- [F] Texto do agente no stream: `Thread::push_agent_text` depois de `SecretSet::redact_chunk` (`docs/research/m4-reference-runtime.md:231`).
- [F] Saída de terminal: `redact_terminal_from_update`; saídas de tool: `redact_secrets_from` (closure #50 de `run_rounds`); terminais em segundo plano: `BackgroundTerminalOutputStore::set_secret_set` e `read_with_secret_set` (`_misc/read_with_secret_set_041e649c.c`). Regiões de buffer: `tools::BufferRegion::record_redaction_matches` (`_misc/record_redaction_matches_041ef59c.c`).
- [F] Tool de settings: `redact_custom_provider_secrets` troca `api_key` e headers por `[REDACTED]`, e `contains_redaction_marker` impede gravar o marcador de volta (`docs/research/m4b-reference-vault.md:131-132`).
- [F] ACP: log da conexão com `headers` e `env` dos `mcpServers` como `[REDACTED]`; `agent_client_protocol::util::redact_env_and_header_values` (`_misc/redact_env_and_header_values_049d8ec4.c`); no harness ACP, `acp_harness::redact_plan` e `redact_notice` (`_misc/redact_plan_027e4468.c`, `redact_notice_027e576c.c`).
- [F] Editor: `Grammar::with_redaction_query` (`_misc/with_redaction_query_0643fed0.c`), a redação de valores em buffers do Zed (como `.env`). [I alta] É da UI do editor, não do transcript.
- Não encontrado: o texto que substitui o valor no request ao modelo (já registrado em `m4b-reference-vault.md:127`). Também não encontrado: redação específica em export ou sync além do stub replicado (abaixo).

### 2.3 Formato, reversibilidade e settings

- [F] No transcript, a ocorrência vira um `RedactionStub { range, value_id, value_offset }`, sem o texto do segredo, num mapa replicado com a thread (`ThreadData::insert_redactions`, `_misc/insert_redactions_06fc1cd8.c`; `m4b-reference-vault.md:124-125`).
- [F] Na tela, `********` com a ação "Unredact"; a UI tem `redaction-pill` e `redaction-menu-placement` (`_misc/format_redaction_04e89ae0.c`). É reversível nesta máquina (`Thread::unredact_values`, `SecretSet::unredact`), com o aviso "Stop redacting this value on this computer. The text will be visible to collaborators and models. This cannot be undone." A lista `unredacted_values` fica no estado do workspace (`m4b-reference-vault.md:116-126`).
- [F] Marcadores: `[REDACTED]` na tool de settings e no log ACP; `********` na UI.
- [F] Setting: só o "Redact in Threads" por variável de runner (`native.runners.env`). O padrão dessa caixa não foi achado (`m4b-reference-vault.md:191`). Não há setting para padrões, para ligar ou desligar a redação global, nem para os arquivos de credencial lidos.

---

## 3. Uso diário por modelo na referência

### 3.1 Persistência

- [F] `trama_app::model_usage::initialize_usage_schema` cria, com a versão `model_usage_schema_version = 1` em `app_meta` (`_misc/initialize_usage_schema_0044bf00.c:23-44`):
  - `app_model_usage_daily (day, access_provider, model_provider, model, pricing_tier, request_count, input_tokens, output_tokens, cache_write_tokens, cache_read_tokens, cache_write_request_count)`, PK `(day, access_provider, model_provider, model, pricing_tier)`, `WITHOUT ROWID`, com `CHECK >= 0` em cada contador (`:35`);
  - `app_model_usage_state (singleton = 0, tracking_since_ms, last_pruned_day)` (`:40`).
- [F] Gravação por upsert que soma os contadores (`insert_usage_bucket`, `_misc/insert_usage_bucket_0044b5a0.c:229`). O `day` é `floor(timestamp_ms / 86_400_000)` (`:102`), ou seja, **dia UTC** (dia da época).
- [F] Retenção: `update_usage_state` apaga `day < hoje − 89`, no máximo uma vez por dia (`last_pruned_day`), e guarda `tracking_since_ms = MIN(...)` (`_misc/update_usage_state_0044ad08.c:27`, `:61-69`, `:106`). São 90 dias.
- [F] Granularidade: dia × provider de acesso (por onde a conta paga) × provider do modelo × modelo × faixa de preço. Não há thread, workspace nem custo gravado: o custo é calculado na leitura.

### 3.2 O que é contado e quando

- [F] Por request: `request_count`, tokens de entrada, saída, gravação e leitura de cache, e `cache_write_request_count` (quantos requests gravaram cache) (`insert_usage_bucket:173-188`).
- [F] Quem grava: `ModelUsageStore::record_if_allowed` e `record_claude_acp_if_allowed`, em segundo plano (`_misc/_closure_0__016e23e0.c`, `_closure_0__008ed2a4.c`), alimentados por `ThreadTurnObserver::record_model_request_usage` e `turn::log_request_usage` do runner (`docs/research/m3-reference-llm.md:284`).
- [F] `should_record_usage(enabled, access_provider)` só aceita estes providers de acesso: `zed.dev`, `opencode`, `claude-acp`, `opencode-go`, `x_ai-subscribed` e `openai-subscribed` (`_misc/should_record_usage_0044bdb8.c:17-63`, comparação por bytes). [I média] Só o uso por assinatura (onde a pessoa não vê o custo por token) é registrado; chave de API não entra. [I média] O primeiro argumento é a flag de staff (abaixo).
- [F] Turno do Claude Agent (ACP): `ModelUsageBucket::from_claude_acp` grava provider de acesso `claude-acp`, faixa `standard` e o nome do modelo sem o sufixo `[...]` (como `[1m]`), no dia UTC (`_misc/from_claude_acp_0042abf0.c:31-102`).

### 3.3 Preços

- [F] Preços embutidos: `model_usage::seed_prices`, `vendor_prices::seed_prices` e `opencode_prices::seed_prices` (`_misc/seed_prices_00447710.c`, `seed_prices_017d4518.c`, `seed_prices_017d4ff8.c`). Cada preço tem vendor, modelo, faixa (`standard`, `long context`, `short context`, `fast`), data de início (`NaiveDate::from_ymd_opt`, por exemplo 2026-10-02) e URL de fonte com "verified <data>" (`seed_prices_017d4518.c:56-66`). Por milhão de tokens: entrada, leitura de cache, gravação de cache e saída. Ex.: `claude-opus-4-8` 5 / 0,5 / 6,25 / 25 (`seed_prices_00447710.c:611-614`), a gravação pelo preço de 5 min (1,25×).
- [F] `ModelUsageSnapshot::estimate` calcula o custo na leitura, escolhendo o preço vigente no dia e a faixa, com casos especiais (contexto longo, `fast`, OpenCode e DeepSeek) e marca quando a faixa é aproximada (`_misc/estimate_0043149c.c:82-416`).

### 3.4 Onde aparece

- [F] Página `usage_window::UsageSettingsPage` na janela de settings (ação `OpenUsage`, `settings_window::refresh_open_usage`): gráfico diário (`render_daily_chart`, `DailyBar`), tabela por modelo (`ModelBreakdown`, `render_breakdown` com coluna "Cost"), preços (`render_pricing`, `price_row`, `format_token_price`), resumo de custo (`render_cost_summary`, `format_cost_estimate`), qualidade da estimativa (`render_cost_quality`: "Unpriced", "0.0%", "N requests have approximate tier…", `_misc/render_cost_quality_00424884.c:142-229`) e o botão de apagar (`clear_usage`).
- [F] Período: `range_start_ms(n)` = hoje UTC − (n−1) dias, com `Utc::now` (`_misc/range_start_ms_0044d0d4.c:14-41`); datas em `%Y-%m-%d` UTC (`format_utc_date`, `_misc/format_utc_date_0044d1f4.c:71`).
- [F] A página é "Usage (staff only)" (`docs/research/settings-reference.md:286`, `:330`). [I média] Para quem não é staff, nem a tela nem a gravação existem.
- [F] Por thread, separado da tabela diária: `token_usage_totals` alimenta o medidor de contexto, e `Thread::acp_costs` (mapa moeda → valor) mostra "… spent so far" (`_misc/context_usage_description_03583e28.c:109-177`).
- Não encontrado: comando de CLI de uso (`cli-help.txt` só tem `thread list` com "cached search metadata").

---

## 4. Estado atual do Trama

### 4.1 Prompt cache

- [F] O `trama-llm` não manda marcador de cache: nenhuma ocorrência de `cache_control`, `prompt_cache` ou `ephemeral` em `crates/*/src`.
- [F] Lê o uso de cache de todos os providers:
  - Anthropic: `cache_creation_input_tokens` e `cache_read_input_tokens`, com `iterations` (`crates/trama-llm/src/anthropic/events.rs:134-203`);
  - Responses: `input_tokens_details.cached_tokens` e `cache_write_tokens` (`crates/trama-llm/src/openai/events.rs:153-175`);
  - Chat Completions: `crates/trama-llm/src/chat/events.rs:94-113`;
  - Gemini: `cachedContentTokenCount`, sem gravação (`crates/trama-llm/src/gemini/events.rs:158-196`).
  A entrada fica sem os tokens de cache, nos quatro campos da D27.
- [F] Nenhuma setting de cache em `docs/settings.md`. O `providers.<id>.models[].prompt_cache` é só proposta (`docs/research/settings-reference.md:425`).
- Não há fingerprint nem detecção de quebra.

### 4.2 Redaction

- [F] `crates/trama-core/src/redaction.rs`:
  - `Redactions`, compartilhado, troca cada segredo do cofre por `[redacted:NOME]`;
  - `Unnamed` troca valores sem nome, como as credenciais dos providers, por `REDACTED = "[redacted]"` (`:23`, `:127-167`);
  - `MIN_LENGTH = 8` (`:20`);
  - o raciocínio assinado ou cifrado fica como veio (`:94-97`, `:262`).
  O doc do módulo diz: "A redação ampla do transcript, com os padrões de token conhecidos, fica para o M5." (`:4-5`).
- [F] Onde já aplica:
  - no banco, em cada escrita de prompt, mensagem, resposta, pedido de enviar agora e página de saída longa (`crates/trama-db/src/db.rs:99-114`, `Bridge::open` em `crates/trama-runtime/src/bridge.rs:28-42`); o que já estava gravado fica como está;
  - nos avisos de hook (`crates/trama-runtime/src/hooks.rs:511`, `:597`, `:734`);
  - nos avisos de mudança de settings, também com as credenciais do ambiente (`crates/trama-runtime/src/secrets/mod.rs:350-359`, I72);
  - no stdout/stderr dos hooks, com as credenciais (`Unnamed`, `crates/trama-runtime/src/hooks.rs:68-73`, `crates/trama-hooks/src/engine.rs:201`, `background.rs:86`);
  - na `trama_settings` (`[redacted]`, `crates/trama-runtime/src/tools/trama_settings.rs:37`, `:497-590`, H55).
  O conjunto é refeito a partir do cofre (`secrets/mod.rs:550-562`, `:627-629`).
- [I alta] O texto que o `trama run` escreve no stdout enquanto o stream chega (H06) não passa pela redação: só o banco redige. Não confirmei se uma rodada seguinte do mesmo turno monta o request do banco (redigido) ou da memória.
- [F] Não há padrões de token (regex), nem leitura de arquivos de credencial globais (`~/.aws`, `~/.codex`…), nem watcher de `.env` do checkout, nem "desredigir".
- Setting existente: `secrets.<NOME>.redact` (bool, padrão `true`; `docs/settings.md:282`).

### 4.3 Uso

- [F] `turns` guarda `input_tokens`, `output_tokens`, `cache_read_tokens` e `cache_write_tokens` por turno (`crates/trama-db/migrations/0004_turns.sql`). O valor é a soma das rodadas do turno (`crates/trama-runtime/src/provider_turn.rs:521-533`), e o retry soma (F32).
- [F] Não há contagem de requests, tabela diária, preço nem custo. Só o catálogo do OpenCode lê `cost`, para achar modelos grátis (`crates/trama-llm/src/opencode/catalog.rs:114-167`). O ACP traz `ExternalEvent::Usage { used, size, cost }` (`crates/trama-core/src/external/`), que é contexto e não tokens do turno (`docs/research/m4-trama-seams.md:231-232`).
- [F] Lacuna conhecida: `hit_usage_limit` grava `usage = None` ao entrar em `waiting` (`docs/research/m4-trama-seams.md:114-115`; `crates/trama-db/src/limits.rs:18-27`).
- [I média] Os pedidos auxiliares (título H19, compactação, Jev) não entram no uso do turno.

### 4.4 Migration

- [F] A última é `0020_thread_settings.sql`. Nenhuma branch local tem migration `0021`+ (conferido com `git ls-tree` em todas as branches). **A próxima livre é a 0021.**

---

## 5. Decisões anteriores que tocam o M5

| Id | Texto (resumo fiel) | Fonte |
|---|---|---|
| D27 `turn-record` | O turno guarda modelo (provider e modelo) e uso de tokens: entrada, saída, leitura e escrita de cache. | `docs/grill/m1-grill-with-docs.md:60` |
| F12 `tokens` | Uso do stream nos 4 campos da D27, cada valor novo substitui o anterior; contagem remota (`count_tokens`, 20 s) e estimativa local (bytes/4). | `docs/grill/m3-grill-with-docs.md:22` |
| F32 `retry-usage` | O uso da tentativa que falhou soma ao uso do turno, "para o custo refletir o que o provider cobrou". | `m3-grill-with-docs.md:92` |
| F07 `cancel` | O cancelado termina com o uso informado até ali. | `m3-grill-with-docs.md:17` |
| G03 / m3b-spec 27 | O ACP traz uso de contexto e custo da sessão como evento externo; "quero ver o uso de contexto e o custo da sessão que o agente informa". | `m3-grill-with-docs.md:60`; `docs/specs/m3b-spec.md:47` |
| H06 `cli-output` | `--json` imprime no fim o uso do turno. | `docs/grill/m4-grill-with-docs.md:21` |
| H45 / H55 | `trama_settings` redige `args` dos agentes e `usuário:senha` de URL; o `set` recusa o placeholder. | `m4-grill-with-docs.md:89`, `:99` |
| I19 `hook-notices` | O que muda o turno vira entrada redigida no transcript. | `docs/grill/m4b-grill-with-docs.md:36` |
| I51 `secret-vault` | Cofre com nome; os segredos "são redigidos nas threads por padrão, com opção por segredo". | `m4b-grill-with-docs.md:89` |
| I57 `vault-metadata` | `secrets.<NOME>` guarda descrição, redação e workspaces liberados. | `m4b-grill-with-docs.md:102` |
| I72 `notice-shows-args` | No aviso de settings, só os segredos conhecidos (cofre, ambiente, credenciais) viram `[redacted:NOME]`; a `trama_settings` continua redigindo `env` e `args` inteiros. | `m4b-grill-with-docs.md:124` |
| Escopo M3a | "Prompt cache e redaction: M5." | `docs/specs/m3a-spec.md:248` |
| Escopo de fases | Compactação e subagentes ficam fora de M1–M5 "por desenho". | `docs/grill-record.md:63` |
| Código | "A redação ampla do transcript, com os padrões de token conhecidos, fica para o M5." | `crates/trama-core/src/redaction.rs:4-5` |
| Regra do projeto | Toda configuração vai para os JSON de settings, documentada no mesmo commit. | `CLAUDE.md` (Settings) |

Não há decisão anterior sobre marcadores de cache, TTL, preços, tabela diária ou fuso do "dia".

---

## Lacunas para o grill

1. Qual regra escolhe as mensagens com a flag `cache` na referência (quantos breakpoints de conversa).
2. O valor do `prompt_cache_key` da OpenAI.
3. O `ttl` exato em cada ponto (a codificação do `Option<CacheTtl>` foi inferida pelos bytes).
4. Se `should_record_usage` depende de `is_staff`.
5. O texto que substitui o segredo no request ao modelo na referência.

---

## 6. Contagem de uso (complemento)

Caminhos da referência relativos a `~/Projects/delta/decompiled/`. Os do Trama são de `main` em `0ec3886`.

### 6.1 Pedidos auxiliares (título, compactação)

- [F] O evento gravado é `trama_runner::turn::ModelRequestUsage`. Ele tem três strings (provider de acesso, provider do modelo, modelo), `timestamp_ms`, quatro contadores e uma flag `fast`. Não tem campo de propósito. `request_count` é sempre 1 por evento (`_misc/from_0045cb00.c:37-46`, `:244-262`).
- [F] Só o `TurnRunner::report_model_request_usage` → `ThreadTurnObserver::record_model_request_usage` produz esse evento, como variante 6 de um evento do observer (`_misc/record_model_request_usage_02f52434.c:44-49`, `_misc/_closure_0__01e5e6cc.c:63`). O app grava pelo `record_if_allowed`, chamado só em `NativeThreadView::new_with_remote_runner_session` (`_misc/_closure_40__017381f4.c:426`, `_misc/_closure_0__00b241d4.c:241`). Antes de gravar, o app confere o estado da `CloudSession` (`== 3`, `:287-302`).
- [I média] O título (`ThreadView::summarize`) não grava: nenhum código de `thread_view` referencia `model_usage`, porque a busca por `ModelUsageStore|ModelUsageBucket|record_in_background` só achou model_usage, usage_window e os dois callers acima.
- Não encontrado: se `compact_with_model` e `run_summary_attempt` (dentro do `TurnRunner`) chamam `report_model_request_usage`. A função de poll que faz essa chamada não está no decompilado.
- [F] O `log_request_usage` só registra no log a taxa de leitura de cache (≥ 0,5 / ≥ 0,9). Ele não grava nada (`_misc/log_request_usage_02f48fb4.c:41-60`).

### 6.2 ACP

- [F] O uso vem do `_meta` de uma `StateUpdate` v2. O código lê a chave `_meta` (5 bytes) e, dentro dela, uma chave de 11 bytes cujo texto não resolvi. O conteúdo é desserializado como `Vec<ModelTokenUsage { model, token_count }>` e filtrado (`_misc/reported_in_027ecd34.c:17-62`; campos em `__acp_harness/ModelTokenUsage_as_serde_core_*/…/__Visitor__02a70110.c:61,124`). Isso só acontece na transição de estado da sessão ("ACP session of thread went from …"), e o resultado vai como `SessionReport` para um canal (`_misc/_shim_vtable_0__028e7848.c:1242-1262`).
- [F] Quem grava é `claude_agent::init::{closure#5}`, com `record_claude_acp_if_allowed`. O dia gravado é o `Utc::now` do relatório, não a hora do request, e o callback lê a feature flag (`_misc/_closure_5__008f4a4c.c:111-113`, `:174`).
- [I alta] Isso vale só para o Claude Agent. `usage_update` (contexto e `session_costs` em moeda) não entra na tabela diária.

#### 6.2.1 A chave do `_meta` e as colunas (complemento do #107)

Lido no binário (`nm`, `dd`, `otool -tV`) e no decompilado, sem rodar o app.

- [F] A chave de 5 bytes não é `_meta`, é `quota`, e a de 11 bytes é `model_usage`: os dois literais ficam lado a lado no binário (`quota` seguido de `model_usage`), e `reported_in_027ecd34.c:26-29` faz `get("quota", 5)` no mapa do `StateUpdate` e depois `index_into("model_usage", 0xb)`. O caminho é `_meta.quota.model_usage`; que o mapa lido seja o `_meta` é [I alta].
- [F] `token_count` não é um número: é uma struct com `inputTokens`, `outputTokens`, `cachedInputTokens` e `cachedWriteTokens`, todos `u64`, opcionais e 0 quando faltam (`__acp_harness/TokenCount_…/__Visitor__02a704a0.c:57-158`). Em `ModelTokenUsage`, `model` e `token_count` são obrigatórios (`__Visitor__02a70110.c:196,213`).
- [F] A referência distribui um para um, sem soma: `ModelUsageBucket::from_claude_acp` (`_misc/from_claude_acp_0042abf0.c:84-108`, chamado de `from_iter_00ce8c74.c:85`) põe `inputTokens` na entrada, `outputTokens` na saída, `cachedWriteTokens` na gravação e `cachedInputTokens` na leitura de cache. Que as duas últimas posições sejam gravação e leitura sai do `From<ModelRequestUsage>` (`from_0045cb00.c:255-258`) [I alta]. O bucket do ACP grava 0 requests, o provider do modelo fixo `anthropic`, o de acesso fixo `claude-acp` e a faixa `standard` [F].
- [F] O filtro descarta o item cujo `model` está vazio ou tem um caractere de controle; não olha os contadores, e um item com zero tokens passa. A leitura só acontece quando a sessão passa para `idle` vindo de outro estado, e só com a lista não vazia (`_shim_vtable_0__028e7848.c:1176-1262`).
- [F] O nome do modelo perde só um sufixo `[...]` final, cortado no último `[` (`from_claude_acp_0042abf0.c:33-55`).
- **No Trama (#107):** como a referência separa as colunas, o Trama lê `_meta.quota.model_usage` do `idle` que fecha o turno, com as quatro colunas um para um, e a gravação de cache conta como 5 min, com o custo marcado como estimativa (J41). Diverge da referência, de propósito, em: um registro por modelo conta 1 request; o provider de acesso é o agente, e o do modelo é o vendor quando o catálogo embutido reconhece o modelo, senão o agente (J25); o mesmo caminho vale para qualquer agente ACP e, no v1, para o `_meta` da resposta do `session/prompt` (derivada). O `usage` do fim do prompt só conta sem a lista, no modelo do turno, com o raciocínio (`thoughtTokens`) somado à saída (derivada).

### 6.3 e 6.4 Limite de uso, retry, erro e cancelamento na referência

- Não encontrado: nenhuma das quatro coisas aparece no decompilado. Não achei função `hit_usage_limit` nem o ponto em que o `TurnRunner` emite o evento, então não sei se um request com limite, erro ou cancelamento grava uso parcial, nem se um retry conta duas vezes. Como cada evento vale 1 request, um retry que emita evento conta duas vezes por construção [I baixa].

### 6.5 Trama

- [F] A lacuna do `hit_usage_limit` foi corrigida no caminho do runtime. `Db::hit_usage_limit` ainda grava `usage = None` (`crates/trama-db/src/limits.rs:18-29`), mas só os testes de `trama-db` o chamam. O runtime usa `wait_for_limit` → `Db::pause_turn(…, usage, …)` (`crates/trama-runtime/src/provider_turn.rs:426-439`, `crates/trama-db/src/limits.rs:35-52`).
- [F] Os tokens por turno são gravados assim:
  - a compactação soma com `usage = added(usage, prepared.usage)` (`provider_turn.rs:172`; `compaction/mod.rs:302`);
  - cada rodada soma com `usage = added(usage, round.usage())` (`provider_turn.rs:188`);
  - o turno fecha com `close_turn(…, usage, …)` (`:504-518`).
- [F] Retry: a tentativa descartada continua no uso (`Partial::discard`, `crates/trama-llm/src/content.rs:16`, `:41-46`), sem contar duas vezes.
- [F] Cancelamento: a rodada guarda o último `Usage` (`round.rs:198`, `:291`) e o turno fecha com ele.
- [F] Se `end?` falha em `provider_turn.rs:189`, o uso já somado não é gravado.
- [F] Perdem o uso:
  - o título e o modelo de hook: `auxiliary::answer` descarta `end.usage` (`crates/trama-runtime/src/auxiliary.rs:76-94`; chamado em `thread_title.rs:281` e `hook_model.rs:102`);
  - o turno ACP, que fecha sem uso (`acp_turn.rs:238-240`, `reply.rs:88`).

## 7. Settings em disco e ida e volta do segredo (complemento da spec)

### 7.1 Onde a referência guarda settings e estado

- [F] As settings são um documento JSON da conta, com chaves snake_case em todos os níveis (`code_font_size_px`, `native.prevent_system_sleep`), cifrado na nuvem, com cache local em `~/Library/Application Support/delta/user_<id>/settings.json` (bloco `boot` em claro e `secure` cifrado, `CachedSettingsDocument`). O `settings.json` da raiz é o legado, migrado na carga. Não há arquivo de settings editável: o agente edita pela tool de settings, e o prompt diz "Do not read or edit settings through terminal commands or file tools".
- [F] O estado fica no SQLite `user_<id>/data.sqlite` (TramaDB, tabelas snake_case), e há arquivos de estado como `window_bounds.json` e `installation_record.json`. Setting e estado ficam separados.
- [F] O `delta.log` é só o log de diagnóstico da sessão: `SessionLog::rotate` troca para `delta.log.old` a cada abertura e acima de 64 MiB (`_misc/rotate_001df1dc.c:34-110`, `_misc/write_001f7654.c:15-24`). O plist do app não guarda setting do app (`will_finish_launching_0196e898.c:18-55`).
- Só os nomes dos arquivos em `~/Library` foram listados; o conteúdo não foi lido.

### 7.2 O que o modelo recebe no lugar do segredo

- [F] O segredo vira o literal `[REDACTED]` no texto do buffer da thread, com os `\n` de dentro mantidos (`SecretSet::redact_matches`, closure 4, `RedactionMatch______07229574.c:96-127`), e o `RedactionStub` aponta para esse trecho sem guardar o valor. Só `unredact_values`, a pill da UI e o terminal inline leem o valor (`SecretSet::value`); nenhum código de request lê. [I média-alta] O modelo recebe `[REDACTED]`.
- [F] Não há reexpansão nem erro quando o modelo devolve `[REDACTED]` numa tool: a constante só aparece na tool de settings (`contains_redaction_marker`), no terminal inline e no `unredact_values`. O marcador passa literal.
- [I média] A estratégia é dar a credencial ao processo por fora do contexto: o env dos runners ("Redact in Threads", só Cloud Runner), a `api_key` e os headers postos no request pelo app, o bearer de MCP no relay e os arquivos de credencial que as CLIs leem sozinhas. O marcador é anônimo, então o modelo não tem como citar um segredo. Não achei instrução ao modelo sobre `[REDACTED]` ou `$VAR`.
