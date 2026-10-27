CREATE TABLE sh_import_operations_v6 (
    id TEXT PRIMARY KEY NOT NULL CHECK(length(trim(id)) > 0),
    kind TEXT NOT NULL DEFAULT 'import' CHECK(kind = 'import'),
    idempotency_key TEXT NOT NULL UNIQUE CHECK(
        instr(idempotency_key, char(0)) = 0
        AND length(trim(
            idempotency_key,
            char(
                9, 10, 11, 12, 13, 32, 133, 160, 5760,
                8192, 8193, 8194, 8195, 8196, 8197, 8198, 8199, 8200, 8201, 8202,
                8232, 8233, 8239, 8287, 12288
            )
        )) BETWEEN 1 AND 256
    ),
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

INSERT INTO sh_import_operations_v6 (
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
    recovery_metadata_json,
    state,
    recovery_from_state,
    error_code,
    error_summary,
    created_at,
    updated_at,
    finished_at
)
SELECT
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
    recovery_metadata_json,
    state,
    recovery_from_state,
    error_code,
    error_summary,
    created_at,
    updated_at,
    finished_at
FROM sh_import_operations;

CREATE TABLE sh_import_operation_events_v6 (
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
    FOREIGN KEY(operation_id) REFERENCES sh_import_operations_v6(id) ON UPDATE CASCADE ON DELETE CASCADE,
    UNIQUE(operation_id, sequence),
    CHECK(
        (sequence = 0 AND from_state IS NULL AND to_state = 'prepared')
        OR (sequence > 0 AND from_state IS NOT NULL)
    )
);

INSERT INTO sh_import_operation_events_v6 (
    id,
    operation_id,
    sequence,
    from_state,
    to_state,
    code,
    safe_detail_json,
    occurred_at
)
SELECT
    id,
    operation_id,
    sequence,
    from_state,
    to_state,
    code,
    safe_detail_json,
    occurred_at
FROM sh_import_operation_events;

DROP TRIGGER sh_import_operations_immutable_binding;
DROP TRIGGER sh_import_operation_events_immutable_update;
DROP TRIGGER sh_import_operation_events_immutable_delete;

DROP TABLE sh_import_operation_events;
DROP TABLE sh_import_operations;

ALTER TABLE sh_import_operations_v6 RENAME TO sh_import_operations;
ALTER TABLE sh_import_operation_events_v6 RENAME TO sh_import_operation_events;

CREATE INDEX idx_sh_import_operations_state_updated
    ON sh_import_operations(state, updated_at, id);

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
