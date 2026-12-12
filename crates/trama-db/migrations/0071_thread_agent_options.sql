-- The options a thread chose for its external agent (#183), as the reference keeps the thread's
-- desired `agent_config`: the mode, the thinking level and the other config options the agent
-- announces (G10). Each value goes to the agent with `session/set_config_option` before the next
-- prompt of the thread on that agent; an option the thread never chose keeps the agent's value.

CREATE TABLE IF NOT EXISTS thread_agent_options (
    thread_id BLOB NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
    provider  TEXT NOT NULL,
    config_id TEXT NOT NULL,
    kind      TEXT NOT NULL CHECK (kind IN ('select', 'boolean')),
    value     TEXT NOT NULL,
    PRIMARY KEY (thread_id, provider, config_id)
) STRICT;
