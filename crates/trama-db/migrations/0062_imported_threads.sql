-- The threads brought from another app (#192), for now the ones of the Delta's own engine. A
-- thread keeps the id it had there, so a second import finds it instead of making another, and
-- each segment of its transcript keeps a key that stays the same between exports, with the turn
-- it went into, so a thread that grew there receives only the new segments. A turn with an
-- imported segment ran in the other app: its model is the one there, kept for display (L126).

CREATE TABLE imported_threads (
    thread_id   BLOB    PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
    source      TEXT    NOT NULL CHECK (length(source) > 0),
    source_id   TEXT    NOT NULL CHECK (length(source_id) > 0),
    imported_at INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    UNIQUE (source, source_id)
) STRICT;

CREATE TABLE imported_segments (
    thread_id  BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    source_key TEXT NOT NULL CHECK (length(source_key) > 0),
    turn_id    BLOB NOT NULL REFERENCES turns (id) ON DELETE CASCADE,
    PRIMARY KEY (thread_id, source_key)
) STRICT;

CREATE INDEX imported_segments_turn ON imported_segments (turn_id);
