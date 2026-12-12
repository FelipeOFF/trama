-- Grok Build becomes the sixth known agent (L180). A database where the first change of the
-- switches already ran gets its own pending change, which turns on only Grok Build when it already
-- has threads; in a new database both are pending and the first one covers it too.
INSERT OR IGNORE INTO settings_migrations (name) VALUES ('enable-grok-build-with-threads');

-- As 0068 did for the other agents of the registry (L175): the Delta threads of `grok-build` that
-- came in read-only open in the known agent, keeping the turn and the import key of the notice.
CREATE TEMP TABLE delta_grok_build_unlock AS
SELECT origin.thread_id, marker.turn_id
FROM imported_threads AS origin
JOIN imported_segments AS marker ON marker.thread_id = origin.thread_id
JOIN turns AS notice ON notice.id = marker.turn_id
WHERE origin.source = 'delta' AND origin.read_only IS NOT NULL
  AND marker.source_key = 'trama:acp-session-notice'
  AND notice.provider_id = 'grok-build';

UPDATE messages AS message
SET content_json = json_set(
    message.content_json,
    '$.blocks[0].title', 'Grok Build hasn''t seen this conversation',
    '$.blocks[0].description', 'This thread was imported from Delta. Your next message starts a new '
        || 'Grok Build session with the conversation so far.'
)
FROM delta_grok_build_unlock AS unlocked
WHERE message.thread_id = unlocked.thread_id AND message.turn_id = unlocked.turn_id
  AND message.role = 'assistant' AND message.seq = 0
  AND CASE WHEN json_valid(message.content_json)
           THEN json_extract(message.content_json, '$.blocks[0].block') END = 'notice';

UPDATE imported_threads SET read_only = NULL
WHERE thread_id IN (SELECT thread_id FROM delta_grok_build_unlock);

DROP TABLE delta_grok_build_unlock;
