use std::{fs, path::Path, time::Duration};

use serde_json::json;
use sqlx::{
    SqlitePool,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{
            ImportOperationBinding, ImportOperationFailure, ImportOperationKind,
            ImportOperationState, ImportOperationTransition, NewImportOperation,
        },
        repositories::SkillHubRepository,
    },
};

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HASH_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const LIBRARY_ID: &str = "library-import-recovery";

async fn create_v4_database(path: &Path) -> SqlitePool {
    let migration_directory = tempdir().expect("temporary migration directory");
    for (name, contents) in [
        (
            "0001_init.sql",
            include_str!("../../migrations/0001_init.sql"),
        ),
        (
            "0002_sticky_mode.sql",
            include_str!("../../migrations/0002_sticky_mode.sql"),
        ),
        (
            "0003_daily_copy_stats.sql",
            include_str!("../../migrations/0003_daily_copy_stats.sql"),
        ),
        (
            "0004_skill_hub_core.sql",
            include_str!("../../migrations/0004_skill_hub_core.sql"),
        ),
    ] {
        fs::write(migration_directory.path().join(name), contents)
            .expect("copy historical migration");
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .expect("connect v4 database");
    Migrator::new(migration_directory.path())
        .await
        .expect("load v4 migrations")
        .run(&pool)
        .await
        .expect("apply v4 migrations");
    pool
}

async fn create_v5_database(path: &Path) -> SqlitePool {
    let migration_directory = tempdir().expect("temporary migration directory");
    for (name, contents) in [
        (
            "0001_init.sql",
            include_str!("../../migrations/0001_init.sql"),
        ),
        (
            "0002_sticky_mode.sql",
            include_str!("../../migrations/0002_sticky_mode.sql"),
        ),
        (
            "0003_daily_copy_stats.sql",
            include_str!("../../migrations/0003_daily_copy_stats.sql"),
        ),
        (
            "0004_skill_hub_core.sql",
            include_str!("../../migrations/0004_skill_hub_core.sql"),
        ),
        (
            "0005_skill_import_recovery.sql",
            include_str!("../../migrations/0005_skill_import_recovery.sql"),
        ),
    ] {
        fs::write(migration_directory.path().join(name), contents)
            .expect("copy historical migration");
    }
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .expect("connect v5 database");
    Migrator::new(migration_directory.path())
        .await
        .expect("load v5 migrations")
        .run(&pool)
        .await
        .expect("apply v5 migrations");
    pool
}

async fn migration_history(pool: &SqlitePool) -> Vec<(i64, String)> {
    sqlx::query_as("SELECT version, lower(hex(checksum)) FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .expect("migration history")
}

async fn insert_library(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO sh_libraries (id, display_path, canonical_path, identity, active, status, validated_at, created_at, updated_at) VALUES (?, 'Test Library', '/tmp/promptdock-test-library', 'library-identity', 1, 'ready', 1, 1, 1)",
    )
    .bind(LIBRARY_ID)
    .execute(pool)
    .await
    .expect("insert test library");
}

fn new_operation(id: &str, idempotency_key: &str) -> NewImportOperation {
    NewImportOperation {
        id: id.to_string(),
        idempotency_key: idempotency_key.to_string(),
        binding: ImportOperationBinding {
            plan_hash: HASH_A.to_string(),
            source_identity: "source-identity".to_string(),
            source_manifest_hash: HASH_B.to_string(),
            source_manifest: json!({"files": [{"relativePath": "SKILL.md", "sha256": HASH_B}]}),
            library_id: LIBRARY_ID.to_string(),
            library_identity: "library-identity".to_string(),
            baseline_identity: "baseline:library-import-recovery".to_string(),
            baseline_hash: HASH_C.to_string(),
            baseline_manifest: json!({"skills": []}),
        },
        recovery_metadata: json!({"journalVersion": 1}),
    }
}

async fn insert_raw_v5_prepared_operation(pool: &SqlitePool, id: &str, idempotency_key: &str) {
    let request = new_operation(id, idempotency_key);
    sqlx::query(
        "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) VALUES (?, 'import', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'prepared', 1, 1)",
    )
    .bind(&request.id)
    .bind(&request.idempotency_key)
    .bind(&request.binding.plan_hash)
    .bind(&request.binding.source_identity)
    .bind(&request.binding.source_manifest_hash)
    .bind(request.binding.source_manifest.to_string())
    .bind(&request.binding.library_id)
    .bind(&request.binding.library_identity)
    .bind(&request.binding.baseline_identity)
    .bind(&request.binding.baseline_hash)
    .bind(request.binding.baseline_manifest.to_string())
    .bind(request.recovery_metadata.to_string())
    .execute(pool)
    .await
    .expect("insert raw v5 import operation");
    sqlx::query(
        "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES (?, ?, 0, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 1)",
    )
    .bind(format!("event-{id}"))
    .bind(id)
    .execute(pool)
    .await
    .expect("insert raw v5 prepared event");
}

fn transition(
    expected_state: ImportOperationState,
    next_state: ImportOperationState,
    step: &str,
) -> ImportOperationTransition {
    ImportOperationTransition {
        expected_state,
        next_state,
        recovery_metadata: json!({"journalVersion": 1, "lastStep": step}),
        failure: None,
    }
}

#[tokio::test]
async fn migration_0005_preserves_real_v4_skill_hub_history_and_reopens_cleanly() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v4_database(&path).await;

    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-v4', 'V4 分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert category");
    sqlx::query("INSERT INTO prompts (id, title, description, body, category_id, tags_json, is_favorite, is_pinned, copy_count, created_at, updated_at, pin_order) VALUES ('prompt-v4', 'V4', '', '正文', 'category-v4', '[]', 0, 1, 3, 1, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert prompt");
    insert_library(&pool).await;
    sqlx::query("INSERT INTO sh_skills (id, library_id, folder, name, description, metadata_json, status, first_seen_at, last_seen_at, updated_at) VALUES ('skill-v4', ?, 'kept', 'Kept', 'Kept skill', '{}', 'valid', 1, 1, 1)")
        .bind(LIBRARY_ID)
        .execute(&pool)
        .await
        .expect("insert skill");
    sqlx::query("INSERT INTO sh_skill_revisions (id, skill_id, manifest_hash, manifest_json, frontmatter_json, origin, created_at) VALUES ('revision-v4', 'skill-v4', ?, '{}', '{}', 'scan', 1)")
        .bind(HASH_A)
        .execute(&pool)
        .await
        .expect("insert revision");
    sqlx::query("INSERT INTO sh_skill_files (revision_id, relative_path, sha256, size_bytes, executable, kind, previewable) VALUES ('revision-v4', 'SKILL.md', ?, 9, 0, 'markdown', 1)")
        .bind(HASH_B)
        .execute(&pool)
        .await
        .expect("insert file");
    sqlx::query("UPDATE sh_skills SET current_revision_id = 'revision-v4' WHERE id = 'skill-v4'")
        .execute(&pool)
        .await
        .expect("bind revision");
    for (id, kind, key) in [
        ("configure-v4", "configure", "configure-key-v4"),
        ("scan-v4", "scan", "scan-key-v4"),
    ] {
        sqlx::query("INSERT INTO sh_operation_jobs (id, kind, state, input_hash, idempotency_key, started_at, finished_at, safe_summary) VALUES (?, ?, 'completed', ?, ?, 1, 2, '{}')")
            .bind(id)
            .bind(kind)
            .bind(HASH_C)
            .bind(key)
            .execute(&pool)
            .await
            .expect("insert historical operation");
        sqlx::query("INSERT INTO sh_operation_logs (id, job_id, sequence, code, safe_detail, occurred_at) VALUES (?, ?, 0, 'KEPT', 'safe detail', 1)")
            .bind(format!("log-{id}"))
            .bind(id)
            .execute(&pool)
            .await
            .expect("insert historical log");
    }
    pool.close().await;

    let database = Database::connect_path(&path)
        .await
        .expect("migrate v4 database through v6");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT body FROM prompts WHERE id = 'prompt-v4'")
            .fetch_one(database.pool())
            .await
            .expect("preserved prompt"),
        "正文"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT manifest_hash FROM sh_skill_revisions WHERE id = 'revision-v4'"
        )
        .fetch_one(database.pool())
        .await
        .expect("preserved revision"),
        HASH_A
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sh_operation_jobs WHERE id IN ('configure-v4', 'scan-v4')"
        )
        .fetch_one(database.pool())
        .await
        .expect("preserved operations"),
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sh_operation_logs WHERE safe_detail = 'safe detail'"
        )
        .fetch_one(database.pool())
        .await
        .expect("preserved operation logs"),
        2
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(database.pool())
        .await
        .expect("integrity check");
    let foreign_key_failures: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(database.pool())
            .await
            .expect("foreign key check");
    assert_eq!(integrity, "ok");
    assert_eq!(foreign_key_failures, 0);
    let preserved_counts: (i64, i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM categories), (SELECT COUNT(*) FROM prompts), (SELECT COUNT(*) FROM sh_libraries), (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files), (SELECT COUNT(*) FROM sh_operation_jobs), (SELECT COUNT(*) FROM sh_operation_logs)",
    )
    .fetch_one(database.pool())
    .await
    .expect("preserved table counts");
    assert_eq!(preserved_counts, (1, 1, 1, 1, 1, 1, 2, 2));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(database.pool())
            .await
            .expect("migration count"),
        18
    );
    println!(
        "sqlite_evidence path={} integrity={} foreign_key_failures={} categories=1 prompts=1 libraries=1 skills=1 revisions=1 files=1 operations=2 logs=2 import_operations=0 import_events=0",
        path.display(),
        integrity,
        foreign_key_failures
    );
    database.close().await;

    let reopened = Database::connect_path(&path)
        .await
        .expect("reopen migrated database");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(reopened.pool())
            .await
            .expect("migration not repeated"),
        18
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_operation_logs")
            .fetch_one(reopened.pool())
            .await
            .expect("logs survive reopen"),
        2
    );
}

#[tokio::test]
async fn migration_0005_failure_does_not_replace_or_empty_the_v4_database() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v4_database(&path).await;
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-safe-v4', '保留分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert preserved category");
    sqlx::query("CREATE TABLE sh_import_operations (sentinel TEXT NOT NULL)")
        .execute(&pool)
        .await
        .expect("create incompatible v5 table");
    pool.close().await;

    assert!(Database::connect_path(&path).await.is_err());
    assert!(path.exists());
    let reopened = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(true),
        )
        .await
        .expect("reopen original database");
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT name FROM categories WHERE id = 'category-safe-v4'"
        )
        .fetch_one(&reopened)
        .await
        .expect("preserved category"),
        "保留分类"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(&reopened)
            .await
            .expect("v5 was not recorded"),
        4
    );
}

#[tokio::test]
async fn migration_0006_preserves_v5_import_facts_constraints_checksums_and_reopens_cleanly() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v5_database(&path).await;
    insert_library(&pool).await;
    let v5_history = migration_history(&pool).await;
    assert_eq!(
        v5_history
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5]
    );
    let repository = SkillHubRepository::new(pool.clone());
    let request = new_operation(
        "10000000-0000-4000-8000-000000000201",
        "v5-preserved-idempotency-key",
    );
    let expected_operation = repository
        .create_import_operation(request.clone())
        .await
        .expect("create v5 operation")
        .operation;
    let expected_events = repository
        .list_import_operation_events(&expected_operation.id)
        .await
        .expect("read v5 event");
    assert_eq!(expected_events.len(), 1);
    drop(repository);
    pool.close().await;

    let database = Database::connect_path(&path)
        .await
        .expect("migrate v5 database to v6");
    let v6_history = migration_history(database.pool()).await;
    assert_eq!(
        v6_history
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        (1..=17).chain(std::iter::once(19)).collect::<Vec<_>>()
    );
    assert_eq!(&v6_history[..5], v5_history.as_slice());

    let repository = SkillHubRepository::new(database.pool().clone());
    assert_eq!(
        repository
            .get_import_operation(&expected_operation.id)
            .await
            .expect("read migrated operation")
            .expect("migrated operation"),
        expected_operation
    );
    assert_eq!(
        repository
            .list_import_operation_events(&expected_operation.id)
            .await
            .expect("read migrated event"),
        expected_events
    );

    let mut retry_request = request.clone();
    retry_request.id = "10000000-0000-4000-8000-000000000202".to_string();
    let retry = repository
        .create_import_operation(retry_request)
        .await
        .expect("same raw key remains idempotent after migration");
    assert!(!retry.created);
    assert_eq!(retry.operation, expected_operation);
    let mut conflicting_request = request;
    conflicting_request.id = "10000000-0000-4000-8000-000000000203".to_string();
    conflicting_request.binding.plan_hash = HASH_B.to_string();
    assert_eq!(
        repository
            .create_import_operation(conflicting_request)
            .await
            .expect_err("different binding must still conflict")
            .code(),
        "IMPORT_OPERATION_CONFLICT"
    );

    assert!(
        sqlx::query("UPDATE sh_import_operations SET plan_hash = ? WHERE id = ?")
            .bind(HASH_B)
            .bind(&expected_operation.id)
            .execute(database.pool())
            .await
            .is_err(),
        "immutable binding trigger"
    );
    assert!(
        sqlx::query("UPDATE sh_import_operations SET state = 'unknown' WHERE id = ?")
            .bind(&expected_operation.id)
            .execute(database.pool())
            .await
            .is_err(),
        "operation state check"
    );
    assert!(
        sqlx::query("UPDATE sh_import_operation_events SET code = 'CHANGED' WHERE id = ?")
            .bind(&expected_events[0].id)
            .execute(database.pool())
            .await
            .is_err(),
        "immutable event update trigger"
    );
    assert!(
        sqlx::query("DELETE FROM sh_import_operation_events WHERE id = ?")
            .bind(&expected_events[0].id)
            .execute(database.pool())
            .await
            .is_err(),
        "immutable event delete trigger"
    );
    assert!(
        sqlx::query(
            "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES ('duplicate-sequence-v6', ?, 0, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 2)",
        )
        .bind(&expected_operation.id)
        .execute(database.pool())
        .await
        .is_err(),
        "event sequence unique constraint"
    );
    assert!(
        sqlx::query(
            "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES ('invalid-shape-v6', ?, 1, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 2)",
        )
        .bind(&expected_operation.id)
        .execute(database.pool())
        .await
        .is_err(),
        "event shape check"
    );
    assert!(
        sqlx::query(
            "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES ('orphan-event-v6', 'missing-operation', 0, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 2)",
        )
        .execute(database.pool())
        .await
        .is_err(),
        "event foreign key"
    );

    let schema_object_names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE name IN ('sh_import_operations', 'sh_import_operation_events', 'idx_sh_import_operations_state_updated', 'idx_sh_import_operation_events_order', 'sh_import_operations_immutable_binding', 'sh_import_operation_events_immutable_update', 'sh_import_operation_events_immutable_delete') ORDER BY name",
    )
    .fetch_all(database.pool())
    .await
    .expect("import schema objects");
    assert_eq!(schema_object_names.len(), 7);
    let temporary_tables: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('sh_import_operations_v6', 'sh_import_operation_events_v6')",
    )
    .fetch_one(database.pool())
    .await
    .expect("no migration staging tables");
    assert_eq!(temporary_tables, 0);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT \"table\" FROM pragma_foreign_key_list('sh_import_operation_events') WHERE \"from\" = 'operation_id'",
        )
        .fetch_one(database.pool())
        .await
        .expect("event foreign key target"),
        "sh_import_operations"
    );
    let table_sql: String = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'sh_import_operations'",
    )
    .fetch_one(database.pool())
    .await
    .expect("operation table SQL");
    assert!(table_sql.contains("12288"));
    assert!(table_sql.contains("BETWEEN 1 AND 256"));
    assert_eq!(
        repository
            .get_import_operation(&expected_operation.id)
            .await
            .expect("read constrained operation")
            .expect("constrained operation"),
        expected_operation
    );
    assert_eq!(
        repository
            .list_import_operation_events(&expected_operation.id)
            .await
            .expect("read constrained event"),
        expected_events
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(database.pool())
        .await
        .expect("integrity check");
    let foreign_key_failures: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(database.pool())
            .await
            .expect("foreign key check");
    assert_eq!(integrity, "ok");
    assert_eq!(foreign_key_failures, 0);
    println!(
        "migration_v5_v6_evidence path={} versions={:?} first_five_checksums_preserved=true operation_id={} operation_fields_preserved=true event_fields_preserved=true schema_objects={} integrity={} foreign_key_failures={}",
        path.display(),
        v6_history
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        expected_operation.id,
        schema_object_names.len(),
        integrity,
        foreign_key_failures
    );
    println!("migration_v5_checksums={v5_history:?}");
    drop(repository);
    database.close().await;

    let reopened = Database::connect_path(&path)
        .await
        .expect("reopen migrated v6 database");
    assert_eq!(migration_history(reopened.pool()).await, v6_history);
    let reopened_repository = SkillHubRepository::new(reopened.pool().clone());
    assert_eq!(
        reopened_repository
            .get_import_operation(&expected_operation.id)
            .await
            .expect("read reopened operation")
            .expect("reopened operation"),
        expected_operation
    );
    assert_eq!(
        reopened_repository
            .list_import_operation_events(&expected_operation.id)
            .await
            .expect("read reopened event"),
        expected_events
    );
}

#[tokio::test]
async fn migration_0006_rejects_invalid_legacy_key_atomically_and_preserves_v5_database() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v5_database(&path).await;
    insert_library(&pool).await;
    let operation_id = "10000000-0000-4000-8000-000000000204";
    let invalid_legacy_key = "\u{3000}";
    insert_raw_v5_prepared_operation(&pool, operation_id, invalid_legacy_key).await;
    let v5_history = migration_history(&pool).await;
    pool.close().await;

    assert!(
        Database::connect_path(&path).await.is_err(),
        "v6 migration must reject a v5 key outside the Rust contract"
    );
    assert!(path.exists());
    let reopened = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(true),
        )
        .await
        .expect("reopen preserved v5 database");
    assert_eq!(migration_history(&reopened).await, v5_history);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT idempotency_key FROM sh_import_operations WHERE id = ?",
        )
        .bind(operation_id)
        .fetch_one(&reopened)
        .await
        .expect("preserved invalid legacy key"),
        invalid_legacy_key
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT code FROM sh_import_operation_events WHERE operation_id = ? AND sequence = 0",
        )
        .bind(operation_id)
        .fetch_one(&reopened)
        .await
        .expect("preserved prepared event"),
        "IMPORT_PREPARED"
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(&reopened)
    .await
    .expect("preserved v5 facts");
    assert_eq!(fact_counts, (1, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('sh_import_operations_v6', 'sh_import_operation_events_v6')",
        )
        .fetch_one(&reopened)
        .await
        .expect("no partial v6 tables"),
        0
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&reopened)
        .await
        .expect("integrity check");
    let foreign_key_failures: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(&reopened)
            .await
            .expect("foreign key check");
    assert_eq!(integrity, "ok");
    assert_eq!(foreign_key_failures, 0);
    println!(
        "migration_v5_failure_evidence path={} versions={:?} operations={} events={} raw_key_preserved=true integrity={} foreign_key_failures={}",
        path.display(),
        v5_history
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        fact_counts.0,
        fact_counts.1,
        integrity,
        foreign_key_failures
    );
}

#[tokio::test]
async fn migration_0006_rejects_legacy_nul_key_atomically_and_preserves_v5_database() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v5_database(&path).await;
    insert_library(&pool).await;
    let operation_id = "10000000-0000-4000-8000-000000000205";
    let invalid_legacy_key = format!("a\0{}", "界".repeat(300));
    insert_raw_v5_prepared_operation(&pool, operation_id, &invalid_legacy_key).await;
    let v5_history = migration_history(&pool).await;
    pool.close().await;

    assert!(
        Database::connect_path(&path).await.is_err(),
        "v6 migration must reject a v5 key containing NUL"
    );
    assert!(path.exists());
    let reopened = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(true),
        )
        .await
        .expect("reopen preserved v5 database");
    assert_eq!(migration_history(&reopened).await, v5_history);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT idempotency_key FROM sh_import_operations WHERE id = ?",
        )
        .bind(operation_id)
        .fetch_one(&reopened)
        .await
        .expect("preserved NUL legacy key"),
        invalid_legacy_key
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT code FROM sh_import_operation_events WHERE operation_id = ? AND sequence = 0",
        )
        .bind(operation_id)
        .fetch_one(&reopened)
        .await
        .expect("preserved prepared event"),
        "IMPORT_PREPARED"
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(&reopened)
    .await
    .expect("preserved v5 facts");
    assert_eq!(fact_counts, (1, 1));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('sh_import_operations_v6', 'sh_import_operation_events_v6')",
        )
        .fetch_one(&reopened)
        .await
        .expect("no partial v6 tables"),
        0
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&reopened)
        .await
        .expect("integrity check");
    let foreign_key_failures: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(&reopened)
            .await
            .expect("foreign key check");
    assert_eq!(integrity, "ok");
    assert_eq!(foreign_key_failures, 0);
}

#[tokio::test]
async fn fresh_database_has_only_six_default_categories_and_no_import_facts() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    assert_eq!(
        migration_history(database.pool())
            .await
            .into_iter()
            .map(|(version, _)| version)
            .collect::<Vec<_>>(),
        (1..=17).chain(std::iter::once(19)).collect::<Vec<_>>()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM categories")
            .fetch_one(database.pool())
            .await
            .expect("categories"),
        6
    );
    for table in [
        "prompts",
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
        "sh_import_operations",
        "sh_import_operation_events",
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(database.pool())
                .await
                .expect("empty fact table"),
            0,
            "{table} must not contain demo facts"
        );
    }
}

#[tokio::test]
async fn import_operation_creation_is_idempotent_by_key_and_binding_is_immutable() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let request = new_operation(
        "10000000-0000-4000-8000-000000000101",
        "import-idempotency-101",
    );

    let created = repository
        .create_import_operation(request.clone())
        .await
        .expect("create operation");
    assert!(created.created);
    assert_eq!(created.operation.kind, ImportOperationKind::Import);
    assert_eq!(created.operation.state, ImportOperationState::Prepared);
    assert_eq!(created.operation.binding, request.binding);

    let mut retry_request = request.clone();
    retry_request.id = "10000000-0000-4000-8000-000000000114".to_string();
    let retried = repository
        .create_import_operation(retry_request)
        .await
        .expect("idempotent retry with a new operation id");
    assert!(!retried.created);
    assert_eq!(retried.operation.id, created.operation.id);
    assert_eq!(
        repository
            .get_import_operation(&created.operation.id)
            .await
            .expect("get by id")
            .expect("operation by id")
            .idempotency_key,
        request.idempotency_key
    );
    assert_eq!(
        repository
            .find_import_operation_by_idempotency_key(&request.idempotency_key)
            .await
            .expect("get by idempotency key")
            .expect("operation by key")
            .id,
        created.operation.id
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operations")
            .fetch_one(database.pool())
            .await
            .expect("operation count"),
        1
    );
    assert_eq!(
        repository
            .list_import_operation_events(&created.operation.id)
            .await
            .expect("creation event")
            .len(),
        1
    );

    let mut conflicting = request.clone();
    conflicting.binding.plan_hash = HASH_B.to_string();
    assert_eq!(
        repository
            .create_import_operation(conflicting)
            .await
            .expect_err("changed binding conflicts")
            .code(),
        "IMPORT_OPERATION_CONFLICT"
    );

    let mut occupied_id = request.clone();
    occupied_id.idempotency_key = "different-key-for-occupied-id".to_string();
    assert_eq!(
        repository
            .create_import_operation(occupied_id)
            .await
            .expect_err("operation id belongs to a different idempotency key")
            .code(),
        "IMPORT_OPERATION_CONFLICT"
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(database.pool())
    .await
    .expect("facts unchanged after conflicts");
    assert_eq!(fact_counts, (1, 1));
    println!(
        "sqlite_evidence sequential_operation_id={} operations={} prepared_events={}",
        created.operation.id, fact_counts.0, fact_counts.1
    );
    assert!(
        sqlx::query("UPDATE sh_import_operations SET plan_hash = ? WHERE id = ?")
            .bind(HASH_B)
            .bind(&created.operation.id)
            .execute(database.pool())
            .await
            .is_err(),
        "schema trigger must reject immutable binding changes"
    );
    assert_eq!(
        repository
            .get_import_operation(&created.operation.id)
            .await
            .expect("read unchanged operation")
            .expect("operation")
            .binding
            .plan_hash,
        HASH_A
    );
}

#[tokio::test]
async fn operation_id_and_idempotency_key_cannot_point_to_different_existing_operations() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let first_request = new_operation(
        "10000000-0000-4000-8000-000000000118",
        "split-identity-first-key",
    );
    let occupied_id_request = new_operation(
        "10000000-0000-4000-8000-000000000119",
        "split-identity-second-key",
    );
    repository
        .create_import_operation(first_request.clone())
        .await
        .expect("create first operation");
    repository
        .create_import_operation(occupied_id_request.clone())
        .await
        .expect("create occupied id operation");

    let split_identity_request = NewImportOperation {
        id: occupied_id_request.id,
        idempotency_key: first_request.idempotency_key,
        binding: first_request.binding,
        recovery_metadata: first_request.recovery_metadata,
    };
    assert_eq!(
        repository
            .create_import_operation(split_identity_request)
            .await
            .expect_err("id and idempotency key resolve to different operations")
            .code(),
        "IMPORT_OPERATION_CONFLICT"
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(database.pool())
    .await
    .expect("split identity conflict leaves facts unchanged");
    assert_eq!(fact_counts, (2, 2));
}

#[tokio::test]
async fn idempotent_retry_after_progress_returns_current_operation_without_resetting_it() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let first_request = new_operation(
        "10000000-0000-4000-8000-000000000115",
        "retry-after-progress",
    );
    let created = repository
        .create_import_operation(first_request.clone())
        .await
        .expect("create operation");
    let progressed = repository
        .transition_import_operation(
            &created.operation.id,
            transition(
                ImportOperationState::Prepared,
                ImportOperationState::BackedUp,
                "backup-complete",
            ),
        )
        .await
        .expect("advance operation");

    let mut retry_request = first_request;
    retry_request.id = "10000000-0000-4000-8000-000000000116".to_string();
    retry_request.recovery_metadata = json!({"journalVersion": 1, "incoming": "ignored"});
    let retried = repository
        .create_import_operation(retry_request)
        .await
        .expect("retry returns current operation");

    assert!(!retried.created);
    assert_eq!(retried.operation.id, created.operation.id);
    assert_eq!(retried.operation.state, ImportOperationState::BackedUp);
    assert_eq!(
        retried.operation.recovery_metadata,
        progressed.recovery_metadata
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(database.pool())
    .await
    .expect("single progressed operation and two events");
    assert_eq!(fact_counts, (1, 2));
}

#[tokio::test]
async fn import_operation_validation_rejects_missing_or_malformed_bindings() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());

    let mut empty_id = new_operation("", "invalid-empty-id");
    assert_eq!(
        repository
            .create_import_operation(empty_id.clone())
            .await
            .expect_err("empty id")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );
    empty_id.id = "10000000-0000-4000-8000-000000000102".to_string();
    empty_id.binding.plan_hash = "not-a-sha256".to_string();
    assert_eq!(
        repository
            .create_import_operation(empty_id)
            .await
            .expect_err("malformed hash")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );
    let mut empty_hash =
        new_operation("10000000-0000-4000-8000-000000000110", "invalid-empty-hash");
    empty_hash.binding.source_manifest_hash.clear();
    assert_eq!(
        repository
            .create_import_operation(empty_hash)
            .await
            .expect_err("empty hash")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );
    let mut missing_baseline =
        new_operation("10000000-0000-4000-8000-000000000103", "invalid-baseline");
    missing_baseline.binding.baseline_identity.clear();
    assert_eq!(
        repository
            .create_import_operation(missing_baseline)
            .await
            .expect_err("missing baseline identity")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );
    let mut invalid_manifest = new_operation(
        "10000000-0000-4000-8000-000000000104",
        "invalid-manifest-shape",
    );
    invalid_manifest.binding.source_manifest = json!(["not", "an", "object"]);
    assert_eq!(
        repository
            .create_import_operation(invalid_manifest)
            .await
            .expect_err("manifest shape")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );

    let raw_result = sqlx::query(
        "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) VALUES ('raw-invalid-json', 'import', 'raw-invalid-json-key', ?, 'source', ?, '{', ?, 'library-identity', 'baseline', ?, '{}', '{}', 'prepared', 1, 1)",
    )
    .bind(HASH_A)
    .bind(HASH_B)
    .bind(LIBRARY_ID)
    .bind(HASH_C)
    .execute(database.pool())
    .await;
    assert!(raw_result.is_err(), "schema must reject damaged JSON");

    for (id, kind, state) in [
        ("raw-invalid-kind", "scan", "prepared"),
        ("raw-invalid-state", "import", "unknown"),
    ] {
        let result = sqlx::query(
            "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) VALUES (?, ?, ?, ?, 'source', ?, '{}', ?, 'library-identity', 'baseline', ?, '{}', '{}', ?, 1, 1)",
        )
        .bind(id)
        .bind(kind)
        .bind(format!("{id}-key"))
        .bind(HASH_A)
        .bind(HASH_B)
        .bind(LIBRARY_ID)
        .bind(HASH_C)
        .bind(state)
        .execute(database.pool())
        .await;
        assert!(result.is_err(), "schema must reject {id}");
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operations")
            .fetch_one(database.pool())
            .await
            .expect("invalid rows absent"),
        0
    );

    let protected_id = "10000000-0000-4000-8000-000000000113";
    repository
        .create_import_operation(new_operation(protected_id, "sensitive-summary"))
        .await
        .expect("create sensitive summary fixture");
    assert_eq!(
        repository
            .transition_import_operation(
                protected_id,
                ImportOperationTransition {
                    expected_state: ImportOperationState::Prepared,
                    next_state: ImportOperationState::RecoveryRequired,
                    recovery_metadata: json!({"journalVersion": 1}),
                    failure: Some(ImportOperationFailure {
                        code: "DISK_WRITE_FAILED".to_string(),
                        safe_summary: "failed:path=/Users/private/Skill".to_string(),
                    }),
                },
            )
            .await
            .expect_err("embedded absolute path")
            .code(),
        "IMPORT_OPERATION_INVALID"
    );
    assert_eq!(
        repository
            .get_import_operation(protected_id)
            .await
            .expect("protected operation")
            .expect("operation")
            .state,
        ImportOperationState::Prepared
    );
    assert_eq!(
        repository
            .list_import_operation_events(protected_id)
            .await
            .expect("protected events")
            .len(),
        1
    );
}

#[tokio::test]
async fn import_operation_domain_and_repository_reject_nul_key_without_writing_facts() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let request = new_operation("10000000-0000-4000-8000-000000000206", "a\0");

    let domain_error = request
        .validate()
        .expect_err("domain validator must reject NUL");
    assert_eq!(domain_error.code(), "IMPORT_OPERATION_INVALID");
    assert_eq!(domain_error.to_string(), "导入操作幂等键无效");

    let repository_error = repository
        .create_import_operation(request)
        .await
        .expect_err("repository must reject NUL before opening a transaction");
    assert_eq!(repository_error.code(), "IMPORT_OPERATION_INVALID");
    assert_eq!(repository_error.to_string(), "导入操作幂等键无效");
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(database.pool())
    .await
    .expect("no NUL operation facts");
    assert_eq!(fact_counts, (0, 0));
}

#[tokio::test]
async fn durable_schema_rejects_nul_key_that_sqlite_length_would_truncate() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let request = new_operation(
        "10000000-0000-4000-8000-000000000207",
        &format!("a\0{}", "界".repeat(300)),
    );

    let raw_result = sqlx::query(
        "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) VALUES (?, 'import', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'prepared', 1, 1)",
    )
    .bind(&request.id)
    .bind(&request.idempotency_key)
    .bind(&request.binding.plan_hash)
    .bind(&request.binding.source_identity)
    .bind(&request.binding.source_manifest_hash)
    .bind(request.binding.source_manifest.to_string())
    .bind(&request.binding.library_id)
    .bind(&request.binding.library_identity)
    .bind(&request.binding.baseline_identity)
    .bind(&request.binding.baseline_hash)
    .bind(request.binding.baseline_manifest.to_string())
    .bind(request.recovery_metadata.to_string())
    .execute(database.pool())
    .await;

    assert!(
        raw_result.is_err(),
        "durable schema must reject NUL even when SQLite length stops before the oversized suffix"
    );
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(database.pool())
    .await
    .expect("no raw NUL operation facts");
    assert_eq!(fact_counts, (0, 0));
}

#[tokio::test]
async fn import_operation_state_machine_accepts_the_normal_chain_and_recovery_resume() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let operation_id = "10000000-0000-4000-8000-000000000105";
    repository
        .create_import_operation(new_operation(operation_id, "state-chain"))
        .await
        .expect("create");

    for (expected, next, step) in [
        (
            ImportOperationState::Prepared,
            ImportOperationState::BackedUp,
            "backup",
        ),
        (
            ImportOperationState::BackedUp,
            ImportOperationState::Staged,
            "stage",
        ),
    ] {
        repository
            .transition_import_operation(operation_id, transition(expected, next, step))
            .await
            .expect("valid transition");
    }

    repository
        .transition_import_operation(
            operation_id,
            ImportOperationTransition {
                expected_state: ImportOperationState::Staged,
                next_state: ImportOperationState::RecoveryRequired,
                recovery_metadata: json!({
                    "journalVersion": 1,
                    "lastStep": "stage",
                    "action": "resume",
                    "backupPath": "/Users/private/Skill Library/.promptdock/backups/operation"
                }),
                failure: Some(ImportOperationFailure {
                    code: "DISK_WRITE_FAILED".to_string(),
                    safe_summary: "暂存写入未完成".to_string(),
                }),
            },
        )
        .await
        .expect("enter recovery");
    let recovery = repository
        .get_import_operation(operation_id)
        .await
        .expect("get recovery")
        .expect("operation");
    assert_eq!(recovery.state, ImportOperationState::RecoveryRequired);
    assert_eq!(
        recovery.recovery_from_state,
        Some(ImportOperationState::Staged)
    );
    assert_eq!(recovery.error_code.as_deref(), Some("DISK_WRITE_FAILED"));

    repository
        .transition_import_operation(
            operation_id,
            transition(
                ImportOperationState::RecoveryRequired,
                ImportOperationState::Staged,
                "resume-stage",
            ),
        )
        .await
        .expect("resume recovery");

    for (expected, next, step) in [
        (
            ImportOperationState::Staged,
            ImportOperationState::Switching,
            "switch",
        ),
        (
            ImportOperationState::Switching,
            ImportOperationState::FsVerified,
            "verify",
        ),
        (
            ImportOperationState::FsVerified,
            ImportOperationState::DbCommitted,
            "db-commit",
        ),
        (
            ImportOperationState::DbCommitted,
            ImportOperationState::CleanupDone,
            "cleanup",
        ),
    ] {
        repository
            .transition_import_operation(operation_id, transition(expected, next, step))
            .await
            .expect("valid transition");
    }
    let completed = repository
        .get_import_operation(operation_id)
        .await
        .expect("get completed")
        .expect("operation");
    assert_eq!(completed.state, ImportOperationState::CleanupDone);
    assert!(completed.finished_at.is_some());
    assert!(completed.recovery_from_state.is_none());
    assert!(completed.error_code.is_none());

    let events = repository
        .list_import_operation_events(operation_id)
        .await
        .expect("ordered events");
    assert_eq!(events.len(), 9);
    assert_eq!(
        events
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>(),
        (0..9).collect::<Vec<_>>()
    );
    assert_eq!(events[0].from_state, None);
    assert_eq!(events[0].to_state, ImportOperationState::Prepared);
    assert_eq!(events[3].to_state, ImportOperationState::RecoveryRequired);
    assert_eq!(events[4].to_state, ImportOperationState::Staged);
    assert!(
        events
            .iter()
            .all(|event| !event.safe_detail.to_string().contains("/Users/private")),
        "ordered audit events must not copy sensitive recovery paths"
    );
}

#[tokio::test]
async fn import_failure_and_cancellation_are_terminal_states() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());

    let failed_id = "10000000-0000-4000-8000-000000000111";
    repository
        .create_import_operation(new_operation(failed_id, "terminal-failed"))
        .await
        .expect("create failed fixture");
    let failed = repository
        .transition_import_operation(
            failed_id,
            ImportOperationTransition {
                expected_state: ImportOperationState::Prepared,
                next_state: ImportOperationState::Failed,
                recovery_metadata: json!({"journalVersion": 1}),
                failure: Some(ImportOperationFailure {
                    code: "BACKUP_FAILED".to_string(),
                    safe_summary: "备份未完成".to_string(),
                }),
            },
        )
        .await
        .expect("fail operation");
    assert_eq!(failed.state, ImportOperationState::Failed);
    assert!(failed.finished_at.is_some());
    assert_eq!(
        repository
            .transition_import_operation(
                failed_id,
                transition(
                    ImportOperationState::Failed,
                    ImportOperationState::BackedUp,
                    "illegal-after-failure",
                ),
            )
            .await
            .expect_err("failed is terminal")
            .code(),
        "IMPORT_STATE_CONFLICT"
    );

    let cancelled_id = "10000000-0000-4000-8000-000000000112";
    repository
        .create_import_operation(new_operation(cancelled_id, "terminal-cancelled"))
        .await
        .expect("create cancelled fixture");
    let cancelled = repository
        .transition_import_operation(
            cancelled_id,
            transition(
                ImportOperationState::Prepared,
                ImportOperationState::Cancelled,
                "cancel",
            ),
        )
        .await
        .expect("cancel operation");
    assert_eq!(cancelled.state, ImportOperationState::Cancelled);
    assert!(cancelled.finished_at.is_some());
    assert_eq!(
        repository
            .transition_import_operation(
                cancelled_id,
                transition(
                    ImportOperationState::Cancelled,
                    ImportOperationState::BackedUp,
                    "illegal-after-cancel",
                ),
            )
            .await
            .expect_err("cancelled is terminal")
            .code(),
        "IMPORT_STATE_CONFLICT"
    );
}

#[tokio::test]
async fn import_operation_state_machine_rejects_skip_regression_stale_expected_and_terminal_changes()
 {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());

    let skipped_id = "10000000-0000-4000-8000-000000000106";
    repository
        .create_import_operation(new_operation(skipped_id, "skip-transition"))
        .await
        .expect("create skipped fixture");
    let before = repository
        .get_import_operation(skipped_id)
        .await
        .expect("get before skip")
        .expect("operation");
    assert_eq!(
        repository
            .transition_import_operation(
                skipped_id,
                transition(
                    ImportOperationState::Prepared,
                    ImportOperationState::Switching,
                    "illegal-skip",
                ),
            )
            .await
            .expect_err("skip rejected")
            .code(),
        "IMPORT_STATE_CONFLICT"
    );
    let after_skip = repository
        .get_import_operation(skipped_id)
        .await
        .expect("get after skip")
        .expect("operation");
    assert_eq!(after_skip.state, before.state);
    assert_eq!(after_skip.recovery_metadata, before.recovery_metadata);
    assert_eq!(
        repository
            .list_import_operation_events(skipped_id)
            .await
            .expect("events after skip")
            .len(),
        1
    );

    for (expected, next, step) in [
        (
            ImportOperationState::Prepared,
            ImportOperationState::BackedUp,
            "backup",
        ),
        (
            ImportOperationState::BackedUp,
            ImportOperationState::Staged,
            "stage",
        ),
    ] {
        repository
            .transition_import_operation(skipped_id, transition(expected, next, step))
            .await
            .expect("advance fixture");
    }
    for invalid in [
        transition(
            ImportOperationState::Staged,
            ImportOperationState::BackedUp,
            "regression",
        ),
        transition(
            ImportOperationState::BackedUp,
            ImportOperationState::Switching,
            "stale-expected",
        ),
    ] {
        assert_eq!(
            repository
                .transition_import_operation(skipped_id, invalid)
                .await
                .expect_err("invalid transition")
                .code(),
            "IMPORT_STATE_CONFLICT"
        );
    }
    assert_eq!(
        repository
            .get_import_operation(skipped_id)
            .await
            .expect("get staged")
            .expect("operation")
            .state,
        ImportOperationState::Staged
    );

    let terminal_id = "10000000-0000-4000-8000-000000000107";
    repository
        .create_import_operation(new_operation(terminal_id, "terminal-transition"))
        .await
        .expect("create terminal fixture");
    for (expected, next, step) in [
        (
            ImportOperationState::Prepared,
            ImportOperationState::BackedUp,
            "backup",
        ),
        (
            ImportOperationState::BackedUp,
            ImportOperationState::Staged,
            "stage",
        ),
        (
            ImportOperationState::Staged,
            ImportOperationState::Switching,
            "switch",
        ),
        (
            ImportOperationState::Switching,
            ImportOperationState::FsVerified,
            "verify",
        ),
        (
            ImportOperationState::FsVerified,
            ImportOperationState::DbCommitted,
            "commit",
        ),
        (
            ImportOperationState::DbCommitted,
            ImportOperationState::CleanupDone,
            "cleanup",
        ),
    ] {
        repository
            .transition_import_operation(terminal_id, transition(expected, next, step))
            .await
            .expect("complete fixture");
    }
    assert_eq!(
        repository
            .transition_import_operation(
                terminal_id,
                ImportOperationTransition {
                    expected_state: ImportOperationState::CleanupDone,
                    next_state: ImportOperationState::Failed,
                    recovery_metadata: json!({"journalVersion": 1}),
                    failure: Some(ImportOperationFailure {
                        code: "TOO_LATE".to_string(),
                        safe_summary: "终态后失败".to_string(),
                    }),
                },
            )
            .await
            .expect_err("terminal transition rejected")
            .code(),
        "IMPORT_STATE_CONFLICT"
    );
}

#[tokio::test]
async fn import_transition_rolls_back_state_and_metadata_when_event_insert_fails() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    insert_library(database.pool()).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let operation_id = "10000000-0000-4000-8000-000000000108";
    repository
        .create_import_operation(new_operation(operation_id, "rollback-transition"))
        .await
        .expect("create");
    let before = repository
        .get_import_operation(operation_id)
        .await
        .expect("before")
        .expect("operation");
    sqlx::query(
        "CREATE TRIGGER fail_backed_up_event BEFORE INSERT ON sh_import_operation_events WHEN NEW.code = 'IMPORT_BACKED_UP' BEGIN SELECT RAISE(ABORT, 'injected event failure'); END",
    )
    .execute(database.pool())
    .await
    .expect("install failure injection");

    assert!(
        repository
            .transition_import_operation(
                operation_id,
                transition(
                    ImportOperationState::Prepared,
                    ImportOperationState::BackedUp,
                    "backup",
                ),
            )
            .await
            .is_err()
    );
    let after = repository
        .get_import_operation(operation_id)
        .await
        .expect("after")
        .expect("operation");
    assert_eq!(after.state, before.state);
    assert_eq!(after.recovery_metadata, before.recovery_metadata);
    assert_eq!(after.updated_at, before.updated_at);
    assert_eq!(
        repository
            .list_import_operation_events(operation_id)
            .await
            .expect("events")
            .len(),
        1
    );
}

#[tokio::test]
async fn concurrent_idempotent_creation_across_two_connections_has_one_fact() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.expect("database");
    insert_library(database.pool()).await;
    let second_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(true)
                .busy_timeout(Duration::from_secs(5)),
        )
        .await
        .expect("second connection");
    let first = SkillHubRepository::new(database.pool().clone());
    let second = SkillHubRepository::new(second_pool.clone());
    let left_request = new_operation(
        "10000000-0000-4000-8000-000000000109",
        "concurrent-idempotency",
    );
    let mut right_request = left_request.clone();
    right_request.id = "10000000-0000-4000-8000-000000000117".to_string();

    let (left, right) = tokio::join!(
        first.create_import_operation(left_request),
        second.create_import_operation(right_request)
    );
    let left = left.expect("first concurrent result");
    let right = right.expect("second concurrent result");
    assert_ne!(left.created, right.created);
    assert_eq!(left.operation.id, right.operation.id);
    let fact_counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations WHERE idempotency_key = 'concurrent-idempotency'), (SELECT COUNT(*) FROM sh_import_operation_events WHERE operation_id = ? AND sequence = 0)",
    )
    .bind(&left.operation.id)
    .fetch_one(database.pool())
    .await
    .expect("single concurrent operation and prepared event");
    assert_eq!(fact_counts, (1, 1));
    println!(
        "sqlite_evidence concurrent_operation_id={} operations={} prepared_events={}",
        left.operation.id, fact_counts.0, fact_counts.1
    );
}
