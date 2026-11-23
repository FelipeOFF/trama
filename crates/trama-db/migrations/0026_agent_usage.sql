-- O uso dos turnos de agente ACP (J25 e J43 do grill do M5). O custo que o agente informa é o
-- acumulado da sessão: cada turno grava em `agent_turn_costs` a diferença entre o acumulado do fim
-- do turno e a base da sessão naquela moeda, com a moeda e o modelo do turno, e a base passa a ser
-- o acumulado. A base fica em `agent_cost_baselines`, por sessão e por moeda, e sobrevive ao
-- `trama usage clear` e à poda, porque é estado da sessão. Os tokens de um turno com custo
-- informado ficam em `request_usage` com a moeda do agente, cobertos pelo custo dele; os outros
-- ficam com a moeda vazia, como na tabela diária. Um turno ACP em que o agente não informou nada
-- fica marcado em `turns`, para o `trama usage` contar quantos ficaram sem uso no período. As
-- tabelas nascem vazias e os turnos antigos ficam sem a marca.

CREATE TABLE agent_turn_costs (
    turn_id         BLOB    NOT NULL REFERENCES turns (id),
    thread_id       BLOB    NOT NULL REFERENCES threads (id),
    access_provider TEXT    NOT NULL CHECK (length(access_provider) > 0),
    model_provider  TEXT    NOT NULL CHECK (length(model_provider) > 0),
    model           TEXT    NOT NULL CHECK (length(model) > 0),
    currency        TEXT    NOT NULL CHECK (length(currency) > 0),
    amount          REAL    NOT NULL CHECK (amount >= 0),
    requested_at    INTEGER NOT NULL,
    local_day       TEXT    NOT NULL CHECK (local_day GLOB
                        '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    PRIMARY KEY (turn_id, currency)
) STRICT;

CREATE INDEX agent_turn_costs_thread ON agent_turn_costs (thread_id);

CREATE TABLE agent_cost_baselines (
    thread_id  BLOB NOT NULL REFERENCES threads (id),
    session_id TEXT NOT NULL CHECK (length(session_id) > 0),
    currency   TEXT NOT NULL CHECK (length(currency) > 0),
    amount     REAL NOT NULL CHECK (amount >= 0),
    PRIMARY KEY (thread_id, session_id, currency)
) STRICT;

ALTER TABLE request_usage ADD COLUMN currency TEXT NOT NULL DEFAULT '';

ALTER TABLE turns ADD COLUMN agent_without_usage INTEGER NOT NULL DEFAULT 0
    CHECK (agent_without_usage IN (0, 1));
