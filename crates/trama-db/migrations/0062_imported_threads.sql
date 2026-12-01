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
    prose      TEXT,
    PRIMARY KEY (thread_id, source_key)
) STRICT;

CREATE INDEX imported_segments_turn ON imported_segments (turn_id);

-- A copy can first show an unfinished response. A later copy may complete that imported turn.
DROP TRIGGER turns_final_is_final;
CREATE TRIGGER turns_final_is_final
BEFORE UPDATE OF state ON turns
WHEN OLD.state IN ('completed', 'cancelled', 'failed')
AND NOT (
    OLD.state = 'cancelled' AND NEW.state = 'completed'
    AND EXISTS (SELECT 1 FROM imported_segments AS segment
                JOIN imported_threads AS origin ON origin.thread_id = segment.thread_id
                WHERE segment.turn_id = OLD.id AND segment.thread_id = OLD.thread_id)
)
BEGIN
    SELECT RAISE(ABORT, 'turno em estado final não muda');
END;
