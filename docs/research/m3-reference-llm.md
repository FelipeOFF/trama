# M3 — Camada de provider LLM no app de referência

Data: 2026-11-17

Escopo: comportamento observável no binário analisado em `~/Projects/delta/` (ADR 0001: referência de comportamento, não de estrutura). Complementa `~/Projects/delta/LLM-INTEGRATION.md` e não repete o que já está lá.

Convenções:

- Caminhos de evidência são relativos a `~/Projects/delta/decompiled/`. O formato é `arquivo:linha — símbolo`.
- No corpus, `*Trama` nos nomes corresponde a `*Delta` no original: `ContentTrama`, `MessageTrama`, `OutputTextTrama`, e a string "streamed a compaction trama". Houve substituição de texto, então leia `OutputTextTrama` como `response.output_text.delta`.
- O layout dos crates (`anthropic`, `open_ai`, `language_model_core`, `http_client`, `reqwest_client`, fork `jamal_reqwest`) é praticamente o mesmo dos crates homônimos do Zed. Isso ajuda a interpretar o código, mas não muda a ADR: não copiar.
- `ProviderErrorCategory` não tem strings de Debug recuperáveis. Os nomes abaixo foram inferidos do mapeamento HTTP e de `error.type`, e o discriminante bruto vem entre colchetes.

---

## 1. Retry

**Resposta.** O retry tem duas camadas.

(a) `LanguageModelCompletionError::retry_delay(attempt)`, por erro:
- Com `attempt == 0` não há retry.
- Erros de categoria transitória: RateLimited [8], Overloaded [9], Timeout [12] e ServerError [13]. Também contam erros com status HTTP 5xx, 408, 425 ou 429, um 404 quando o provider é "OpenAI", e qualquer erro que traga `retry_after`.
  - Fórmula: `retry_after` quando existe, sem teto. Sem ele, `min(5s · 2^(attempt−1), 40s)`, ou seja 5, 10, 20, 40, 40…
- Erros de rede (`HttpSend` e `ApiReadResponseError`, variantes 6 e 3) usam a mesma curva de 5 a 40 s e ignoram `retry_after`.
- Billing/Quota [7] nunca é repetido.

(b) No turno, `agent::ModelError::retry_delay(attempt, jitter)`, chamado por `trama_runner::turn::retry_turn`:
- Erros de rede e de stream (variantes internas 3, 6 e 8, mais `ModelError` variante 3) caem num caminho rápido: `200ms · 2^attempt` com `attempt` de 0 a 4. São 0,2 / 0,4 / 0,8 / 1,6 / 3,2 s, no máximo 5 retries.
- Erros por categoria seguem uma tabela pré-calculada `(1..=4).map(retry_delay)`, com no máximo 4 retries: 5/10/20/40 s ou `retry_after`.
- Jitter aditivo de `delay · U[0, 0,1)` (até +10%), via `rand::thread_rng`. O jitter está sempre ligado para erros de categoria; no caminho rápido depende de uma flag do chamador.
- Delay < 3 s: retry silencioso. Delay ≥ 3 s: a UI mostra "Trama is retrying: {erro}".
- `retry-after` é lido só como inteiro de segundos (`u64`, com `+` opcional). HTTP-date e frações não são aceitos, e o valor vira `None`.
- Não há leitura de `x-should-retry` nem de `retry-after-ms`.
- Os headers `anthropic-ratelimit-*` são lidos, mas só para montar `RateLimitInfo`. Ver 3.

**Confiança.** Alta para as fórmulas e para as categorias. Média para o limite de 4 tentativas: o range `1..=4` vem de uma constante em `.rodata` (`_DAT_1095d6d90`), deduzida pelo seu outro uso como `Err(FontLoadingError::Io)` = (1, 4).

**Evidência.**
- `_misc/is_transient_07642d28.c:23-50` — `LanguageModelCompletionError::is_transient`. Máscaras `0x7b3`/`0x48`, 5xx, `0x220001` (408/425/429), "OpenAI"+404, categorias `0x33`.
- `_misc/retry_delay_07642b68.c:25,38-49,53,62,84-96` — `LanguageModelCompletionError::retry_delay`. `5L << (n-1)`, teto `0x28`, uso de `param_1[8]` (retry_after).
- `_misc/retry_delay_0477547c.c:46,54,56,67,82,87,94,115` — `agent::ModelError::retry_delay`. `200000000 << attempt`, `attempt > 4`, jitter `* 0.1`.
- `_misc/retry_047771e4.c` e `_misc/from_iter_04779a40.c:36-93` — `ModelError::retry`, que coleta `Vec<Duration>` de `RangeInclusive<usize>` chamando `retry_delay`.
- `_misc/from_bytes_019cc284.c:46-49` — mesma constante 16 bytes usada como `Err(Io)` (1, 4).
- `_misc/retry_turn_02f48ccc.c:20-34` — `trama_runner::turn::retry_turn`.
- `_misc/finish_turn_02cfffc8.c:1149-1250` — `ThreadTurns::finish_turn`: log "Model error (attempt …) … Retrying", `delay < 3`, "Trama is retrying: ", `arm_retry_timer`.
- `_misc/parse_retry_after_070c636c.c:26,44-58` — `anthropic::parse_retry_after`, que procura o header de 11 bytes e faz parse decimal.
- `_misc/retry_after_header_03467f8c.c` — `model_request_retry::retry_after_header`, a mesma lógica de inteiro para os outros providers.
- Uma busca por `should.retry|retry-after-ms` nos arquivos LLM não achou nada.

---

## 2. `ProviderErrorCategory`

**Resposta.** São 14 variantes. A primeira carrega `tokens: Option<u64>`, e por isso ocupa os discriminantes 0 e 1.

| Disc. | Nome inferido | HTTP (`from_http_status`) | Anthropic `error.type` | OpenAI `code`/`type` |
|---|---|---|---|---|
| 0/1 | PromptTooLong{tokens} | 400 com "prompt is too long: N tokens" (Some) ou com `context_length_exceeded` / "exceeds the context window" (None); 413 sempre | `request_too_large`; `invalid_request_error` com prompt longo | `request_too_large`, `context_length_exceeded` |
| 2 | InvalidEncryptedContent | 400 com mensagem de encrypted content | — | `invalid_encrypted_content` |
| 3 | Authentication | 401 | `authentication_error` | `authentication_error` |
| 4 | PermissionDenied | 403 | `permission_error` | `permission_error` |
| 5 | ContentPolicy | — | — | `cyber_policy`, `invalid_prompt` |
| 6 | NotFound | 404 | `not_found_error` | `not_found_error` |
| 7 | BillingOrQuota | 402 | `billing_error`; `invalid_request_error` que começa com "Your credit balance is too low to access the Anthropic API." | `billing_error`, `insufficient_quota`, `usage_limit_reached`, `payment_required_error`, `credit_balance_exhausted`, `project_/organization_spend_limit_exceeded`, `organization_usage_limit_exceeded` |
| 8 | RateLimited | 429 | `rate_limit_error`; também qualquer não-2xx com `retry-after` (vira `AnthropicError::RateLimit`) | `rate_limit_error`, `rate_limit_exceeded` |
| 9 | Overloaded | 503, 529 | `overloaded_error`; 529 vira `ServerOverloaded` sem ler o corpo | `overloaded_error`, `slow_down`, `server_is_overloaded` |
| 10 | InvalidRequest | 400 (resto) | `invalid_request_error` (resto) | `invalid_request_error` |
| 11 | Conflict | 409 | `conflict_error` | `conflict_error` |
| 12 | Timeout | 408, 504 | `timeout_error` | `timeout_error`, `request_timed_out` |
| 13 | ServerError | outros 5xx | `api_error` | `api_error`, `server_error`, `internal_server_error` |
| 14 | Unknown | outros 4xx e o resto | tipo desconhecido | sem match |

- Erro de rede não tem categoria: são variantes próprias de `LanguageModelCompletionError` (`HttpSend` e `ApiReadResponseError`), e são transitórias.
- `parse_prompt_too_long` exige o prefixo literal `"prompt is too long: "` e extrai o inteiro antes de `" tokens"` (o primeiro número, que é o tamanho real do prompt). Devolve `Option<u64>`.
- Para a OpenAI, a resolução segue uma ordem: discriminador do `code`, depois o `type`, depois o status HTTP, e por fim Unknown [14].

**Confiança.** Alta para o mapeamento numérico e para as strings. Média para os nomes das variantes.

**Evidência.**
- `_misc/from_http_status_0764392c.c:18-57,154` — `ProviderErrorCategory::from_http_status`.
- `_misc/code_070c83d8.c` — `anthropic::ApiError::code`, com as strings de `error.type`.
- `_misc/completion_error_from_anthropic_api_with_status_070c6bf8.c` — `ApiErrorCode` para categoria, mais o teste "Your credit balance…".
- `_misc/completion_error_from_anthropic_070c69ac.c` — `AnthropicError` para `LanguageModelCompletionError`. RateLimit vira 8 com "{provider} API rate limit exceeded"; ServerOverloaded vira 9.
- `_misc/_closure_0__031706b4.c:95-126,204` — `anthropic::handle_error_response`: 529, depois `retry_after`, depois o corpo `Event::Error`.
- `_misc/response_error_category_from_discriminator_0714fec0.c` e `_misc/response_error_category_0714f388.c` — o lado OpenAI.
- `_misc/parse_prompt_too_long_0764b5f8.c` — `language_model_core::util::parse_prompt_too_long`.
- `_misc/is_context_window_exceeded_message_0764b798.c`.

---

## 3. `RateLimitInfo`

**Resposta.**
- Campos: `retry_after: Option<Duration>`, `requests`, `tokens`, `input_tokens` e `output_tokens`, todos `Option<RateLimit>`.
- `RateLimit { limit, remaining, reset }`. Vem de `anthropic-ratelimit-{recurso}-limit`, `-remaining` e `-reset`. `reset` é RFC 3339, lido por `chrono::DateTime::parse_from_rfc3339`.
- O struct só é preenchido se algum header for `retry-after` ou começar com `anthropic-ratelimit-`.
- É calculado em `/v1/messages`, em `count_tokens` e no catálogo de modelos. O único consumo encontrado é `retry_after`, repassado a `handle_error_response`. `limit`, `remaining` e `reset` são descartados.
- No Anthropic, não há distinção entre "limite esgotado até horário X" e "429 curto". Tudo vira RateLimited [8] com `retry_after`.
- A distinção existe na classificação OpenAI: `usage_limit_reached`, `insufficient_quota` e spend limits caem em BillingOrQuota [7], que não tem retry. `rate_limit_exceeded` cai em RateLimited [8], que tem retry.
- Para o ChatGPT por assinatura, o uso vem de outro endpoint (`fetch_usage`, `/backend-api/wham/usage`), fora deste fluxo.

**Confiança.** Alta para os campos e o parse. Média para "nenhum consumo dos campos de reset": só três chamadores contêm `RateLimitInfo`.

**Evidência.**
- `_misc/from_headers_070c7cf4.c:63-165,435` — `RateLimitInfo::from_headers`, com "requests", "tokens", "input-tokens", "output-tokens" e o prefixo `anthropic-ratelimit-`.
- `_misc/from_headers_070c781c.c:47,112,166,181` — `RateLimit::from_headers`, com `parse_from_rfc3339`.
- Chamadores: `_misc/_closure_0__0316f5e4.c:1150` (stream), `_misc/_closure_0__0316b438.c:856` (count_tokens) e `_misc/_closure_0__031bfd0c.c:488` (`fetch_anthropic_model_catalog`).
- `_misc/response_error_category_from_discriminator_0714fec0.c:70-82,128-141`.

---

## 4. SSE Anthropic

**Resposta.**

Parse da linha:
- Usa `BufReader` de 8 KiB e `lines()`. Linhas sem prefixo `data: ` ou `data:` são descartadas, e isso inclui `event:` e linhas vazias.
- O payload passa por trim. `[DONE]` é ignorado. O resto vai para `serde_json::from_str::<Event>`, e falha de JSON vira `AnthropicError::DeserializeResponse`.

Eventos (8 variantes):
- `message_start`: grava o uso inicial e emite `UsageUpdate` e `StartMessage{id}`.
- `content_block_start`:
  - `text` emite `Text`.
  - `thinking` emite `Thinking{text, signature: None}`.
  - `redacted_thinking` emite `RedactedThinking`.
  - `tool_use` registra `RawToolUse{id, name, buffer}` num `HashMap<index, _>` e não emite nada.
  - Bloco de compaction registra `RawCompaction`.
- `content_block_delta`:
  - `text_delta` emite `Text`.
  - `thinking_delta` emite `Thinking{text, None}`.
  - `signature_delta` emite `Thinking{text: "", signature: Some(sig)}`. A assinatura não é acumulada no mapper; vai inteira num evento.
  - `input_json_delta` concatena o `partial_json` no buffer do índice, roda `fix_streamed_json` (fecha o JSON parcial) e tenta o parse para `serde_json::Value`. Se o parse der certo, emite `ToolUse{…, is_input_complete: false}` com o input parcial; se falhar, não emite.
  - Delta de compaction chegando antes do bloco dá erro "streamed a compaction delta before starting its content block".
- `content_block_stop`:
  - Para tool use: remove do mapa, roda `parse_tool_arguments(trim(buffer))` e emite `ToolUse{is_input_complete: true}`. Se o parse falhar, emite `ToolUseJsonParseError{id, name, raw, erro}`.
  - Para compaction: emite o conteúdo criptografado (`anthropic.messages.encrypted-content.v1`).
  - Para texto ou thinking: não emite nada.
- `message_delta`: atualiza o uso (detalhe em 8), guarda o `stop_reason` e emite `UsageUpdate`. Mapeamento do motivo de parada:
  - `end_turn` vira EndTurn.
  - `tool_use` vira ToolUse.
  - `max_tokens` vira MaxTokens.
  - `refusal` vira Refusal.
  - `compaction` vira EndTurn.
  - Qualquer outro (`stop_sequence`, `pause_turn` etc.) vira EndTurn, com log "Unexpected anthropic stop reason".
- `message_stop`: emite `Stop(stop_reason guardado)`. Se houver compaction pendente, emite o erro "ended the stream without finishing its compaction summary".
- `ping`: nada.
- `error`: emite `Err` categorizado pelo `error.type`. Um `overloaded_error` no meio do stream, por exemplo, vira Overloaded [9], que tem retry.

`StreamEndedUnexpectedly`:
- O nome existe entre as strings (LLM-INTEGRATION.md), mas não achei quem o produz.
- O `map_stream` do Anthropic é um `flat_map` simples, sem checagem de fim. Se o corpo acabar sem `message_stop`, o stream termina sem `Stop`.
- Hipótese: é a variante 8 de `LanguageModelCompletionError`, que o `ModelError` trata no retry rápido.

Timeout de inatividade:
- Não encontrei. O `select!` de `next_agent_stream_event` disputa o `next()` do stream com um `watch` de cancelamento, não com um timer.
- Não há timer em `agent::response`.
- O cliente reqwest aceita `read_timeout` opcional; ver 9.

**Confiança.** Alta para parse, eventos, tool use e stop reasons. Baixa para `StreamEndedUnexpectedly`. Média para "sem timeout de inatividade".

**Evidência.**
- `_misc/poll_next_031c9b00.c:174-192` — `FilterMap<Lines<BufReader<AsyncBody>>>` de `stream_completion_with_rate_limit_info`: "data:"/"data: ", "[DONE]".
- `_misc/_closure_0__0316f5e4.c:967-996` — buffer de 0x2000.
- `_anthropic/Event__02407b60.c` — drop glue com as 8 variantes.
- `_misc/map_event_070c8d80.c`:
  - 120-370: `content_block_start` e `RawToolUse`.
  - 379-568: `message_start`.
  - 569-892: deltas, com `fix_streamed_json` na linha 841 e o parse parcial em 845-873.
  - 894-1099: `content_block_stop`, com `parse_tool_arguments` na linha 1024.
  - 1106-1157: `ping`, `error` e `message_stop`.
  - 1159-1264: `message_delta` e stop reasons.
- `_misc/call_mut_033691f0.c` — `map_stream`.
- `_misc/poll_01c91990.c` e `_misc/poll_01bd6608.c` — `next_agent_stream_event` (`select!` com `watch::Versioned<()>`).

---

## 5. Falha no meio do stream

**Resposta.**
- Não há resume nem retry dentro do stream.
- O erro (`Event::error` ou erro de rede durante a leitura) sobe como `Err` até `ModelError`.
- `ThreadTurns::finish_turn` chama `retry_turn`. Se houver delay, marca a geração como "awaiting retry" (`mark_own/runner_generation_awaiting_retry`) e agenda `arm_retry_timer`. O turno é então reexecutado com um novo request completo ao provider, com `attempt + 1`.
- Sem delay, ou com as tentativas esgotadas, o turno falha: log "Model error ({non-retryable|max attempts}): …" e um `ErrorReport` na UI.
- Não achei descarte do texto parcial no caminho de retry automático. `discard_interrupted_round` (`delete_range` no transcript) só aparece no resume de turno interrompido ou abandonado (`park_interrupted_turn_for_resume` e `claim_abandoned_generation`). Se o parcial fica no transcript ou é refeito, não está provado.

**Confiança.** Média para "novo request do zero, sem resume". Baixa para o destino do parcial.

**Evidência.**
- `_misc/finish_turn_02cfffc8.c:1102-1150` (`own_generation_attempt` e `retry_turn`), `:1371-1452` (awaiting_retry e `arm_retry_timer`), `:1502-1538` (`ModelError::retry` e o log de falha).
- `_misc/discard_interrupted_round_06fbaf5c.c` — `Thread::discard_interrupted_round` com `delete_range`.
- Grafo de chamadas: os callers de `discard_interrupted_round` são só `park_interrupted_turn_for_resume` e `claim_abandoned_generation`.

---

## 6. Cancelamento

**Resposta.**
- O sinal é um `watch` (versão incrementada) que o `select!` de `next_agent_stream_event` observa ao lado do `stream.next()`. Quando o sinal dispara, o laço sai.
- O stream (`TaskOwnedEventStream`, dono de uma task GPUI que puxa do provider) e o `RateLimitGuard` são dropados. O drop fecha o body HTTP do reqwest e devolve a permissão do semáforo do modelo.
- Não há chamada de "abort" ao provider.
- No turno, o cancelamento faz o seguinte:
  - `cancel_own_turn_state`: `mark_own_turn_state_cancelled` e `remove_unfinished_compactions`.
  - `complete_cancelled_tools`: grava a saída de cancelamento nos tool calls pendentes via `set_tool_call_output` e chama `ToolRegistry::on_cancel`.
  - `record_aborted_agent_tools`.
- O texto parcial já escrito no thread não é apagado, porque não há `delete_range` nesse caminho.

**Confiança.** Média.

**Evidência.**
- `_misc/poll_01bd6608.c` — `watch` no `select!`.
- `_misc/poll_next_047885e0.c` — `TaskOwnedEventStream::poll_next`.
- `_misc/_closure_0__047847c4.c` — task de `agent::response::stream`.
- `_misc/cancel_own_turn_state_02f4a25c.c`, `_misc/complete_cancelled_tools_02f4bb58.c`, `_misc/record_aborted_agent_tools_02f4cc8c.c`.
- `_misc/_closure_4__03176fcc.c` — `RateLimiter::stream` com `async_lock::Semaphore`.

---

## 7. OpenAI

**Resposta.**

API e transporte:
- `OpenAiModelProvider` usa sempre a Responses API: `into_response_request` e `POST {base}/responses` com `Authorization: Bearer`.
- O transporte padrão é WebSocket (`open_ai_websocket`) com fallback HTTP (`with_http_fallback`). O WebSocket é pulado se `TRAMA_DISABLE_OPENAI_WEBSOCKET` estiver definida, se não houver thread para continuar ("the request has no thread to continue"), ou para certos `CompletionIntent`.
- Chat Completions (`open_ai::stream_chat_completion` mais `language_model_core::chat_completion::ChatCompletionEventMapper`) existe e serve providers compatíveis. Não é o caminho do `api.openai.com`.
- O SSE HTTP é parseado do mesmo jeito: `data:`, `[DONE]`, e então `decode_stream_event` com `serde_json` para `StreamEvent`.

Eventos tratados (`StreamEvent`):
- Ciclo da resposta: `Created`, `InProgress`, `Completed`, `Incomplete`, `Failed`.
- Erros: `Error`, `GenericError`.
- Itens de saída: `OutputItemAdded`, `OutputItemDone`, `ContentPartAdded`, `ContentPartDone`.
- Texto e recusa: `OutputTextDelta`, `OutputTextDone`, `RefusalDelta`, `RefusalDone`.
- Function calls: `FunctionCallArgumentsDelta`, `FunctionCallArgumentsDone`.
- Custom tools: `CustomToolCallInputDelta`, `CustomToolCallInputDone`.
- Reasoning: `ReasoningDelta`, `ReasoningDone`, `ReasoningTextDelta`, `ReasoningTextDone`, `ReasoningSummaryPartAdded`, `ReasoningSummaryPartDone`, `ReasoningSummaryTextDelta`, `ReasoningSummaryTextDone`.

Mapeamento:
- Tool calls: o item `function_call` traz `call_id` e `name`, e os argumentos chegam pelos deltas e pelo done. Há ainda tools "custom" de gramática livre (`finish_pending_custom_tool_call`) e `emit_tool_calls_from_output` no fim.
- Reasoning: summary e text viram eventos de thinking. O item de reasoning é capturado inteiro (`capture_reasoning_item`) para reenvio, e o estado de compaction vem de `provider_compaction_state_from_items`.
- Fases de mensagem: "commentary" e "final_answer".

Motivo de parada:
- `Completed` vira EndTurn, ou ToolUse se houver tool calls.
- `Incomplete` vira MaxTokens.
- Saída com `refusal` vira Refusal (`response_output_contains_refusal`).
- `Failed` e `Error` viram erro categorizado (tabela em 2) com a mensagem "response.failed…".

**Confiança.**
- Alta: Responses por padrão, WebSocket com fallback, lista de eventos.
- Média: tool calls e reasoning.
- Baixa: os detalhes do mapeamento de stop. O `map_event` é uma jump table que o Ghidra não resolveu.

**Evidência.**
- `_misc/stream_completion_0317b474.c` — provider OpenAI: `into_response_request`, `stream_response`, `stream_response_websocket`, `with_http_fallback`.
- `_misc/websocket_transport_reason_to_skip_032efd70.c`.
- `_misc/_closure_0__03172ae0.c` — `open_ai::responses::stream_response` ("/responses", "Bearer").
- `_misc/poll_next_030ed900.c:128,165,167` — parse SSE.
- `_misc/expecting_0714*.c` — "struct variant StreamEvent::…".
- `_misc/map_event_0714969c.c` (jump table), `_misc/emit_tool_calls_from_output_0714863c.c`, `_misc/capture_reasoning_item_071483f0.c`, `_misc/response_output_contains_refusal_0714f978.c`, `_misc/response_failure_message_0714f718.c`.
- `_misc/into_open_ai_response_0714ca60.c` ("commentary", "final_answer").

---

## 8. Contagem de tokens

**Resposta.**

Endpoint:
- O Anthropic usa o endpoint real: `POST {api_url}/v1/messages/count_tokens`, com `Request::into_count_tokens_request`, os mesmos headers do stream e o semáforo do modelo. A resposta `CountTokensResponse` traz `input_tokens`.
- OpenAI e Google também têm `count_input_tokens` remoto (`open_ai::responses::count_input_tokens`).

Estimativa local, separada: `agent::estimate_input_tokens` calcula `ceil(len(JSON do LanguageModelRequest) / 4)`. Ela é usada em:
- `LocalTurns::estimated_projected_input_tokens`;
- `TurnRunner::soft_compact_inside_turn`.

Quando a contagem remota é chamada:
- Em `LocalTurns::soft_compact`, via `agent::count_input_tokens_within`, com timeout de 20 s ("token counting took longer than 20s").

Acúmulo de uso no stream (Anthropic):
- O mapper guarda quatro `Option<u64>`: input, output, cache_creation_input e cache_read_input.
- `message_start` e cada `message_delta` sobrescrevem os campos que vierem `Some`. Não somam, porque os valores da API são cumulativos.
- Se vier `usage.iterations` (`Vec<UsageIteration>`), o total emitido é a soma saturada de cada campo sobre as iterações.
- Emite `UsageUpdate{input, output, cache_creation, cache_read}` depois de `message_start` e de cada `message_delta`.
- No turno: `log_request_usage` e `report_model_request_usage`, que alimentam as tabelas `app_model_usage_*`.

**Confiança.** Alta para endpoint, estimativa e acúmulo. Média para "só no soft compaction".

**Evidência.**
- `_misc/_closure_0__0316b438.c:481,587,937,1165,1351,1589` — `count_input_tokens`: `into_count_tokens_request`, "https://api.anthropic.com", "/v1/messages/count_tokens", `CountTokensResponse`.
- `_misc/estimate_input_tokens_047715d0.c` — `(len + 3) >> 2`.
- `_misc/_closure_0__0168d634.c:140-145` — "token counting took longer than {}s" com 0x14.
- `_misc/_closure_2__01c129c8.c:93` — `timer(0x14 s)` em `LocalTurns::soft_compact`.
- `_misc/map_event_070c8d80.c:379-512,1175-1346` — uso.

---

## 9. Defaults de request

**Resposta.**

Headers Anthropic:
- `anthropic-version: 2023-06-01`
- `x-api-key: <key trimada>`
- `content-type: application/json`
- `anthropic-beta`, só se o modelo tiver betas configurados. `Model::beta_headers` faz trim, filtra vazios e junta com `,`. Não há lista fixa no crate.
- `workspace_headers` e os `extra_headers` do provider custom.
- URL base padrão `https://api.anthropic.com`, mais `/v1/messages`.

`max_tokens`:
- Vem de `model.max_output_tokens` do catálogo, que é carregado da listagem de modelos (`max_tokens` e `max_context_window` aparecem nas strings).
- `LanguageModelRequest::effective_max_output_tokens` aplica `min(override do request, máximo do modelo)`, ou usa o máximo do modelo se não houver override.
- Não achei constante default no código.

Thinking:
- `AnthropicModelMode` tem três formas: `Thinking{budget_tokens: Option<u32>}`, `Default` e uma terceira (provavelmente adaptativa).
- `into_anthropic_request` repassa modo e budget do catálogo para `into_anthropic`. Não achei budget fixo.

Timeouts:
- `ReqwestClient` monta um `jamal_reqwest::ClientBuilder` com `use_rustls_tls` e cinco constantes: 10 s, 30 s, 30 s, 15 s e 10 s.
  - Os 10 s iniciais devem ser o `connect_timeout`, aplicado por `connect::with_timeout`.
  - Os campos das outras constantes não foram identificados.
- `read_timeout` é opcional (`proxy_user_agent_and_read_timeout`). O cliente padrão (`proxy_and_user_agent`) não parece passá-lo.
- Não há timeout total de request nem timeout de inatividade de stream.
- Tem timeout de 20 s só a contagem de tokens. O catálogo e o uso do ChatGPT têm `*_with_timeout` próprios.

**Confiança.**
- Alta: headers e origem do `max_tokens`.
- Média: modos de thinking.
- Baixa: o mapeamento das constantes de timeout do reqwest.

**Evidência.**
- `_misc/_closure_0__0316f5e4.c:399,423,518-548,591,633` — "/v1/messages", headers de 17+10, 9, 12+16 e 14 bytes, `StreamingRequest`, `extra_headers`.
- `_misc/beta_headers_070c778c.c` — `Model::beta_headers`.
- `_misc/effective_max_output_tokens_0764b4c4.c`.
- `_misc/into_anthropic_request_031c6eac.c:55-75` — modo e budget a partir de `model+0x78/0x7c` e `max_output` em `+0x88`.
- `_misc/proxy_user_agent_and_read_timeout_01e85bf0.c:196-213` — constantes 10/30/30/15/10 e `read_timeout`.
- `_misc/proxy_and_user_agent_01e85be8.c`.
- `_misc/_closure_0__02135f48.c` — `jamal_reqwest::connect::with_timeout`.

---

## 10. Stack HTTP

**Resposta.** `rust-crates-all.txt` lista contagem de símbolos por crate, não versões. O binário não tem `.dep-v0`, e as versões não são recuperáveis por esse arquivo. A única exceção é `aws_lc` 0.46.0, que aparece no prefixo dos símbolos.

Crates presentes:
- HTTP:
  - `jamal_reqwest` (fork de reqwest, 51 símbolos), `reqwest_client` (4, wrapper com runtime tokio próprio em `OnceLock`), `http_client` (10, trait e `AsyncBody`) e `http_client_tls`.
  - `hyper` (84), `hyper_util` (114), `h2` (335), `http` (77), `http_body_util`, `httparse`, `httpdate`, `http_proxy`, `hyper_rustls` e `tower` (1).
- TLS:
  - `rustls` (390), `rustls_platform_verifier`, `rustls_native_certs` e `webpki`.
  - Provedores de criptografia: `ring` (142) e `aws_lc_rs` (68).
- SSE: nenhum crate dedicado (`eventsource-stream`, `reqwest-eventsource` etc. não aparecem). O parse é feito à mão com `futures_util::io::lines` sobre `BufReader<AsyncBody>`.
- WebSocket: `tungstenite` (18), `async_tungstenite` e `open_ai_websocket`.
- Runtime:
  - `tokio` (113), `tokio_util`, `tokio_socks` e `gpui_tokio`.
  - Executor GPUI: `scheduler`, `async_task` (224), `async_io` (20), `async_lock` (7), `futures_util/core/channel/executor` e `futures_lite`.
- Retry: crate interno `model_request_retry`. Não há `backoff`, `backon` nem `tokio-retry`.
- Outros: `serde_json` (96) e `chrono` (42), usado no reset de rate limit.

**Confiança.** Alta para a presença e ausência dos crates. Não há dado de versão.

**Evidência.**
- `~/Projects/delta/rust-crates-all.txt` (contagens).
- `~/Projects/delta/README.md` §3.1 (sem `.dep-v0`).
- `_misc/proxy_user_agent_and_read_timeout_01e85bf0.c:196-197,435-439` (`jamal_reqwest::Client::builder`, `use_rustls_tls`, `reqwest_client::RUNTIME` tokio).

---

## Notas para a spec do M3

- Classificar o erro antes de decidir o retry. Na referência, quem decide é a categoria; o status HTTP sozinho não basta. Quota e billing não têm retry, rate limit tem.
- Dois perfis de backoff:
  - rede e stream: curto, ~0,2 s ·2^n, 5 tentativas;
  - provider: 5 s ·2^(n−1), teto 40 s, 4 tentativas.
- `retry-after` sobrepõe o backoff e não tem teto. Jitter de +0 a 10%.
- Parse de `retry-after` só aceita inteiro. Para robustez, vale decidir na spec se aceitamos HTTP-date e `retry-after-ms`; a referência não aceita.
- No tool use, o input parcial é emitido como `Value` reparado (`fix_streamed_json`) a cada delta. O input final é validado no `content_block_stop`, com um evento de erro dedicado.
- O cancelamento é por drop. A referência não tem timeout de inatividade, o que é uma lacuna a decidir na spec.
