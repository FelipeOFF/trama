-- The registry IDs adopted in L175 already identify these threads in their stored ACP notice.
-- Keep that notice's turn and import key so continuation picks the same agent and reimport
-- recognizes the notice.
CREATE TEMP TABLE delta_acp_unlock AS
WITH known_agents (id, name) AS (
    VALUES ('codex-acp', 'Codex'),
           ('gemini', 'Gemini CLI'),
           ('antigravity-acp', 'Google Antigravity'),
           ('kimi-code', 'Kimi Code')
)
SELECT origin.thread_id, marker.turn_id, known_agents.name
FROM imported_threads AS origin
JOIN imported_segments AS marker ON marker.thread_id = origin.thread_id
JOIN turns AS notice ON notice.id = marker.turn_id
JOIN known_agents ON known_agents.id = notice.provider_id
WHERE origin.source = 'delta' AND origin.read_only IS NOT NULL
  AND marker.source_key = 'trama:acp-session-notice';

UPDATE messages AS message
SET content_json = json_set(
    message.content_json,
    '$.blocks[0].title', unlocked.name || ' hasn''t seen this conversation',
    '$.blocks[0].description', 'This thread was imported from Delta. Your next message starts a new '
        || unlocked.name || ' session with the conversation so far.'
)
FROM delta_acp_unlock AS unlocked
WHERE message.thread_id = unlocked.thread_id AND message.turn_id = unlocked.turn_id
  AND message.role = 'assistant' AND message.seq = 0
  AND CASE WHEN json_valid(message.content_json)
           THEN json_extract(message.content_json, '$.blocks[0].block') END = 'notice';

UPDATE imported_threads SET read_only = NULL
WHERE thread_id IN (SELECT thread_id FROM delta_acp_unlock);

DROP TABLE delta_acp_unlock;
