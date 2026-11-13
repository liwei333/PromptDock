CREATE TABLE sh_codex_installation_checks (
    agent_id TEXT PRIMARY KEY NOT NULL REFERENCES sh_agents(id),
    selected_path TEXT NOT NULL,
    canonical_path TEXT,
    bundle_identity TEXT,
    executable_identity TEXT,
    status TEXT NOT NULL CHECK (status IN ('supported', 'unsupported', 'failed')),
    evidence TEXT NOT NULL,
    version TEXT,
    version_evidence TEXT,
    adapter_version INTEGER NOT NULL CHECK (adapter_version > 0),
    verified_at INTEGER NOT NULL,
    CHECK ((status = 'supported' AND canonical_path IS NOT NULL
            AND bundle_identity IS NOT NULL AND executable_identity IS NOT NULL
            AND version_evidence IS NOT NULL)
        OR (status != 'supported' AND version IS NULL AND version_evidence IS NULL))
);
