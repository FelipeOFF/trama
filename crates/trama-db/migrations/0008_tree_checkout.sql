-- O checkout de cada árvore: o do disco importado no primeiro sync, ou o do repositório git de
-- onde a revisão foi lida. Uma árvore nascida de uma revisão não fica montada em checkout nenhum,
-- e é por este vínculo que uma linha do tempo dela, montada num diretório novo, vira checkout do
-- mesmo workspace.

ALTER TABLE trees ADD COLUMN checkout_id BLOB REFERENCES checkouts (id);

-- Até aqui toda árvore nascia do primeiro sync de um checkout, que monta a linha do tempo
-- principal dela.
UPDATE trees SET checkout_id = (
    SELECT mounts.checkout_id
    FROM timelines JOIN mounts ON mounts.timeline_id = timelines.id
    WHERE timelines.tree_id = trees.id AND timelines.origin_id IS NULL
    ORDER BY mounts.created_at, mounts.rowid
    LIMIT 1
);

CREATE INDEX trees_checkout ON trees (checkout_id);
