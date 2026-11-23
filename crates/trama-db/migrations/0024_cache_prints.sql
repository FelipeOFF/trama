-- A impressão de cache de cada request de conversa (J15 e J36 do grill do M5), para a detecção de
-- quebra comparar um request com o anterior do mesmo modelo. A impressão é um JSON só com nomes e
-- hashes: o hash e a ordem das tools, o hash de cada seção do system prompt pelo nome, os
-- parâmetros (modelo, effort, thinking e TTL), o hash de cada mensagem e quantas compactações a
-- thread tinha, sem nenhum texto do request. O TTL pedido e a hora de início já estão no registro.
-- Os registros anteriores e os pedidos auxiliares ficam sem impressão e não servem de anterior.

ALTER TABLE request_usage ADD COLUMN cache_print TEXT;
ALTER TABLE request_usage ADD COLUMN explicit_cache_marker INTEGER
    CHECK (explicit_cache_marker IN (0, 1)
           AND (cache_print IS NULL) = (explicit_cache_marker IS NULL));
