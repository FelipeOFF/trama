-- The retained tool outputs of a fork (#142, L43): the fork's transcript keeps the `out_…` handles of
-- the turns it copied, so the fork holds its own copy of their pages. A handle is now unique per
-- thread, and a new one is still drawn unused by any thread. Editing or deleting the origin no longer
-- touches the fork's pages.

CREATE TABLE tool_outputs_new (
    thread_id   BLOB    NOT NULL REFERENCES threads (id),
    handle      TEXT    NOT NULL CHECK (length(handle) = 16 AND handle GLOB 'out_*'),
    turn_id     BLOB    NOT NULL REFERENCES turns (id),
    tool_use_id TEXT    NOT NULL,
    pages       INTEGER NOT NULL CHECK (pages >= 1),
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (thread_id, handle)
) STRICT;

INSERT INTO tool_outputs_new (thread_id, handle, turn_id, tool_use_id, pages, created_at)
SELECT thread_id, handle, turn_id, tool_use_id, pages, created_at FROM tool_outputs;

ALTER TABLE tool_output_pages RENAME TO tool_output_pages_old;
ALTER TABLE tool_outputs RENAME TO tool_outputs_old;
ALTER TABLE tool_outputs_new RENAME TO tool_outputs;

CREATE TABLE tool_output_pages (
    thread_id BLOB    NOT NULL,
    handle    TEXT    NOT NULL,
    page      INTEGER NOT NULL CHECK (page >= 1),
    content   TEXT    NOT NULL,
    PRIMARY KEY (thread_id, handle, page),
    FOREIGN KEY (thread_id, handle) REFERENCES tool_outputs (thread_id, handle)
) STRICT;

INSERT INTO tool_output_pages (thread_id, handle, page, content)
SELECT outputs.thread_id, pages.handle, pages.page, pages.content
FROM tool_output_pages_old AS pages JOIN tool_outputs_old AS outputs USING (handle);

DROP TABLE tool_output_pages_old;
DROP TABLE tool_outputs_old;

CREATE INDEX tool_outputs_handle ON tool_outputs (handle);
CREATE INDEX tool_outputs_turn ON tool_outputs (turn_id);
