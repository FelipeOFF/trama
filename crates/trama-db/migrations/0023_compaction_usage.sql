-- O uso que falta das compactações pelo Jev (J24 do grill do M5): uma resposta do System One sem
-- uso não grava registro, e a compactação que ela fez fica marcada aqui, para o `trama usage`
-- contar quantas ficaram sem uso no período. Os marcadores gravados antes ficam sem a marca.

ALTER TABLE thread_compactions ADD COLUMN without_usage INTEGER NOT NULL DEFAULT 0
    CHECK (without_usage IN (0, 1));
