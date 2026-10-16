CREATE TABLE sh_libraries (
    id TEXT PRIMARY KEY NOT NULL,
    display_path TEXT NOT NULL CHECK(length(trim(display_path)) > 0),
    canonical_path TEXT NOT NULL UNIQUE CHECK(length(trim(canonical_path)) > 0),
    identity TEXT NOT NULL UNIQUE CHECK(length(trim(identity)) > 0),
    active INTEGER NOT NULL DEFAULT 0 CHECK(active IN (0, 1)),
    status TEXT NOT NULL CHECK(status IN ('ready', 'missing', 'permission_denied', 'error', 'scanning')),
    error_code TEXT,
    error_message TEXT,
    validated_at INTEGER NOT NULL,
    last_successful_scan_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK((error_code IS NULL) = (error_message IS NULL))
);

CREATE UNIQUE INDEX idx_sh_libraries_one_active
    ON sh_libraries(active) WHERE active = 1;

CREATE TABLE sh_skills (
    id TEXT PRIMARY KEY NOT NULL,
    library_id TEXT NOT NULL,
    folder TEXT NOT NULL CHECK(length(trim(folder)) > 0 AND folder NOT IN ('.', '..') AND folder NOT LIKE '%/%'),
    name TEXT CHECK(name IS NULL OR length(trim(name)) > 0),
    description TEXT CHECK(description IS NULL OR length(trim(description)) > 0),
    metadata_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(metadata_json)),
    current_revision_id TEXT,
    status TEXT NOT NULL CHECK(status IN ('valid', 'invalid', 'conflict', 'missing', 'updating')),
    error_code TEXT,
    error_message TEXT,
    first_seen_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY(library_id) REFERENCES sh_libraries(id) ON UPDATE CASCADE ON DELETE CASCADE,
    FOREIGN KEY(current_revision_id) REFERENCES sh_skill_revisions(id) ON UPDATE CASCADE ON DELETE RESTRICT,
    UNIQUE(library_id, folder),
    CHECK((error_code IS NULL) = (error_message IS NULL)),
    CHECK((status = 'valid' AND error_code IS NULL) OR (status != 'valid' AND error_code IS NOT NULL))
);

CREATE INDEX idx_sh_skills_library_status
    ON sh_skills(library_id, status, folder COLLATE NOCASE);
CREATE INDEX idx_sh_skills_name
    ON sh_skills(library_id, name COLLATE NOCASE);

CREATE TABLE sh_skill_revisions (
    id TEXT PRIMARY KEY NOT NULL,
    skill_id TEXT NOT NULL,
    manifest_hash TEXT NOT NULL CHECK(length(manifest_hash) = 64),
    manifest_json TEXT NOT NULL CHECK(json_valid(manifest_json)),
    frontmatter_json TEXT NOT NULL CHECK(json_valid(frontmatter_json)),
    origin TEXT NOT NULL CHECK(origin IN ('external', 'scan')),
    created_at INTEGER NOT NULL,
    FOREIGN KEY(skill_id) REFERENCES sh_skills(id) ON UPDATE CASCADE ON DELETE CASCADE,
    UNIQUE(skill_id, manifest_hash)
);

CREATE INDEX idx_sh_skill_revisions_skill_created
    ON sh_skill_revisions(skill_id, created_at DESC, id);

CREATE TABLE sh_skill_files (
    revision_id TEXT NOT NULL,
    relative_path TEXT NOT NULL CHECK(
        length(trim(relative_path)) > 0
        AND substr(relative_path, 1, 1) != '/'
        AND relative_path NOT IN ('.', '..')
        AND relative_path NOT LIKE './%'
        AND relative_path NOT LIKE '../%'
        AND relative_path NOT LIKE '%/../%'
        AND relative_path NOT LIKE '%/..'
        AND relative_path NOT LIKE '%//%'
        AND relative_path NOT LIKE '%\%'
    ),
    sha256 TEXT NOT NULL CHECK(length(sha256) = 64),
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    executable INTEGER NOT NULL CHECK(executable IN (0, 1)),
    kind TEXT NOT NULL CHECK(kind IN ('markdown', 'text', 'json', 'yaml', 'script', 'html', 'file')),
    previewable INTEGER NOT NULL CHECK(previewable IN (0, 1)),
    FOREIGN KEY(revision_id) REFERENCES sh_skill_revisions(id) ON UPDATE CASCADE ON DELETE CASCADE,
    PRIMARY KEY(revision_id, relative_path)
);

CREATE TABLE sh_operation_jobs (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('configure', 'scan')),
    state TEXT NOT NULL CHECK(state IN ('running', 'completed', 'failed')),
    input_hash TEXT NOT NULL CHECK(length(input_hash) = 64),
    idempotency_key TEXT NOT NULL UNIQUE,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    safe_summary TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(safe_summary)),
    CHECK((state = 'running' AND finished_at IS NULL) OR (state != 'running' AND finished_at IS NOT NULL))
);

CREATE INDEX idx_sh_operation_jobs_started
    ON sh_operation_jobs(started_at DESC, id);

CREATE TABLE sh_operation_logs (
    id TEXT PRIMARY KEY NOT NULL,
    job_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    code TEXT NOT NULL CHECK(length(trim(code)) > 0),
    safe_detail TEXT NOT NULL,
    occurred_at INTEGER NOT NULL,
    FOREIGN KEY(job_id) REFERENCES sh_operation_jobs(id) ON UPDATE CASCADE ON DELETE CASCADE,
    UNIQUE(job_id, sequence)
);

CREATE INDEX idx_sh_operation_logs_job_sequence
    ON sh_operation_logs(job_id, sequence);
