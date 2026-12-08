-- The tree's state at the start and at the end of each turn (#205, L147, L172): a turn, of a
-- provider or of an ACP agent, syncs the thread's checkout before its tools and at its end, and
-- records the heads of the timeline mounted in it, so the file pane can show a file as it was before
-- the thread's last turn.
--
-- A state is kept once per timeline: a turn that left the tree as it was points to the state the
-- earlier turn recorded. Compacting the tree drops the states of its timelines, whose heads the
-- new epoch no longer has.

CREATE TABLE IF NOT EXISTS tree_versions (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    timeline_id BLOB    NOT NULL REFERENCES timelines (id) ON DELETE CASCADE,
    heads       BLOB    NOT NULL,
    created_at  INTEGER NOT NULL,
    UNIQUE (timeline_id, heads)
) STRICT;

-- One row for each checkout the turn synced, at its start and at its end: the thread's and the
-- repositories inside it.
CREATE TABLE IF NOT EXISTS turn_versions (
    turn_id     BLOB    NOT NULL REFERENCES turns (id) ON DELETE CASCADE,
    checkout_id BLOB    NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    moment      TEXT    NOT NULL CHECK (moment IN ('start', 'end')),
    version_id  INTEGER NOT NULL REFERENCES tree_versions (id) ON DELETE CASCADE,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (turn_id, checkout_id, moment)
) STRICT;

CREATE INDEX IF NOT EXISTS turn_versions_by_version ON turn_versions (version_id);
CREATE INDEX IF NOT EXISTS turn_versions_by_checkout ON turn_versions (checkout_id);
