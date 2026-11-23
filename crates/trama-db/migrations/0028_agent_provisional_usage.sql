-- A estimativa provisória dos turnos de agente ACP sem custo informado (J43 do grill do M5).
--
-- Os tokens de um turno em que o agente não informou custo ficam em `request_usage` com a moeda
-- vazia, e o relatório os precifica como estimativa. Cada um entra aqui com a sessão ACP do turno.
-- Quando a sessão informa o próximo custo acumulado, ele já cobre esses turnos: os registros vão
-- para a moeda do custo, na tabela de requests e na diária, e saem daqui. Uma sessão que nunca
-- informa custo fica com a estimativa. Um registro apagado, pela poda, pelo `trama usage clear` ou
-- com a thread, sai daqui junto.

CREATE TABLE agent_provisional_usage (
    request_id INTEGER NOT NULL PRIMARY KEY REFERENCES request_usage (id) ON DELETE CASCADE,
    thread_id  BLOB    NOT NULL,
    session_id TEXT    NOT NULL CHECK (length(session_id) > 0)
) STRICT;

CREATE INDEX agent_provisional_usage_session ON agent_provisional_usage (thread_id, session_id);
