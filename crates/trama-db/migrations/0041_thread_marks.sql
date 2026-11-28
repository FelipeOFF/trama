-- What the person keeps on a thread from its context menu (#143, L32): whether it is pinned and
-- bookmarked, since when, and the indicator of its last merge until the person clears it ("Clear
-- Merge Indicators"). A thread the person marks as unread stays unread until it is opened again.

CREATE TABLE thread_marks (
    thread_id     BLOB    PRIMARY KEY REFERENCES threads (id),
    pinned_at     INTEGER,
    bookmarked_at INTEGER,
    merge_result  TEXT    CHECK (merge_result IN ('merged', 'failed'))
) STRICT;

ALTER TABLE thread_reads
    ADD COLUMN marked_unread INTEGER NOT NULL DEFAULT 0 CHECK (marked_unread IN (0, 1));
