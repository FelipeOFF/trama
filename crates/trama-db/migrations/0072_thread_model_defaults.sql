-- The threads on the default model (L187): the person chose "Default" in the model selector, and
-- each turn without a model asked runs on the default (the `model` setting or the H17 order), as
-- it stands then, instead of on the model of the thread's last turn. A turn that asks for a model
-- takes the thread out of here.

CREATE TABLE IF NOT EXISTS thread_model_defaults (
    thread_id BLOB PRIMARY KEY NOT NULL REFERENCES threads (id) ON DELETE CASCADE
) STRICT;
