-- The comment the person writes on an excerpt of a thread and has not sent yet (#177, L87), so it
-- comes back when the thread opens again, as the reference keeps pending comments in its
-- `CommentSet`. One per thread: the excerpt's group, with the comment being written as the last
-- entry of its chain, in JSON. It goes away with the thread, and a fork does not copy it.

CREATE TABLE IF NOT EXISTS comment_drafts (
    thread_id BLOB PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
    draft     TEXT NOT NULL
) STRICT;
