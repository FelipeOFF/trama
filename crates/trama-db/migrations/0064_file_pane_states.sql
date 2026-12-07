-- What each thread's file pane shows (#201), so it comes back when the thread opens again, also
-- after a restart, as the reference keeps it in `StoredThreadState::pane_state`: the splits with
-- their shares, each leaf's files and active tab, the active leaf and the zoom, as the app's
-- versioned JSON. It goes away with the thread, and a fork does not copy it.

CREATE TABLE IF NOT EXISTS file_pane_states (
    thread_id BLOB PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
    state     TEXT NOT NULL
) STRICT;
