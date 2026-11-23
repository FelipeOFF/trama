-- Os ambientes de cada turno (R04, R09, R15 e J48 do grill do M5): os citados no prompt que abriu o
-- turno, na ordem em que aparecem, o principal, as linhas de divergência da conferência e o bloco
-- de ambientes que o turno mandou ao modelo, que o turno seguinte compara com o dele. O turno de
-- agente ACP também grava os citados, que o turno ACP com ambientes vai ler.
--
-- E o ambiente onde cada tool call rodou, pelo `tool_use_id` dela no turno: o `@localmachine`
-- numa tool local. As tabelas nascem vazias: os turnos antigos rodaram todos na máquina local.

CREATE TABLE turn_environments (
    turn_id      BLOB PRIMARY KEY REFERENCES turns (id),
    thread_id    BLOB NOT NULL REFERENCES threads (id),
    environments TEXT NOT NULL,
    principal    TEXT NOT NULL CHECK (length(principal) > 0),
    divergences  TEXT NOT NULL,
    block        TEXT
) STRICT;

CREATE INDEX turn_environments_thread ON turn_environments (thread_id);

CREATE TABLE tool_environments (
    turn_id     BLOB NOT NULL REFERENCES turns (id),
    thread_id   BLOB NOT NULL REFERENCES threads (id),
    tool_use_id TEXT NOT NULL CHECK (length(tool_use_id) > 0),
    environment TEXT NOT NULL CHECK (length(environment) > 0),
    PRIMARY KEY (turn_id, tool_use_id)
) STRICT;

CREATE INDEX tool_environments_thread ON tool_environments (thread_id);
