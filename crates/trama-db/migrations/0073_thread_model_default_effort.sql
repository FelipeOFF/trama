-- The thinking effort a thread on the default model chose (L190): it is kept apart from the choice
-- of model, so choosing a level leaves the thread on the default. The level holds for the model
-- the default resolves to at each turn; a model without the level runs on its own default effort.
-- A thread on the default with no row here runs on the model's default effort, and leaving the
-- default drops the row.

CREATE TABLE IF NOT EXISTS thread_model_default_efforts (
    thread_id BLOB PRIMARY KEY NOT NULL
        REFERENCES thread_model_defaults (thread_id) ON DELETE CASCADE,
    effort    TEXT NOT NULL
) STRICT;
