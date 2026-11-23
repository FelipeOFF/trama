-- As outras threads do checkout que cada turno viu (#127, K06 e K07 do grill do M5b): as raízes
-- das famílias com turno aberto e reserva viva no mesmo checkout, na última conferência do
-- turno, e o bloco `<checkout-threads>` que vale nele, mandado agora ou num turno anterior, que a
-- conferência seguinte compara com o dela. A tabela nasce vazia: sem registro, a thread nunca
-- mandou o bloco.

CREATE TABLE turn_checkout_threads (
    turn_id   BLOB PRIMARY KEY REFERENCES turns (id),
    thread_id BLOB NOT NULL REFERENCES threads (id),
    threads   TEXT NOT NULL,
    block     TEXT
) STRICT;

CREATE INDEX turn_checkout_threads_thread ON turn_checkout_threads (thread_id);
