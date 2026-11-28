-- Compact Now records a marker after the turn ends. The next turn can recognize it
-- even when it runs in a different process or both operations have the same timestamp.
CREATE TABLE IF NOT EXISTS manual_compactions (
    id BLOB PRIMARY KEY REFERENCES thread_compactions (id) ON DELETE CASCADE
) STRICT;

CREATE INDEX IF NOT EXISTS request_usage_latest_conversation
    ON request_usage (thread_id, requested_at DESC, id DESC) WHERE purpose = 'conversation';
