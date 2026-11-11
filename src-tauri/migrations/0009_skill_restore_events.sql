ALTER TABLE sh_skill_restore_operations ADD COLUMN rollback_requested INTEGER NOT NULL DEFAULT 0
    CHECK (rollback_requested IN (0, 1));

CREATE TABLE sh_skill_restore_events (
    operation_id TEXT PRIMARY KEY NOT NULL REFERENCES sh_skill_restore_operations(id) ON DELETE RESTRICT,
    code TEXT NOT NULL CHECK (code IN ('SKILL_RESTORE_COMMITTED', 'SKILL_RESTORE_ROLLED_BACK')),
    occurred_at INTEGER NOT NULL CHECK (occurred_at >= 0)
);
