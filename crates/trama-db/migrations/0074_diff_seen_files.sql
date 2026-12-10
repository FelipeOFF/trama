-- The files the person marked as seen in the thread's review diff (#207, L149), as the
-- reference's `seen_revisions`: a mark holds for the revision of the file it was made on, so the
-- file shows as unseen again once it changes.
CREATE TABLE IF NOT EXISTS diff_seen_files (
    thread_id   BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    checkout_id BLOB NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    revision    TEXT NOT NULL,
    PRIMARY KEY (thread_id, checkout_id, path)
) STRICT;
