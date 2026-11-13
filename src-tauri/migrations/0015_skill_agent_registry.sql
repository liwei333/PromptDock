CREATE TABLE sh_agents (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    platform TEXT NOT NULL,
    executable_path TEXT,
    version TEXT,
    detection_status TEXT NOT NULL CHECK (detection_status IN ('unknown', 'supported', 'unsupported', 'failed'))
);

CREATE TABLE sh_agent_roots (
    id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL REFERENCES sh_agents(id),
    display_path TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    root_identity TEXT NOT NULL,
    source TEXT NOT NULL,
    status TEXT NOT NULL,
    evidence TEXT NOT NULL,
    adapter_version INTEGER NOT NULL CHECK (adapter_version > 0),
    verified_at INTEGER NOT NULL,
    UNIQUE (agent_id, root_identity)
);

CREATE INDEX sh_agent_roots_identity_idx ON sh_agent_roots(root_identity);
