CREATE TABLE sh_skill_restore_operations (
    id TEXT PRIMARY KEY NOT NULL,
    skill_id TEXT NOT NULL REFERENCES sh_skills(id) ON DELETE RESTRICT,
    before_revision_id TEXT NOT NULL REFERENCES sh_skill_snapshots(revision_id) ON DELETE RESTRICT,
    target_revision_id TEXT NOT NULL REFERENCES sh_skill_snapshots(revision_id) ON DELETE RESTRICT,
    plan_hash TEXT NOT NULL CHECK (length(plan_hash) = 64),
    intent_json TEXT NOT NULL CHECK (json_valid(intent_json) AND json_type(intent_json) = 'object'),
    state TEXT NOT NULL CHECK (state IN ('prepared', 'committed', 'rolled_back')),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    CHECK (before_revision_id <> target_revision_id)
);

CREATE UNIQUE INDEX idx_sh_skill_restore_prepared
    ON sh_skill_restore_operations(skill_id) WHERE state = 'prepared';
