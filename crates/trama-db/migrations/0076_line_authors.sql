-- Line authorship (#209, L151): who wrote each line of a file, by the absolute path. Each write
-- of an agent (a provider's tool or an ACP agent's turn) or of the person (the file editor)
-- compares the file with its previous text and records the writer of the lines it changed; the
-- other lines keep theirs. `content` is the text the lines describe, against which the next write,
-- or the file as it is now, is compared. `person_at` is when the person last saved the file from
-- the editor, which an ACP turn open at the time does not take as the agent's (L163).

CREATE TABLE IF NOT EXISTS line_authorship (
    path       TEXT    PRIMARY KEY,
    content    TEXT    NOT NULL,
    person_at  INTEGER,
    updated_at INTEGER NOT NULL
) STRICT;

-- The runs of lines with the same writer: from `first_line` (0-based), `lines` lines. A line in no
-- run has no author. A run without thread is the person's.
CREATE TABLE IF NOT EXISTS line_authors (
    path       TEXT    NOT NULL REFERENCES line_authorship (path),
    first_line INTEGER NOT NULL,
    lines      INTEGER NOT NULL,
    thread_id  BLOB    REFERENCES threads (id),
    turn_id    BLOB,
    written_at INTEGER NOT NULL,
    PRIMARY KEY (path, first_line)
) STRICT;

CREATE INDEX IF NOT EXISTS line_authors_thread ON line_authors (thread_id);
