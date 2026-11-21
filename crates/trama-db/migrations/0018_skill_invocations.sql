-- As skills que o modelo carregou em cada thread pela tool `skill` (I13 do grill do M4b), uma linha
-- por invocação, na ordem em que aconteceram, com o `SKILL.md` de onde a skill veio. A listagem das
-- skills no prompt de sistema corta primeiro as descrições das menos invocadas, contadas aqui em
-- todas as threads (I53).

CREATE TABLE skill_invocations (
    id         INTEGER PRIMARY KEY,
    thread_id  BLOB    NOT NULL REFERENCES threads (id),
    turn_id    BLOB    NOT NULL REFERENCES turns (id),
    name       TEXT    NOT NULL CHECK (length(name) > 0),
    path       TEXT    NOT NULL,
    invoked_at INTEGER NOT NULL
) STRICT;

CREATE INDEX skill_invocations_thread ON skill_invocations (thread_id, id);

CREATE INDEX skill_invocations_name ON skill_invocations (name);
