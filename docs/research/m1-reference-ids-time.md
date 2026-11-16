# Pesquisa M1 — ids e tempo no app de referência

Coletado em 2026-11-16 do código decompilado e dos símbolos, só como referência de comportamento.

## 1. Ids
- Resposta: ids novos e aleatórios são UUID v4 (getentropy, nibble de versão 4, variante RFC). Ids que precisam ser determinísticos (chave externa de ACP, mensagem de subagente, repositório remoto) usam UUID v5, e um deles força o nibble para 8 depois do hash. Não existe v7 no binário. `app_threads.id` não é um UUID: é base64 de um msgpack `[uuid de 16 bytes do history, [u64, ActorIdStub]]`, por isso o texto começa com `ksQQ`. `workspace_id`, `history_id` e `app_repositories.id` são BLOB de 16 bytes de um UUID. Quando um UUID vira texto, sai hifenizado em minúsculas, com 36 caracteres.
- Confiança: alta para v4/v5, para a ausência de v7 e para os BLOBs de 16 bytes. Média para o formato do `thread id`: a estrutura é clara, mas o alfabeto base64 (padrão ou URL-safe, com ou sem padding) não aparece no código. O `workspace_id` gravado em `app_threads` sai de uma constante de 16 bytes cujo valor não recuperei.
- Evidência:
  - `decompiled/_misc/new_uuid_07b92498.c:27` — `Client::new_uuid` — `| 0x4000` (versão 4), variante `0x80` na linha 24, `_getentropy` na 38
  - `decompiled/_misc/new_v4_08df88c0.c:3` — `Uuid::new_v4` — corpo idêntico ao `new_uuid`, então o `new_uuid` é v4 inline
  - `decompiled/_misc/new_07f5109c.c:27` — `ActorUuid::new` — também v4
  - `decompiled/_misc/new_06c50e5c.c:27` — `AgentMessageId::new` — também v4
  - `decompiled/_misc/persistence_uuid_07f6c808.c:48` — `RemoteRepositoryId::persistence_uuid` — `new_v5` sobre o ULID em minúsculas
  - `decompiled/_misc/account_thread_catalog_history_id_07653968.c:34` — `& 0xf | 0x80` — v5 regravado como versão 8
  - grep em `decompiled/` — métodos de `Uuid`: só `new_v4`, `new_v5`, `from_slice`, `parse_str`; nada de `now_v7`, `new_v7` ou `Timestamp`
  - `decompiled/_misc/fmt_090e7938.c:25` — `ThreadId Display` — `0x92`, bin de 16 bytes, uint, `ActorIdStub`, depois `base64 ... encode` (l. 42)
  - `decompiled/_misc/from_str_06ff7864.c:70` — `ThreadId FromStr` — base64 decode, `Uuid`, `TimelineId` (l. 108)
  - `catalogs/catalog-deeplinks.txt:13` — `trama://thread/ks` — bate com o prefixo base64 de `92 c4 10`
  - `decompiled/_misc/thread_row_identity_02268120.c:30` — `thread_row_identity` — `id` TEXT vem do `Display`; segundo valor é BLOB de 16 bytes constante (l. 42–55)
  - `decompiled/_misc/load_state_07dc4494.c:458` — `Uuid::from_slice`, "invalid app_repositories id"
  - `decompiled/_misc/fmt_07f891fc.c:83` — `HistoryId Display` — 36 caracteres com hífens
  - `tramadb-stats.json:159` — `45acddfa-ca22-4276-…` — v4 hifenizado em minúsculas; as linhas 261 e 267 mostram ids versão 8
  - `decompiled/_misc/fmt_08709568.c:24` — `entity_ids::ThreadId` — `thread_` + ULID em minúsculas (id de nuvem, não de `app_threads`)

## 2. Tempo
- Resposta: os timestamps das linhas do app usam milissegundos inteiros desde a época Unix, em UTC. `created_at` vem de `utc_now_millis` na criação da thread. `last_prompted_at` usa o tipo `UnixTimeMs` e só sobe. Colunas `*_ms` declaram a unidade no nome. O relógio da thread e do workspace vem de um `Scheduler` que devolve um `chrono` `DateTime<Utc>` e pode ser trocado em teste. O tramadb lê `SystemTime::now()` direto. Segundos e nanossegundos só aparecem fora do banco (instalação de agente, mtime de arquivo).
- Confiança: alta para `created_at`, `last_prompted_at` e `*_ms`. Baixa para `last_used_at`, `reclaimed_at` e `local_content_evict_after`: não achei quem grava esses campos, então a unidade não ficou provada (provavelmente ms, pelo padrão).
- Evidência:
  - `decompiled/_misc/wall_clock_millis_07b88f24.c:16` — `wall_clock_millis` — `SystemTime::now`, `duration_since` época, `secs*1000 + nanos/1e6` (l. 21); erro vira 0
  - `decompiled/_misc/utc_now_millis_02262a24.c:25` — `workspace::utc_now_millis` — relógio do `Scheduler` para dias×86400×1000 (l. 61–63)
  - `decompiled/_misc/insert_thread_with_external_identity_0225a64c.c:586` — `utc_now_millis` chamado ao inserir a thread
  - `decompiled/_misc/last_prompted_at_for_user_06fc3f6c.c:34` — `thread::generation::UnixTimeMs`
  - `decompiled/_misc/raise_thread_last_prompted_at_0224e388.c:34` — só grava se o valor novo for maior
  - `decompiled/_misc/current_time_06fc75ac.c:47` — `Thread::current_time` — ms, com piso em 0 (l. 50)
  - `decompiled/_misc/unix_time_millis_053b51b8.c:18` — telemetria também em ms
  - `tramadb-schema.sql:348` — `created_at_ms`; `:192` `last_epoch_began_at_ms`; `:121–122` `created_at`/`last_prompted_at` INTEGER
  - `decompiled/_misc/current_time_083aec18.c:21` — `RealFsDirectory::current_time` — nanossegundos (fs, fora das linhas do app)
  - `decompiled/_misc/unix_seconds_0482de98.c:18` — `agent_installation::unix_seconds` — segundos (fora do banco)
