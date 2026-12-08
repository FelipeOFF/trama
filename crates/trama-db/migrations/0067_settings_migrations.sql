-- The one-time changes the app still has to make to the settings files (#212): each row is one,
-- by name, and goes away once the app made it. The first is turning on the known agents that
-- already have threads (L143), which starts pending in every database.

CREATE TABLE IF NOT EXISTS settings_migrations (
    name TEXT PRIMARY KEY
) STRICT;

INSERT OR IGNORE INTO settings_migrations (name) VALUES ('enable-agents-with-threads');
