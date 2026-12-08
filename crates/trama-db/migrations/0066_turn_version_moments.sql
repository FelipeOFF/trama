-- Existing records were made at the end of a turn. Preserve their version IDs and timestamps.
CREATE TABLE turn_versions_with_moments (
    turn_id     BLOB    NOT NULL REFERENCES turns (id) ON DELETE CASCADE,
    checkout_id BLOB    NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    moment      TEXT    NOT NULL CHECK (moment IN ('start', 'end')),
    version_id  INTEGER NOT NULL REFERENCES tree_versions (id) ON DELETE CASCADE,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY (turn_id, checkout_id, moment)
) STRICT;

INSERT INTO turn_versions_with_moments (turn_id, checkout_id, moment, version_id, recorded_at)
SELECT turn_id, checkout_id, 'end', version_id, recorded_at FROM turn_versions ORDER BY rowid;

DROP TABLE turn_versions;
ALTER TABLE turn_versions_with_moments RENAME TO turn_versions;

CREATE INDEX turn_versions_by_version ON turn_versions (version_id);
CREATE INDEX turn_versions_by_checkout ON turn_versions (checkout_id);
