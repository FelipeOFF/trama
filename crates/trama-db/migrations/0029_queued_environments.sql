-- Os ambientes que um prompt na fila cita (R04, R09 e a decisão 10 da revisão final do M5).
--
-- O prompt que entra na fila de uma thread com um turno aberto guarda os ambientes citados, na
-- ordem, o principal e as divergências da conferência, com os mesmos formatos de
-- `turn_environments`. Quando o fim do turno abre o turno seguinte com a fila, ele grava esses
-- ambientes como os do turno novo. Uma mensagem sem ambiente citado fica com as três colunas
-- vazias, como as que já estavam na fila.

ALTER TABLE queued_messages ADD COLUMN environments TEXT;
ALTER TABLE queued_messages ADD COLUMN principal TEXT CHECK (principal IS NULL OR length(principal) > 0);
ALTER TABLE queued_messages ADD COLUMN divergences TEXT;
