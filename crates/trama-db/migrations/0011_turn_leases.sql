-- A reserva dos turnos (H10): o processo que executa um turno grava quem ele é e até quando a
-- reserva vale, e a renova enquanto o turno anda. Um turno aberto com a reserva vencida ficou sem
-- dono, como o de um processo que morreu. Um turno que ninguém reservou não tem as duas colunas.

ALTER TABLE turns ADD COLUMN lease_owner BLOB
    CHECK (lease_owner IS NULL OR length(lease_owner) = 16);

ALTER TABLE turns ADD COLUMN lease_expires_at INTEGER
    CHECK ((lease_owner IS NULL) = (lease_expires_at IS NULL));
