CREATE TABLE sh_library_relocations (
    id TEXT PRIMARY KEY NOT NULL,
    library_id TEXT NOT NULL REFERENCES sh_libraries(id) ON DELETE RESTRICT,
    plan_json TEXT NOT NULL CHECK (json_valid(plan_json) AND json_type(plan_json) = 'object'),
    plan_hash TEXT NOT NULL CHECK (length(plan_hash) = 64),
    state TEXT NOT NULL CHECK (state IN ('prepared', 'committed', 'cancelled')),
    rollback_requested INTEGER NOT NULL DEFAULT 0 CHECK (rollback_requested IN (0, 1)),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    finished_at INTEGER,
    CHECK (state <> 'committed' OR rollback_requested = 0),
    CHECK ((state = 'prepared' AND finished_at IS NULL)
        OR (state <> 'prepared' AND finished_at IS NOT NULL AND finished_at >= created_at))
);

CREATE UNIQUE INDEX idx_sh_library_relocation_prepared
    ON sh_library_relocations(state) WHERE state = 'prepared';
