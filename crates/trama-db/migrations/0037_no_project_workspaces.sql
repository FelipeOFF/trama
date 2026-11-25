-- The thread without a project (#155, L42): it runs in a folder of its own inside the instance,
-- with no git. The folder is the checkout of a workspace the person never sees, one per thread,
-- listed here so the lists of projects leave it out and show its threads under "Threads".

CREATE TABLE no_project_workspaces (
    workspace_id BLOB PRIMARY KEY REFERENCES workspaces (id) ON DELETE CASCADE
) STRICT;
