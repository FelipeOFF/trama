-- A reserva identifica o runtime; este vínculo identifica a cadeia de turnos de cada handle.
CREATE TABLE queue_successors (
    ended_turn_id BLOB PRIMARY KEY REFERENCES turns(id),
    next_turn_id BLOB NOT NULL UNIQUE REFERENCES turns(id)
);
