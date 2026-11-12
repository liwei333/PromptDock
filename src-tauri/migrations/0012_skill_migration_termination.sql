ALTER TABLE sh_skill_migrations ADD COLUMN ended_at INTEGER
    CHECK(ended_at IS NULL OR ended_at >= approved_at);

DROP INDEX idx_sh_skill_migrations_source;
CREATE UNIQUE INDEX idx_sh_skill_migrations_source
    ON sh_skill_migrations(source_identity) WHERE ended_at IS NULL;
