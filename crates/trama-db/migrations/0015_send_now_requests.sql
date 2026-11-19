-- O dono vivo confirma o cancelamento antes da abertura do substituto.
CREATE TABLE send_now_requests (
    turn_id BLOB PRIMARY KEY REFERENCES turns(id),
    next_turn_id BLOB NOT NULL UNIQUE CHECK (length(next_turn_id) = 16),
    owner BLOB NOT NULL CHECK (length(owner) = 16),
    provider_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    model_effort TEXT,
    content_json TEXT NOT NULL,
    content_version INTEGER NOT NULL
);
