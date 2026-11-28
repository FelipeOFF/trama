-- The attachments of a thread (#150, L31): workspaces or checkouts the person added to a thread
-- with "Add Project to Thread", each known by an alias. The thread's own checkout stays the
-- primary one. Deleting the thread takes its attachments along; a checkout that goes away, such
-- as an isolated copy that was dropped, leaves every thread it was attached to.

CREATE TABLE thread_attachments (
    thread_id   BLOB    NOT NULL REFERENCES threads (id),
    alias       TEXT    NOT NULL CHECK (alias <> ''),
    checkout_id BLOB    NOT NULL REFERENCES checkouts (id) ON DELETE CASCADE,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (thread_id, alias),
    UNIQUE (thread_id, checkout_id)
) STRICT;

CREATE INDEX thread_attachments_checkout ON thread_attachments (checkout_id);
