CREATE TABLE sh_workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    display_path TEXT,
    canonical_path TEXT,
    identity TEXT UNIQUE,
    CHECK (
        (id = 'global' AND kind = 'global' AND display_path IS NULL
            AND canonical_path IS NULL AND identity IS NULL)
        OR
        (id != 'global' AND kind = 'project' AND display_path IS NOT NULL
            AND canonical_path IS NOT NULL AND identity IS NOT NULL)
    )
);

INSERT INTO sh_workspaces (id, kind) VALUES ('global', 'global');

CREATE TABLE sh_agent_root_workspaces (
    root_id TEXT NOT NULL REFERENCES sh_agent_roots(id),
    workspace_id TEXT NOT NULL REFERENCES sh_workspaces(id),
    PRIMARY KEY (root_id, workspace_id)
);

CREATE INDEX sh_agent_root_workspaces_workspace_idx ON sh_agent_root_workspaces(workspace_id);

INSERT INTO sh_agent_root_workspaces (root_id, workspace_id)
SELECT id, 'global' FROM sh_agent_roots;
