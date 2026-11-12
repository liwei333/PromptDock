CREATE TABLE sh_skill_migrations (
    id TEXT PRIMARY KEY NOT NULL,
    plan_hash TEXT NOT NULL CHECK(length(plan_hash) = 64 AND plan_hash NOT GLOB '*[^0-9a-f]*'),
    source_identity TEXT NOT NULL CHECK(length(source_identity) > 0),
    library_id TEXT NOT NULL REFERENCES sh_libraries(id) ON DELETE RESTRICT,
    plan_json TEXT NOT NULL CHECK(json_valid(plan_json) AND json_type(plan_json) = 'object'),
    state TEXT NOT NULL CHECK(state IN ('approved', 'central_verified')),
    ownership_confirmed INTEGER NOT NULL CHECK(ownership_confirmed = 1),
    approved_at INTEGER NOT NULL CHECK(approved_at >= 0),
    central_skill_id TEXT REFERENCES sh_skills(id) ON DELETE RESTRICT,
    central_revision_id TEXT REFERENCES sh_skill_revisions(id) ON DELETE RESTRICT,
    central_identity TEXT,
    central_verified_at INTEGER,
    CHECK(
        (state = 'approved' AND central_skill_id IS NULL AND central_revision_id IS NULL
         AND central_identity IS NULL AND central_verified_at IS NULL)
        OR
        (state = 'central_verified' AND central_skill_id IS NOT NULL AND central_revision_id IS NOT NULL
         AND central_identity IS NOT NULL AND length(central_identity) > 0
         AND central_verified_at IS NOT NULL AND central_verified_at >= approved_at)
    )
);

CREATE UNIQUE INDEX idx_sh_skill_migrations_source ON sh_skill_migrations(source_identity);
