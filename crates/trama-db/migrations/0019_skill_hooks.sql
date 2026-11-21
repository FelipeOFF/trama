-- Os hooks do frontmatter das skills invocadas (I13 do grill do M4b). Cada invocação guarda o bloco
-- `hooks` da skill como ele estava, em JSON, para os hooks valerem até o fim da thread, mesmo num
-- turno de outro processo. Um hook `once` que rodou bem sai: a linha diz a invocação e a posição
-- dele entre os hooks do bloco.

ALTER TABLE skill_invocations ADD COLUMN hooks TEXT;

CREATE TABLE skill_hooks_spent (
    invocation_id INTEGER NOT NULL REFERENCES skill_invocations (id),
    position      INTEGER NOT NULL CHECK (position >= 0),
    spent_at      INTEGER NOT NULL,
    PRIMARY KEY (invocation_id, position)
) STRICT;
