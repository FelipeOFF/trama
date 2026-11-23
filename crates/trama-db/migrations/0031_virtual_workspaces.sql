-- O workspace virtual (#131, K31 a K38 do grill do M5b): um workspace sem pasta própria, com a
-- raiz numa pasta gerenciada pela instância e uma lista de membros, pastas em caminhos quaisquer.
-- Cada membro é um checkout do workspace com um apelido, único no workspace. A thread na raiz de
-- um workspace virtual trabalha em todos os membros, e o membro principal dela, a pasta inicial
-- do terminal e do agente ACP, fica gravado na thread.

ALTER TABLE workspaces ADD COLUMN kind TEXT NOT NULL DEFAULT 'directory'
    CHECK (kind IN ('directory', 'virtual'));

ALTER TABLE checkouts ADD COLUMN member_alias TEXT;

CREATE UNIQUE INDEX checkouts_member_alias ON checkouts (workspace_id, member_alias)
    WHERE member_alias IS NOT NULL;

ALTER TABLE threads ADD COLUMN primary_checkout_id BLOB;
