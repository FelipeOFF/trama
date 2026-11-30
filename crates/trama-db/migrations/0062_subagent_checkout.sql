-- The checkout of a native subagent's profile (#185, L103): a child works in its own isolated
-- copy of the parent's checkout, or, as the built-in scout does, in the parent's live checkout
-- (`shared`). The profile fixes it when the child is made, so a later change of the settings does
-- not move a child that exists.

ALTER TABLE thread_children
    ADD COLUMN shared_checkout INTEGER NOT NULL DEFAULT 0 CHECK (shared_checkout IN (0, 1));
