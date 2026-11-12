CREATE TABLE sh_skill_migration_archives (
    migration_id TEXT PRIMARY KEY NOT NULL REFERENCES sh_skill_migrations(id) ON DELETE RESTRICT,
    plan_hash TEXT NOT NULL CHECK(length(plan_hash) = 64 AND plan_hash NOT GLOB '*[^0-9a-f]*'),
    archive_name TEXT NOT NULL CHECK(length(archive_name) > 0),
    state TEXT NOT NULL CHECK(state IN ('prepared', 'archived', 'restoring', 'restored')),
    prepared_at INTEGER NOT NULL CHECK(prepared_at >= 0),
    updated_at INTEGER NOT NULL CHECK(updated_at >= prepared_at)
);
