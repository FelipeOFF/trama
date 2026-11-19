-- Os marcadores da compactação da thread (H27): cada um troca, nos requests seguintes, as
-- mensagens da thread até a mensagem `through`, inclusive, pelo conteúdo dele. O transcript
-- guardado não muda.

CREATE UNIQUE INDEX messages_id_thread ON messages (id, thread_id);

CREATE TABLE thread_compactions (
    id              BLOB    PRIMARY KEY CHECK (length(id) = 16),
    thread_id       BLOB    NOT NULL REFERENCES threads (id),
    turn_id         BLOB    NOT NULL,
    through         BLOB    NOT NULL,
    content_json    TEXT    NOT NULL,
    content_version INTEGER NOT NULL CHECK (content_version >= 1),
    created_at      INTEGER NOT NULL,
    FOREIGN KEY (turn_id, thread_id) REFERENCES turns (id, thread_id),
    FOREIGN KEY (through, thread_id) REFERENCES messages (id, thread_id)
) STRICT;

CREATE INDEX thread_compactions_thread ON thread_compactions (thread_id);
