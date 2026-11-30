-- How long each tool call ran (#137), for the "18ms" of a command's card in the transcript, as
-- the reference keeps the timing of its agent terminals. The table starts empty: the calls of the
-- turns before it show no time. Deleting a turn deletes its times, and a fork copies them with
-- its turns.

CREATE TABLE IF NOT EXISTS tool_durations (
    turn_id     BLOB    NOT NULL REFERENCES turns (id) ON DELETE CASCADE,
    tool_use_id TEXT    NOT NULL CHECK (length(tool_use_id) > 0),
    duration_ms INTEGER NOT NULL CHECK (duration_ms >= 0),
    PRIMARY KEY (turn_id, tool_use_id)
) STRICT;
