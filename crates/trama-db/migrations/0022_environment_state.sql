-- O estado de cada ambiente remoto (R17 e J46 do grill do M5), pelo nome da chave
-- `environments.<nome>` das settings, que é a única identidade dele (J49): a chave do host que a
-- pessoa aceitou e quando o último teste rodou. A definição do ambiente e o caminho do checkout
-- de cada workspace ficam nas settings, e a senha ou a chave própria, nas credenciais cifradas.
-- A tabela nasce vazia: nenhum ambiente foi testado antes dela.

CREATE TABLE environment_state (
    name           TEXT    PRIMARY KEY CHECK (length(name) > 0),
    host_key       TEXT    CHECK (host_key IS NULL OR length(host_key) > 0),
    last_tested_at INTEGER CHECK (last_tested_at IS NULL OR last_tested_at >= 0)
) STRICT;
