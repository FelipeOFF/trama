# M3 — Autenticação, ACP e transportes no app de referência

Data: 2026-11-17

Escopo: comportamento observável no binário analisado em `~/Projects/delta/`. A ADR 0001 vale aqui também: o binário é referência de comportamento, não de estrutura. Estas notas complementam `m3-reference-llm.md` (retry, categorias de erro, SSE da Anthropic, cancelamento, tokens, stack) e `~/Projects/delta/LLM-INTEGRATION.md`, e não repetem o que já está nesses dois arquivos.

Convenções:

- Caminhos de evidência são relativos a `~/Projects/delta/decompiled/`, no formato `arquivo:linha — símbolo`.
- `delta-app@0x…` é um endereço de string ou de código lido direto em `/Applications/Delta.app/Contents/MacOS/delta-app`, só leitura. Usei isso para resolver os `DAT_…`/`s_…` que o Ghidra deixou sem texto (mapeamento `offset = addr − 0x100000000`) e, em três pontos, para desmontar jump tables com `objdump`.
- No corpus, `*Trama` corresponde a `*Delta`, como antes. Há também uma segunda substituição: `jamal` no corpus corresponde a `zed` no binário (`originator: "jamal"` tem tamanho 3, e `x-jamal-expired-token` é `x-zed-expired-token`). Abaixo cito os valores como aparecem no corpus e indico o valor real quando isso importa.
- `jg` não serviu neste corpus: devolveu "0 relevant files; discovery incomplete" (resource_limit) na raiz e um único arquivo irrelevante numa subárvore. A busca foi feita com um índice de nomes (`name-index.tsv` no scratchpad), `rg` e o grafo de chamadas.

---

## 1. Autenticação

**Resposta.** Há sete jeitos de obter credencial. Só os dois primeiros são locais e independentes; os três de assinatura (ChatGPT, Grok, Copilot) dependem da conta Delta Cloud para guardar e renovar o token.

### 1a. Chave de API (Anthropic, OpenAI, Google AI, OpenRouter, OpenCode, providers custom)

- **Onde fica em runtime.** Fica só nas settings, num `BTreeMap<String, trama_settings::SecretString>` indexado pelo id do provider (`"anthropic"` etc.). `refresh_settings_key` lê esse mapa e, quando a chave muda, recarrega o catálogo de modelos. Não há leitura de variável de ambiente em runtime.
- **Persistência das settings.** O documento de settings é cifrado localmente. A chave de cifra (`settings-key-v1`) fica no keychain ("the settings encryption key could not be stored"). O documento sincroniza com a conta Delta ("restored settings from the cloud", "Stored encrypted in your Delta account").
- **Migração única (legado).** `settings_migration::migrate_desktop_model_keys` procura a chave de cada provider nesta ordem e grava o resultado nas settings:
  1. variável de ambiente (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`, `OPENCODE_GO_API_KEY`);
  2. arquivo dotenv `~/.config/delta/.env`;
  3. keychain legado.

  `preferred_legacy_key` escolhe entre as três fontes.
- **OpenCode, fonte extra.** `read_opencode_api_keys` importa chaves do `auth.json` do CLI OpenCode (`~/.local/share/opencode/auth.json`, `~/.config/opencode/auth.json`). A chave da assinatura Go é validada em `https://opencode.ai/zen/go/v1/usage`.
- **Providers custom.** A chave fica nas settings. A UI conhece nomes de variável para a dica "colar de env var" (`OLLAMA_API_KEY`, `LM_API_TOKEN`, `LITELLM_API_KEY`, `ZAI_API_KEY`, `XAI_API_KEY`, `BASETEN_API_KEY`, `MISTRAL_API_KEY`).
- **Headers por provider.**
  - Anthropic: `x-api-key`, `anthropic-version`, `anthropic-beta` (ver 8) e, opcionalmente, `anthropic-workspace-id`. A chave pode exigir workspace ("This API key requires a workspace. Select one."), e a lista vem de `/v1/organizations/workspaces`.
  - OpenAI, OpenRouter, custom e OpenCode: `Authorization: Bearer <chave>`.
  - Google AI: `x-goog-api-key`.

### 1b. Conta Delta Cloud (pré-requisito para as assinaturas)

- **Login pelo browser (estilo Zed).**
  1. O app gera um par de chaves RSA e sobe um listener em `127.0.0.1:0` (porta aleatória).
  2. Abre `https://<site>/native_app_signin?native_app_port=…&native_app_public_key=…`.
  3. O callback devolve o token cifrado. O app decifra com a chave privada e grava no keychain (`write_credentials_to_keychain`).
- **Login por dispositivo.** Existe também `prepare_device_sign_in_task`, que não detalhei.
- **Token de LLM do Cloud.** É obtido em `/client/llm_tokens` e serve os modelos do próprio Cloud (`language_models_cloud`, ver 5). O token é renovado quando a resposta traz `x-zed-expired-token` ou `x-zed-outdated-token` ("LLM token rejected; refreshing and retrying request").

### 1c. ChatGPT (assinatura Plus/Pro, provider `openai-subscribed`)

- **Login local OAuth 2 + PKCE.**
  - Abre `https://auth.openai.com/oauth/authorize` com `client_id=app_EMoamEEZ73f0CkXaXp7hrann`, `redirect_uri`, `scope=openid profile email offline_access`, `response_type=code`, `code_challenge` e `code_challenge_method=S256`, `id_token_add_organizations=true`, `state`, `codex_cli_simplified_flow=true` e `originator=zed`.
  - PKCE: o verifier é o base64 de 32 bytes aleatórios, e o challenge é `base64(SHA-256(verifier))`. O `state` é hex de 16 bytes aleatórios; um `state` diferente aborta com "OAuth state mismatch".
  - Redirect: `http://localhost:1455/auth/callback`. Se a 1455 estiver ocupada, tenta 1457 ("OAuth callback port … unavailable; falling back to port …"). O servidor é `tiny_http`, com cancelamento via `GET /cancel`.
  - Troca do code: `POST https://auth.openai.com/oauth/token`, `Content-Type: application/x-www-form-urlencoded`, `grant_type=authorization_code&client_id&code&redirect_uri&code_verifier`.
  - O `account_id` sai do claim `https://api.openai.com/auth` do JWT (`account_id_from_access_token`). O plano sai de `chatgpt_plan_type`.
- **Onde o token fica.** Não fica no cliente. O `refresh_token` vai para a Delta Cloud por `CloudSession::upsert_model_credential`, com corpo `UpsertModelCredentialBody{provider, refresh_token, provider_account_id}` em `/delta/model_credentials`.
- **Uso e refresh.**
  - Em cada request, `openai_subscribed::fetch_access_token` chama `ModelCredentialTokenProvider::fetch`. Esse fetch faz `POST <cloud>/delta/model_credentials/token` com `Authorization: Bearer <token Delta>`, `Content-Type: application/json` e corpo `{"provider":"openai-subscribed","force_refresh":bool}`.
  - A resposta (`ModelCredentialTokenResponse`) traz `access_token`, `provider_account_id`, `enterprise_domain` e `expires_at`.
  - O cliente guarda o token em cache e o reutiliza enquanto `expires_at > agora + 300 s`.
  - Um 401 do Cloud renova o token Delta e repete o pedido. A resposta tem limite de 2 MiB.
  - **Conclusão:** o refresh com a OpenAI é feito pelo servidor; o cliente nunca faz `grant_type=refresh_token`.
- **Legado.** `LegacyChatgptCredential`, com 3 campos, ficava no keychain. É migrada para o Cloud e apagada do disco ("Removed the legacy local ChatGPT credential because Cloud already stores one").
- **Headers das requests Codex** (`codex_extra_headers`): `originator: zed`, `openai-beta: responses=experimental`, `chatgpt-account-id`, `session-id: <thread>` e `thread-id: <thread>`, além de `Authorization: Bearer <access_token>`.
- **Endpoints.**
  - Base: `https://chatgpt.com/backend-api/codex` (`/responses` por SSE ou `wss://…/codex/responses`).
  - Uso: `/backend-api/wham/usage`.
  - Modelos: `client_version=0.999.0`.

### 1d. Grok/X (assinatura, provider `x_ai-subscribed`)

- **Login.** É um device flow OAuth em `https://auth.x.ai/oauth2/device/code` com `client_id=b1a00492-073a-47ea-816f-4c329264a828` e `scope=openid profile email offline_access grok-cli:access api:access`. Em seguida faz polling em `/oauth2/token` com `grant_type=urn:ietf:params:oauth:grant-type:device_code`.
- **Polling.** Trata `authorization_pending`, `slow_down`, `access_denied` e `expired_token`.
- **Headers OAuth.** `x-grok-client-version: 1.0.44`, `x-grok-client-surface: ui` e `user-agent: Delta/0.17.0`.
- **Refresh token.** É exigido ("Grok did not return a refresh token") e vai para o Cloud ("Cloud could not store the Grok connection").
- **Uso.** Segue o mesmo esquema de 1c com `provider:"x_ai-subscribed"`.
- **Requests.** Vão para `https://cli-chat-proxy.grok.com/v1` (Responses, ver 5) com `Authorization: Bearer`, `x-xai-token-auth`, `x-grok-client-mode`, `x-grok-client-version` e `x-grok-client-identifier`.
- **Legado.** `LegacyGrokCredential`, com 4 campos (inclui expiry e account id), também é migrada.

### 1e. GitHub Copilot (provider `copilot_chat`)

- **Login.** É o device flow do GitHub em `https://<github ou GHE>/login/device/code` com `client_id=6e3a0413e62d19d75ff1` e `scope=read:user offline_access`, seguido de polling em `/login/oauth/access_token` com `grant_type=urn:ietf:params:oauth:grant-type:device_code`.
- **Refresh token.** É exigido ("GitHub did not return a refresh token"), o que indica GitHub App com token expirável. Vai para o Cloud ("Copilot connections now sync through your Delta account").
- **Endpoint da API.** É descoberto por GraphQL (`viewer.copilotEndpoints`, `api.github.com/graphql`); o default é `api.githubcopilot.com`.
- **Headers.** `Authorization: Bearer <token GitHub>`, `Editor-Version: Zed/0.1.0`, `X-GitHub-Api-Version: 2025-10-01`, `X-Initiator: agent|user`, e `X-Interaction-Type` e `OpenAI-Intent` com valores `conversation-{panel,inline,edits,terminal,agent,other}`.
- **Override por ambiente.** `GH_COPILOT_TOKEN` ou `GITHUB_COPILOT_TOKEN`.

### 1f. Conta Claude (assinatura)

- Não existe OAuth da Anthropic no cliente. A assinatura Claude só é usada através do ACP (seção 2): o app instala o Claude Agent, e quem autentica é o próprio agente.
- Os structs `ClaudeOauthTokens`, `CodexTokens` e `GeminiOauthCredentials` que aparecem nas strings são do módulo `redaction::global_secrets`. Esse módulo lê esses arquivos para mascarar segredos nos transcripts, não para autenticar.

### 1g. Bedrock, Vertex, Azure

- Não há suporte. `ai_bedrock` existe só como nome de ícone herdado.
- A única menção a Vertex é um link de preços.
- Não há SigV4, `x-amz-*`, `aiplatform.googleapis.com` nem `openai.azure.com`.

**Confiança.** Alta para endpoints, client ids, scopes, PKCE, portas, o esquema de credencial no Cloud e o cache de 300 s. Média para a semântica de `force_refresh` (só vi o campo) e para o login Delta por dispositivo.

**Evidência.**
- `_misc/_closure_0__02674150.c:324` — `OpenAiSubscribedModelProvider::sign_in` (closure). Chama `start_oauth_callback_server_with_config` com host/path `delta-app@0x109fdcf1b` = "localhost/auth/callback", portas 0x5af (1455) e 0x5b1 (1457).
- `_misc/_closure_0__02674150.c`, outros trechos:
  - `:336-397` — 32 bytes aleatórios e base64 (verifier).
  - `:423-514` — SHA-256 e base64 (challenge).
  - `:518-633` — `state` em hex.
  - `:639-743` — parâmetros do authorize.
  - `:764` — `open_url`.
  - `:911-930` — form do token; `:1024-1031` — URL `delta-app@0x109fdd208` e `Content-Type`.
  - `:1240` — `account_id_from_access_token`; `:1335` — `update_entity_erased(CloudSession…)`.
- `_misc/start_oauth_callback_server_with_config_032cbd24.c:113-117,189-243,305` — `oauth_callback_server::server::start_oauth_callback_server_with_config`: porta 0, fallback com log `delta-app@0x10b683c33`, formato `http://{host}:{port}{path}`.
- `_misc/try_bind_with_cancel_032cb56c.c:229` — `GET /cancel`.
- `_misc/fetch_access_token_03295bf8.c:11` — `openai_subscribed::fetch_access_token`, que chama `trama_remote::model_credentials::ModelCredentialTokenProvider::fetch`.
- `_misc/fetch_0737a858.c:71-73` — `ModelCredentialTokenProvider::fetch` (`checked_add_signed(now, 300)`).
- `_misc/_closure_1__07378be4.c:172-206` (corpo; provider `delta-app@0x10b3bd895` = "openai-subscribed" / "x_ai-subscribed" / "copilot_chat"), `:322` (status 0x191, refresh) e `:569` (limite 0x200000) — `ModelCredentialTokenProvider::fetch::{closure#1}`.
- `_misc/_closure_0__07377d70.c:231-243` — Bearer e `application/json`.
- Endpoints: `delta-app@0x9fda2cc`/`0x9fdd7c9` (strings `/delta/model_credentials/token`) e `delta-app@0x109fcd069` (`/delta/model_credentials`).
- `__mut_serde_json/ser/Serializer__mut_alloc_cc4db322bb1ac55d_/vec/Vec_u8____0253a1e0.c:34-48` — `UpsertModelCredentialBody` (`provider`, `refresh_token`, `provider_account_id`).
- `__runner_api_types/ModelCredentialTokenResponse_as_serde_core_fb0a4c8230443035_/de/Deserialize_/deserialize/__Visitor__0732ef60.c:255-292` — campos da resposta.
- `_misc/codex_extra_headers_032962c0.c:63-155` — `openai_subscribed::codex_extra_headers`.
- `_misc/new_032bc850.c:86-90` — `openai_subscribed::websocket::native::Transport::new` (`https://chatgpt.com/backend-api/codex`, `wss://` e `/responses`).
- `_misc/_i32__02596598.c:409-434` (device code, `client_id`, scope em `delta-app@0x109fd986b`) e `:1237` (`/oauth2/token`) — `grok::auth::State::sign_in::{closure#0}::{closure#0}`.
- `_misc/oauth_headers_025f2b4c.c:21-44` — `grok::auth::oauth_headers`.
- `_misc/proxy_headers_030d510c.c:52-191` — `grok_subscribed::proxy_headers`.
- `_misc/_closure_0__023b9abc.c:1233,1399-1410` — device flow do Copilot (`client_id`, `grant_type`); paths em `delta-app@0xb684ca6`.
- `_misc/copilot_request_headers_0334b7d4.c:84-205` — `copilot_chat::copilot_request_headers`.
- `_misc/new_0334c048.c:43,61` — `CopilotChat::new` (variáveis de ambiente).
- `_misc/needs_llm_token_refresh_053d467c.c:13-17` — `language_models_cloud::needs_llm_token_refresh`.
- `_misc/workspace_headers_031c693c.c:56` — `anthropic::workspace_headers`.
- `_misc/refresh_settings_key_031c299c.c:35-55` — `AnthropicModelProvider::refresh_settings_key` (mapa das settings).
- `_misc/_closure_0__026cafd0.c` — `settings_migration::migrate_desktop_model_keys`:
  - `:789` — `env::var`.
  - `:945-956` — `preferred_legacy_key` e insert em `BTreeMap<String, SecretString>`.
  - `:1214-1263` — nomes das variáveis.
- `_misc/_closure_0__026cf4b0.c:36` — `read_legacy_model_dotenv_keys` (`.config/trama/.env`).
- `_misc/opencode_auth_paths_031b6b14.c:46-66` — `opencode::opencode_auth_paths`.
- Login Delta: strings `delta-app@0x9fcc7f0` ("failed to generate keypair for auth… 127.0.0.1:0 … /native_app_signin native_app_port native_app_public_key … failed to decrypt access token").
- Redaction: `redaction::global_secrets::load_global_secret_values::{ClaudeOauthTokens,CodexTokens,GeminiOauthCredentials}`, no índice de nomes.

---

## 2. ACP

**Resposta.**
- **O que é.** É o Agent Client Protocol: JSON-RPC sobre stdio com um processo de agente externo. O app é o cliente (`acp_client`) e usa o SDK `agent_client_protocol` com o schema v2.
- **É outro tipo de backend, não um método de autenticação.** O agente roda o turno inteiro: modelo, tools, terminais, permissões, elicitation, MCP servers repassados e subagentes. O app só faz a ponte com o thread por meio de `acp_harness`.
- **Agentes permitidos.** A allowlist (`allowlist::POLICIES`) tem uma única entrada, `claude-acp`. É o pacote npm `@agentclientprotocol/claude-agent-acp`, que também pode vir como binário de release do GitHub com SHA-256 verificado (`check_binary`).
  - O app consulta o registry público `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`, mas `policy_for_agent` devolve `None` para qualquer id diferente de `claude-acp`.
  - Codex, Gemini CLI e OpenCode não aparecem como agentes ACP. "Claude Code" e "Codex" aparecem só como alvos de "Open in …" e de importação.
- **Instalação e processo.**
  - Instala em `~/Library/Application Support/Delta/acp/` com cache npm próprio, ou usa o executável apontado por `TRAMA_CLAUDE_ACP_EXECUTABLE`.
  - O processo sobe com `env_clear()` e um ambiente montado. A política lista `ANTHROPIC_API_KEY` com uma flag, e o mais provável é que a variável seja removida para forçar o uso da assinatura.
- **Autenticação.** É do agente. O app consulta o estado com `AuthStatusResponse` e `auth_status_update`, faz login com `LoginAuthRequest` e `terminal_login_command` (abre um terminal embutido, `SignInTerminal`, onde o próprio agente conduz o login da conta Claude) e faz logout. Texto da UI: "Delta installs Claude Agent and runs it through the Agent Client Protocol (ACP), using your Claude account."
- **Relação com providers.** Nenhuma. O ACP não passa pelo `LanguageModelRegistry` nem pelo retry de provider. Quando o turno ACP é interrompido, a UI diz "Partial output has been kept, and nothing was resent".
- **Tamanho da superfície.**

  | Crate | Módulos | Arquivos de função no corpus |
  |---|---|---|
  | `acp_client` | 17 | 829 |
  | `acp_harness` | 66 | 692 |
  | `agent_client_protocol` | 6 | 717 |
  | `agent_client_protocol_schema` | 5 | 2.502 |
  | cola em `trama_app` (`acp_log`, `acp_mcp_servers`, `agent_sign_in`, `claude_agent`, `claude_code_onboarding`) | — | ~440 |

  Somam ~5,2 mil arquivos. Para comparação: `anthropic` 667, `open_ai` 1.557, `trama_model_providers` 553 e `language_model_core` 942.

**Confiança.** Alta para "protocolo de agente externo, não auth", para a allowlist de uma entrada e para o tamanho. Média para a remoção de `ANTHROPIC_API_KEY`.

**Evidência.**
- `_misc/policy_for_agent_048740ec.c:9` — `acp_client::allowlist::policy_for_agent` (compara com "claude-acp", 10 bytes).
- `delta-app@0x10bab1ee0` — `POLICIES` (nm): id `0x10a0e08ea` = "claude-acp", npm `0x10a0e08f4`, lista de ambiente `0x10bab1ec0` → `0x10a0e0919` "ANTHROPIC_API_KEY", URL de release `0x10a0e092a`.
- `_misc/check_binary_04873d94.c:30-166` — `allowlist::check_binary`.
- `_misc/apply_environment_0482e6dc.c:22` — `agent_installation::apply_environment` (`Command::env_clear`).
- `symbols/acp_client-api.txt` — `AgentConnection::{logout,terminal_login_command}`, `AgentConnections::{auth_status,requires_authentication,record_sign_in}`.
- `_misc/legacy_auth_status_update_0482eee0.c:35-94` — `acp_client::auth::legacy_auth_status_update`.
- Strings: `delta-app@0x958fea2`, `0x958c104`, `0xb6704f8`.

---

## 3. OpenAI Responses por WebSocket

**Resposta.**

URLs:
- Chave de API: `wss://api.openai.com/v1/responses`, fixa, independente da base configurada.
- ChatGPT: `wss://chatgpt.com/backend-api/codex/responses`.

Handshake:
- A conexão passa o token como bearer (`connect(url, token, headers)`), o que dá `Authorization: Bearer <chave>`.
- No ChatGPT, entram também os headers de 1c (`originator`, `openai-beta: responses=experimental`, `chatgpt-account-id`, `session-id`, `thread-id`).
- Não achei `OpenAI-Beta` no WebSocket do provider de API key.

Quando o WebSocket é pulado (`websocket_transport_reason_to_skip`):
- `TRAMA_DISABLE_OPENAI_WEBSOCKET` definida;
- request sem thread ("the request has no thread to continue");
- intent `ThreadSummarization`, `ThreadContextSummarization` ou `GenerateGitCommitMessage` (máscara 0x218 sobre o enum `CompletionIntent`).

Mensagem enviada: um frame de texto JSON (`response_create_message`):
- é o mesmo objeto do corpo HTTP, sem a chave `stream`, com `"type":"response.create"`;
- `input` leva o array de itens;
- numa continuação, `input` leva só os itens novos (o sufixo depois do histórico já confirmado) mais `"previous_response_id"`.

Recebido:
- Cada frame de texto é um evento JSON. Ele é decodificado pela mesma função do SSE (`decode_stream_event` → `StreamEvent`) e mapeado pelo mesmo `OpenAiResponseEventMapper`, então os eventos são idênticos aos do SSE.
- Erros: frame binário ("unexpected binary OpenAI WebSocket event") e fechamento antes do primeiro evento ("connection closed before the first response event").
- Evento de erro com `websocket_connection_limit_reached` vira um `LanguageModelCompletionError` próprio (variante 8, provider "OpenAI"), que tem retry.

Timeouts próprios do WebSocket (o SSE não tem):
- escrita: 180 s;
- depois de 180 s sem tráfego, manda heartbeat e exige resposta em 15 s ("did not answer a heartbeat within 15 seconds after 180 seconds without traffic").

Fallback (`with_http_fallback`):
- É aplicado por request. Se a abertura do WebSocket ou o primeiro evento falha com qualquer erro, o app loga "OpenAI Responses transport: falling back to HTTP/SSE; WebSocket request failed: …" e refaz a mesma request por SSE.
- Exceções, que não caem para HTTP: `NoApiKey` (variante 1) e `Provider{Authentication}` (categoria 3).
- Não achei flag que desligue o WebSocket depois de uma falha. A próxima request tenta o WebSocket de novo.

Reuso de conexão (`WebSocketSessions`):
- Mapa por `WebSocketSessionKey` = id do thread (string) + hash de 32 bytes, com no máximo 64 entradas e expulsão LRU por `Instant`. Uma sessão expira depois de 900 s sem uso.
- A sessão guarda a conexão, o `response.id` e o commitment: o hash dos N itens canônicos do histórico mais o "formato" da request sem `input`.
- `take_continuation` só reusa a conexão se os primeiros N itens da nova request baterem com o commitment.
- `send_and_confirm_reused_connection` lê o primeiro evento. Se for erro ("server rejected the continuation: {code}: {message}"), o app reenvia em conexão nova com o `input` completo.
- Ao fim do stream, `extend_history_commitment` incorpora os itens de saída canonizados e `insert_session` grava a sessão.

`store` e `previous_response_id`:
- `store` é sempre `false` (`into_open_ai_response` grava 0 no campo). O request inclui `include: ["reasoning.encrypted_content"]`.
- O Codex também usa `store: false`.
- Portanto, `previous_response_id` só existe na continuação pelo mesmo WebSocket (estado local da conexão) e nunca no HTTP.

**Confiança.**
- Alta: URLs, regras de skip, formato `response.create`, `store:false`, timeouts, TTL de 900 s, condição de fallback.
- Média: o header Authorization do handshake, a lógica de "reenviar completo depois de rejeição" e o limite de 64 sessões.

**Evidência.**
- `_misc/_closure_0__0316ee24.c:44` — `trama_model_providers::open_ai::stream_response_websocket::{closure#0}::{closure#1}::{closure#0}` (URL e `trim` da chave).
- `_misc/websocket_transport_reason_to_skip_032efd70.c:17-46` — `open_ai_websocket::websocket_transport_reason_to_skip`. Nomes do enum em `delta-app@0x10b9cc0c8` (UserPrompt, Subagent, ToolResults, ThreadSummarization, ThreadContextSummarization, CreateFile, EditFile, InlineAssist, TerminalInlineAssist, GenerateGitCommitMessage).
- `_misc/_closure_0__031679c4.c:128-170` — `open_ai_websocket::with_http_fallback::{closure#0}`; log em `delta-app@0x10a03db57`.
- `_misc/fmt_01c9e5a0.c:12-17` — Debug de `LanguageModelCompletionError`. A jump table em `delta-app@0x109f947f5` dá v0 DataRetentionConsentRequired, v1 NoApiKey, v2 Provider{category…}, v3 ApiReadResponseError.
- `_misc/prepare_websocket_request_032ef028.c:166,180-187` — `open_ai_websocket::prepare_websocket_request` (remove `stream` e `input`).
- `_misc/response_create_message_032ee068.c:105-115,146-255,269-309` — `open_ai_websocket::response_create_message`.
- `_misc/take_continuation_032f00e4.c:49-112` — `WebSocketSessions::take_continuation`.
- `_misc/remove_expired_sessions_032f02ac.c:58-61` — `WebSocketSessions::remove_expired_sessions` (`> 899`).
- `_misc/insert_session_032efea0.c:58,102,153` — `WebSocketSessions::insert_session`.
- `__open_ai_websocket/WebSocketSessionKey__03300578.c` — hash da chave (string + 4×u64).
- `_misc/_closure_0__0329268c.c:33` — `send_websocket_request::{closure#0}` (timer 0xb4).
- `_misc/_closure_0__031dbb50.c` — `receive_websocket_response::{closure#0}`:
  - `:270-307` — heartbeat de 0xf s.
  - `:1237` — inatividade de 0xb4 s.
  - `:476-516` — decode, limite de conexões, frame binário.
- `_misc/_closure_0__03171160.c:415-479` — `stream_response_websocket::{closure#0}` (rejeição da continuação e erros).
- `_misc/reports_connection_limit_032ee60c.c:186-188` — "websocket_connection_limit_reached".
- `_misc/into_open_ai_response_0714ca60.c:2213` (`store=false`); `_misc/codex_responses_request_0329714c.c:264`; `_serde_json/value/ser/Serializer__0254116c.c:146,190` (`include`, `store`).

---

## 4. Chat Completions

**Resposta.**

Quem usa:
- **Providers custom com `api_mode = open_ai_chat_completions`.** Os outros modos são `open_ai_responses` e `anthropic`. A URL e a chave vêm das settings; a URL base é livre.
  - `KnownProvider::from_url` só faz branding (ícone e dica de variável): `api.x.ai`, `ollama.com`, `api.mistral.ai`, `api.z.ai`, `api.deepseek`, `inference.baseten.co`, e localhost/127.0.0.1 nas portas 1234 (LM Studio), 4000 (LiteLLM) e 11434 (Ollama).
  - Defaults da UI (`urls-embedded.txt`): `http://localhost:11434/v1`, `https://api.deepseek.com/v1`, `http://localhost:1234/v1`, `http://localhost:4000`, `https://api.z.ai/api/paas/v4`, `https://api.x.ai/v1`, `https://inference.baseten.co/v1`, `https://api.mistral.ai/v1`.
  - Headers custom aceitam `{thread_id}`. A UI sugere `x-litellm-session-id`, `x-grok-conv-id` e `x-session-affinity`.
- **OpenRouter.** Base `https://openrouter.ai/api/v1` com `/chat/completions`, headers `http-referer`, `x-openrouter-title` e `x-openrouter-categories`, e um session id opaco (`derive_opaque_session_id`, "trama-openrouter-session-v1").
- **OpenCode Zen e Go.** Usam Chat Completions para os modelos de transporte OpenAI-compatível. O transporte sai do catálogo por modelo: há também `/v1/messages` e `generateContent`.
- **Copilot.** Usa `/chat/completions` quando o modelo anuncia esse endpoint, com parser próprio (`copilot_chat::stream_chat_completion`).
- **Delta Cloud.** Usa o mesmo mapper para modelos servidos em formato chat.
- O `api.openai.com` não usa Chat Completions.

Request:
- `POST {base}/chat/completions` com `Authorization: Bearer` e `Content-Type`.
- `stream: true` e `stream_options: {include_usage: true}` sempre que há streaming; sem streaming, `stream_options` é omitido.
- `temperature` padrão 1.0, `max_completion_tokens` ou `max_tokens`, `parallel_tool_calls`, `tools`, `tool_choice`, `service_tier`.

Parse (`ChatCompletionEventMapper::map_event`):
- **Deltas de `tool_calls`.** Um `ToolCallAccumulator` agrupa por `index` e concatena `id`, `name` e `arguments`.
  - Chunk sem `index`: com 0 chamadas em andamento, cria uma; com 1, anexa a ela; com mais de 1, emite o erro `AmbiguousToolCallChunk{calls_in_flight}` e zera o acumulador.
  - A cada delta, os argumentos parciais passam por `partial_json_fixer::fix_json` e viram um `ToolUse` parcial.
- **Reasoning.** Vem de `reasoning`, `reasoning_content` e `reasoning_details` (este com `ReasoningDetailsAccumulator`, OpenRouter), mais `thought_signature`.
- **Uso.** `prompt_tokens`, `completion_tokens`, `prompt_tokens_details` (cached) e `cache_write_tokens`.
- **`finish_reason`.**

  | `finish_reason` | Ação | Motivo de parada |
  |---|---|---|
  | `tool_calls` | drena o acumulador e emite os `ToolUse` completos (salvo se houve chunk ambíguo) | ToolUse |
  | `length` | — | MaxTokens |
  | `stop` | — | EndTurn |
  | outro (`content_filter`, `function_call`…) | log "Unexpected chat completion stop reason" | EndTurn |

- Não achei drenagem de tool calls pendentes quando o `finish_reason` é `stop`.

**Confiança.** Alta para modos, `include_usage`, a tabela de `finish_reason` e a regra de chunk ambíguo. Média para a lista de providers que passam por Chat Completions (OpenCode e Copilot escolhem por modelo).

**Evidência.**
- `_misc/map_event_07646f6c.c` — `language_model_core::chat_completion::ChatCompletionEventMapper::map_event`:
  - `:605-638` — `AmbiguousToolCallChunk`.
  - `:663-739` — `tool_calls`, `length`, `stop`, log.
  - `:890-898` — `fix_json`.
- `_misc/fmt_0764ad8c.c` — `AmbiguousToolCallChunk{calls_in_flight}`.
- `_misc/into_open_ai_0714b01c.c:1128-1152,1385-1386` — `open_ai::completion::into_open_ai` (`stream_options` Some(true) só com stream; temperatura `0x3f800000`).
- `_open_ai/Request__031f322c.c:185-190,373-388` — `open_ai::chat_completion_request` (`/chat/completions`, Bearer).
- `_misc/from_url_032218c0.c:94-141` — `custom::branding::KnownProvider::from_url`.
- `_misc/resolve_request_headers_03199748.c:214` — `custom::resolve_request_headers` (`{thread_id}`).
- `_misc/into_open_router_request_031c33c8.c:278-279` — `open_router::into_open_router_request`.
- `_misc/poll_next_03224064.c` — OpenRouter usa `ChatCompletionEventMapper`.
- Strings: `delta-app@0xa4947ae` (`CustomProviderApiMode`: open_ai_chat_completions, open_ai_responses, anthropic) e `delta-app@0x91dc1ab` (headers de sessão).

---

## 5. Providers e API de cada um

**Resposta.**

| Provider (id) | Autenticação | API |
|---|---|---|
| Anthropic (`anthropic`) | chave nas settings | Messages (`/v1/messages`, SSE) e `count_tokens` |
| OpenAI (`openai`) | chave nas settings | Responses (WebSocket, com fallback SSE); nunca Chat Completions |
| ChatGPT (`openai-subscribed`) | OAuth + Cloud | Responses no Codex backend (WebSocket ou SSE) |
| Grok/X (`x_ai-subscribed`) | device OAuth + Cloud | Responses (`cli-chat-proxy.grok.com/v1`) |
| GitHub Copilot (`copilot_chat`) | device OAuth GitHub + Cloud | por modelo: `/chat/completions`, `/responses` ou `/v1/messages` (`ModelSupportedEndpoint`); `interleaved-thinking` no Messages |
| Google AI (`google`) | chave `x-goog-api-key` | Gemini `generateContent` / `streamGenerateContent?alt=sse` |
| OpenRouter (`openrouter`) | chave Bearer | Chat Completions |
| OpenCode Zen / Go (`opencode`, `opencode-go`) | chave nas settings, `auth.json` do CLI | por modelo (`ModelTransport`): Chat, Responses, Messages ou Gemini |
| Custom (N) | chave nas settings | `open_ai_chat_completions`, `open_ai_responses` ou `anthropic` |
| Delta Cloud (`CloudSession`) | token de LLM do Cloud | `/completions` no Cloud, com corpo Anthropic, OpenAI ou Google e eventos remapeados |
| Claude Agent (ACP) | conta Claude, gerida pelo agente | ACP sobre stdio (não é provider de modelo) |

Ollama, LM Studio, LiteLLM, DeepSeek, Mistral, z.ai, xAI por API key e Baseten não são providers próprios. São presets e branding de provider custom.

**Confiança.** Alta para a lista e para Anthropic/OpenAI/ChatGPT/Grok/Google/OpenRouter. Média para Copilot, OpenCode e Cloud (escolha por modelo, não esgotada).

**Evidência.**
- `_misc/register_settings_providers_032223b4.c` — `registration::register_settings_providers` (Anthropic, Google, OpenAI, OpenCode, OpenRouter).
- Índice de nomes: `LanguageModelRegistry::register_provider::<…{CloudSession, CopilotModelProvider, OpenAiSubscribedModelProvider, GrokModelProvider, CustomProviderHandle}>`.
- `_misc/build_request_030d4e4c.c:90` — `grok_subscribed::build_request`, que chama `into_open_ai_response`.
- `_misc/call_mut_031a24e4.c`, `_misc/call_mut_03299b80.c`, `_misc/poll_next_03368258.c` e `_misc/poll_next_0259*.c` — mapper por provider: OpenAI, Codex, Copilot, Cloud (Anthropic, Responses, Chat, Google).
- `_misc/_closure_0__031abc18.c` — `opencode::completion::stream_completion` (`/v1/messages`); `opencode::stream_generate_content` no índice.
- `__copilot_chat/…ModelSupportedEndpoint`; string `delta-app@0xa0498d5` (`/chat/completions/responses/v1/messages`).

---

## 6. Falha no meio do stream: o texto parcial fica?

**Resposta.**
- **Não está provado.** A evidência indica que o texto parcial fica no transcript.
- O texto do modelo é escrito ao vivo no thread (`Thread::write_model_text`).
- O retry automático segue `finish_turn → retry_turn`, marca "awaiting retry", passa por `sync_generation_state → arm_retry_timer` e, quando o timer dispara, chama `ThreadTurns::retry → rerun_parked_attempt → run_turn`. Nenhum desses pontos chama `delete_range` ou `discard_interrupted_round`.
- O descarte (`discard_interrupted_round`, que faz `delete_range` a partir da âncora de checkpoint do round) só tem dois chamadores, e nenhum é o retry automático:
  - `park_interrupted_turn_for_resume`, chamado por `resume_interrupted_turn` (ação da UI em `NativeThreadView`) e por `recover_attached_turn`;
  - `claim_abandoned_generation`.
- Não consegui provar se o parcial entra no request da nova tentativa. O request sai de `collect_messages_before_anchor_for_model`, e não identifiquei qual âncora a nova tentativa usa.
- No caminho ACP, a UI afirma explicitamente: "Partial output has been kept, and nothing was resent".

**Confiança.** Média para "o parcial não é apagado no retry automático" (ausência de chamada no caminho). Baixa para "o parcial é ou não reenviado ao modelo".

**Evidência.**
- `_misc/finish_turn_02cfffc8.c:1149` (`retry_turn`) e `:1411` (`mark_own_generation_awaiting_retry`).
- `_misc/retry_02d05a9c.c:94,154` — `ThreadTurns::retry`, que chama `rerun_parked_attempt`.
- `_misc/rerun_parked_attempt_02d033b8.c:259` — `ThreadTurns::rerun_parked_attempt`, que chama `run_turn`.
- Grafo: os callers de `arm_retry_timer` são `sync_generation_state` e `resume_interrupted_turn`; os de `discard_interrupted_round` são `park_interrupted_turn_for_resume` e `claim_abandoned_generation`; os de `park_interrupted_turn_for_resume` são `resume_interrupted_turn` e `recover_attached_turn`.
- `_misc/_closure_0__00b14668.c` — `NativeThreadView::resume_interrupted_turn` (UI).
- `_misc/discard_interrupted_round_06fbaf5c.c:215,294` — `Thread::discard_interrupted_round` (`resolve_anchor` + `delete_range`).
- `_misc/checkpoint_generation_progress_06fbb9f8.c` — `Thread::checkpoint_generation_progress` (`create_anchor`).
- String `delta-app@0x10b6704f8`.

---

## 7. Motivo de parada na OpenAI Responses

**Resposta.** O mapper guarda um `stop_reason: Option<u8>` (0 EndTurn, 1 MaxTokens, 2 ToolUse, 3 Refusal) que os eventos vão preenchendo.

Eventos que gravam o motivo:
- `RefusalDelta` / `RefusalDone` gravam Refusal (3) e não emitem nada.
- A conclusão de function call (`call_id` clonado) grava ToolUse (2).

`Completed`:
1. Percorre `response.output` para capturar reasoning e compaction.
2. Se `response_output_contains_refusal`, grava Refusal.
3. Senão, se nada foi gravado, chama `emit_tool_calls_from_output`, que emite tool calls presentes só no output final.
4. Emite `UsageUpdate` e `Stop(motivo gravado ou EndTurn)`.

`Incomplete` (`incomplete_details.reason`):

| `reason` | Motivo de parada |
|---|---|
| `max_output_tokens` ou `max_tokens` | MaxTokens |
| `content_filter` | Refusal |
| ausente ou outro valor | motivo gravado, ou EndTurn se não houver (não é MaxTokens) |

- Exceto no caso MaxTokens, se o output contém recusa, o motivo vira Refusal.
- Depois o app emite `UsageUpdate` e `Stop`.

`Failed`:
- com `response.error`, vira erro categorizado (`completion_error_from_response_error`, tabela da nota anterior);
- sem `response.error`, usa `response_failure_message`.

`Error` e `GenericError` (via `into_response_error`) viram erro categorizado.

Isto corrige a nota anterior ("`Incomplete` vira MaxTokens", confiança baixa): só os motivos de limite de tokens viram MaxTokens.

**Confiança.** Alta. A jump table foi resolvida desmontando o binário, e as comparações de string são inline.

**Evidência.**
- `_misc/map_event_0714969c.c:11` — `OpenAiResponseEventMapper::map_event` (jump table em `delta-app@0x10b3aa694`).
- Desmontagem em `delta-app`:
  - `0x107149704-0x10714970c`: Refusal\* grava 3.
  - `0x10714985c-0x107149894` e `0x10714a0e4-0x10714a128`: Completed → refusal.
  - `0x10714a53c-0x10714a664`: `emit_tool_calls_from_output`, `Stop(gravado || 0)`.
  - `0x107149dc4-0x107149df0`: Incomplete, default.
  - `0x10714a1b8-0x10714a214` e `0x10714abc8-0x10714ac34`: `max_output_tokens`, `content_filter`, `max_tokens`.
  - `0x10714a3f8-0x10714a4f4`: refusal salvo MaxTokens.
  - `0x10714a6ec`: grava ToolUse.
  - `0x107149d64-0x107149dc0` e `0x10714a348-0x10714a394`: Failed.
- Funções: `0x10714f978` `response_output_contains_refusal`, `0x10714863c` `emit_tool_calls_from_output`, `0x10714faf8` `completion_error_from_response_error`, `0x10714f718` `response_failure_message`.

---

## 8. Headers da Anthropic e thinking

**Resposta.**
- **Versão.** `anthropic-version: 2023-06-01`, confirmado.
- **Betas.** São fixos por id de modelo em `anthropic::Model::from_listed`, que converte cada modelo da listagem `/v1/models` para o tipo interno. `Model::beta_headers` junta a lista com vírgula.

  | Modelo | `anthropic-beta` |
  |---|---|
  | `claude-opus-5`, `claude-opus-4-8` | `fast-mode-2026-02-01`, `compact-2026-01-12` |
  | `claude-opus-5-5`, `claude-fable-5-2`, `claude-mythos-5-2` | `fast-mode-2026-02-01`, `compact-2026-01-12`, `thinking-binding-controls-2026-08-01` |
  | `claude-fable-5-1`, `claude-haiku-5-5`, `claude-sonnet-5-5` | `compact-2026-01-12`, `thinking-binding-controls-2026-08-01` |
  | `claude-fable-5`, `claude-mythos-5`, `claude-mythos-5-1`, `claude-mythos-preview`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-5`, `claude-sonnet-4-6` | `compact-2026-01-12` |
  | demais | nenhum |

- **Flags no modelo.** `supports_fast_mode` é ligada junto com `fast-mode`, e `supports_server_side_compaction` junto com `compact`.
- **Copilot.** Manda `interleaved-thinking-2025-05-14` no endpoint Messages.
- **Thinking.** É definido em `from_listed` a partir das capabilities da listagem:

  | Capability anunciada | Modo |
  |---|---|
  | adaptive | Adaptive (`AnthropicModelMode`, discriminante 4), com `output_config.effort` |
  | só thinking | `Thinking{budget_tokens: 4096}` (discriminante 1, `0x1000`) |
  | nenhum | Default (discriminante 2) |

  Os níveis de effort (`low`, `medium`, `high`, `xhigh`, `max`) vêm das capabilities. `ThinkingBlockBinding` / `prefix_mismatch_behavior: drop_block` estão ligados ao beta `thinking-binding-controls`.

**Confiança.** Alta para a versão e para a lista de betas por modelo. Média para a semântica dos discriminantes de modo, que é inferida, e para se todos os betas vão em toda request ou só quando a feature é usada (`beta_headers` não filtra).

**Evidência.**
- `_misc/from_listed_070c6e4c.c` — `anthropic::Model::from_listed`:
  - `:39-106` — efforts.
  - `:109-283` — ids de modelo em constantes little-endian.
  - `:186-201` — `compact-2026-01-12`; `:243-263` — `fast-mode-2026-02-01`; `:285-309` — `thinking-binding-controls-2026-08-01`.
  - `:311-342` — modo: `0x78` (1/2/4), `0x7c` = 0x1000.
- Strings: `delta-app@0x10b395d38` / `0x10b395d4c` / `0x10b395d5e`.
- `_misc/beta_headers_070c778c.c` — `Model::beta_headers`.
- `_misc/into_anthropic_request_031c6eac.c:55-75` — lê `+0x78/+0x7c` (nota anterior).
- `delta-app@0x10a0494f6` — `copilot_chatinterleaved-thinking-2025-05-14`.
- `delta-app@0x9fd5de2` — `ThinkingBlockBinding`, `prefix_mismatch_behavior`, `drop_block`, `compact_20260112`, `pause_after_compaction`.

---

## Notas para a spec do M3

- **Escopo de autenticação "como a referência".** A referência tem só dois mecanismos locais: chave de API nas settings e OAuth/device flow cujo refresh token mora num servidor da Jamal. O Trama não tem esse servidor. Replicar ChatGPT, Grok e Copilot exige decidir onde guardar o refresh token (keychain local) e implementar o refresh direto com o emissor, coisa que a referência não faz no cliente. Isso é divergência obrigatória, não detalhe.
- **Ambiente.** A referência não lê variável de ambiente em runtime. Lê só na migração e nos overrides `GH_COPILOT_TOKEN` e `TRAMA_DISABLE_OPENAI_WEBSOCKET`. A spec deve decidir se o Trama aceita `ANTHROPIC_API_KEY` e `OPENAI_API_KEY` em runtime (CLI headless pede isso).
- **ACP fica fora do crate `trama-llm`.** É um backend de agente com superfície do tamanho de todo o resto da camada LLM somada (~5 mil funções).
- **WebSocket da OpenAI.** É otimização com fallback por request, e o ganho depende de continuação com `previous_response_id` e `store:false` no mesmo socket. Pode entrar num marco posterior sem mudar o contrato, porque os eventos são os mesmos do SSE. Se entrar, copiar as regras: skip por intent, TTL de 900 s, heartbeat 180/15 s e nunca fazer fallback em erro de autenticação.
- **Mapeamento de stop.** O `Incomplete` sem motivo conhecido vira EndTurn, não MaxTokens. A recusa tem precedência, exceto sobre MaxTokens. No Chat Completions, `finish_reason` desconhecido vira EndTurn com log.
- **Texto parcial no retry.** Fica em aberto na referência. A spec do Trama deve decidir explicitamente: descartar o parcial antes de refazer, ou manter e não reenviar.
