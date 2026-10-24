CREATE TABLE sh_import_operations (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(trim(id)) > 0),
    kind TEXT NOT NULL DEFAULT 'import' CHECK(kind = 'import'),
    idempotency_key TEXT NOT NULL UNIQUE CHECK(length(trim(idempotency_key)) BETWEEN 1 AND 256),
    plan_hash TEXT NOT NULL CHECK(
        length(plan_hash) = 64
        AND plan_hash = lower(plan_hash)
        AND plan_hash NOT GLOB '*[^0-9a-f]*'
    ),
    source_identity TEXT NOT NULL CHECK(length(trim(source_identity)) > 0),
    source_manifest_hash TEXT NOT NULL CHECK(
        length(source_manifest_hash) = 64
        AND source_manifest_hash = lower(source_manifest_hash)
        AND source_manifest_hash NOT GLOB '*[^0-9a-f]*'
    ),
    source_manifest_json TEXT NOT NULL CHECK(
        json_valid(source_manifest_json)
        AND substr(ltrim(source_manifest_json), 1, 1) = '{'
    ),
    library_id TEXT NOT NULL,
    library_identity TEXT NOT NULL CHECK(length(trim(library_identity)) > 0),
    baseline_identity TEXT NOT NULL CHECK(length(trim(baseline_identity)) > 0),
    baseline_hash TEXT NOT NULL CHECK(
        length(baseline_hash) = 64
        AND baseline_hash = lower(baseline_hash)
        AND baseline_hash NOT GLOB '*[^0-9a-f]*'
    ),
    baseline_manifest_json TEXT NOT NULL CHECK(
        json_valid(baseline_manifest_json)
        AND substr(ltrim(baseline_manifest_json), 1, 1) = '{'
    ),
    recovery_metadata_json TEXT NOT NULL CHECK(
        json_valid(recovery_metadata_json)
        AND substr(ltrim(recovery_metadata_json), 1, 1) = '{'
    ),
    state TEXT NOT NULL CHECK(state IN (
        'prepared',
        'backed_up',
        'staged',
        'switching',
        'fs_verified',
        'db_committed',
        'cleanup_done',
        'recovery_required',
        'failed',
        'cancelled'
    )),
    recovery_from_state TEXT CHECK(recovery_from_state IN (
        'prepared',
        'backed_up',
        'staged',
        'switching',
        'fs_verified',
        'db_committed'
    )),
    error_code TEXT CHECK(error_code IS NULL OR length(trim(error_code)) BETWEEN 1 AND 64),
    error_summary TEXT CHECK(error_summary IS NULL OR length(trim(error_summary)) BETWEEN 1 AND 512),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    finished_at INTEGER,
    FOREIGN KEY(library_id) REFERENCES sh_libraries(id) ON UPDATE CASCADE ON DELETE RESTRICT,
    CHECK(updated_at >= created_at),
    CHECK(
        (state = 'recovery_required' AND recovery_from_state IS NOT NULL)
        OR (state != 'recovery_required' AND recovery_from_state IS NULL)
    ),
    CHECK(
        (state IN ('recovery_required', 'failed') AND error_code IS NOT NULL AND error_summary IS NOT NULL)
        OR (state NOT IN ('recovery_required', 'failed') AND error_code IS NULL AND error_summary IS NULL)
    ),
    CHECK(
        (state IN ('cleanup_done', 'failed', 'cancelled') AND finished_at IS NOT NULL)
        OR (state NOT IN ('cleanup_done', 'failed', 'cancelled') AND finished_at IS NULL)
    )
);

CREATE INDEX idx_sh_import_operations_state_updated
    ON sh_import_operations(state, updated_at, id);

CREATE TABLE sh_import_operation_events (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(trim(id)) > 0),
    operation_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK(sequence >= 0),
    from_state TEXT CHECK(from_state IN (
        'prepared',
        'backed_up',
        'staged',
        'switching',
        'fs_verified',
        'db_committed',
        'cleanup_done',
        'recovery_required',
        'failed',
        'cancelled'
    )),
    to_state TEXT NOT NULL CHECK(to_state IN (
        'prepared',
        'backed_up',
        'staged',
        'switching',
        'fs_verified',
        'db_committed',
        'cleanup_done',
        'recovery_required',
        'failed',
        'cancelled'
    )),
    code TEXT NOT NULL CHECK(length(trim(code)) BETWEEN 1 AND 64),
    safe_detail_json TEXT NOT NULL DEFAULT '{}' CHECK(
        json_valid(safe_detail_json)
        AND substr(ltrim(safe_detail_json), 1, 1) = '{'
    ),
    occurred_at INTEGER NOT NULL,
    FOREIGN KEY(operation_id) REFERENCES sh_import_operations(id) ON UPDATE CASCADE ON DELETE CASCADE,
    UNIQUE(operation_id, sequence),
    CHECK(
        (sequence = 0 AND from_state IS NULL AND to_state = 'prepared')
        OR (sequence > 0 AND from_state IS NOT NULL)
    )
);

CREATE INDEX idx_sh_import_operation_events_order
    ON sh_import_operation_events(operation_id, sequence);

CREATE TRIGGER sh_import_operations_immutable_binding
BEFORE UPDATE OF
    id,
    kind,
    idempotency_key,
    plan_hash,
    source_identity,
    source_manifest_hash,
    source_manifest_json,
    library_id,
    library_identity,
    baseline_identity,
    baseline_hash,
    baseline_manifest_json,
    created_at
ON sh_import_operations
BEGIN
    SELECT RAISE(ABORT, 'immutable import operation binding');
END;

CREATE TRIGGER sh_import_operation_events_immutable_update
BEFORE UPDATE ON sh_import_operation_events
BEGIN
    SELECT RAISE(ABORT, 'immutable import operation event');
END;

CREATE TRIGGER sh_import_operation_events_immutable_delete
BEFORE DELETE ON sh_import_operation_events
BEGIN
    SELECT RAISE(ABORT, 'immutable import operation event');
END;
