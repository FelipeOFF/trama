-- The base of the diff the person chose in a thread (#207, L199), and the "seen" marks per base
-- (L200). Without a row in thread_diff_bases the thread has no choice and the diff opens with the
-- setting `file_pane.default_diff_base`. With Branch, thread_diff_base_branches holds the branch
-- picked in each checkout; without a row for a checkout, the default branch.
--
-- The marks kept before had no base, so they are dropped: a mark holds for the base it was made
-- in, keyed by what the person chose (`branch`, `branch:<name>`, `last_commit`, `last_turn`).
DROP TABLE IF EXISTS diff_seen_files;

CREATE TABLE diff_seen_files (
    thread_id   BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    checkout_id BLOB NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    base        TEXT NOT NULL,
    path        TEXT NOT NULL,
    revision    TEXT NOT NULL,
    PRIMARY KEY (thread_id, checkout_id, base, path)
) STRICT;

CREATE TABLE IF NOT EXISTS thread_diff_bases (
    thread_id BLOB PRIMARY KEY NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    kind      TEXT NOT NULL CHECK (kind IN ('branch', 'last_commit', 'last_turn'))
) STRICT;

CREATE TABLE IF NOT EXISTS thread_diff_base_branches (
    thread_id   BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    checkout_id BLOB NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    branch      TEXT NOT NULL,
    PRIMARY KEY (thread_id, checkout_id)
) STRICT;
