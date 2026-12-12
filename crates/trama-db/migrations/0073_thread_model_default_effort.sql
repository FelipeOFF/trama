-- L190: thinking effort belongs to the thread and model, independently of Default (L189).
-- NULL resets a level, including a legacy effort carried by the model of the previous turn.
CREATE TABLE IF NOT EXISTS thread_model_efforts (
    thread_id   BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    provider_id TEXT NOT NULL,
    model_id    TEXT NOT NULL,
    effort      TEXT,
    PRIMARY KEY (thread_id, provider_id, model_id)
) STRICT;
