use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::tempdir;

use crate::{
    db::Database,
    domain::errors::{AppError, ErrorPayload},
    services::backup_service::{ImportMode, commit_import, export_document},
    skill_hub::{
        commands::skill_hub_change_event,
        domain::{LibraryStatus, SkillListQuery, SkillStatus},
        repositories::SkillHubRepository,
        services::{FsRacePoint, ScanConfig, SkillHubService},
    },
};

async fn create_v3_database(path: &std::path::Path) -> sqlx::SqlitePool {
    let migration_directory = tempdir().expect("temporary migration directory");
    fs::write(
        migration_directory.path().join("0001_init.sql"),
        include_str!("../../migrations/0001_init.sql"),
    )
    .expect("copy migration 1");
    fs::write(
        migration_directory.path().join("0002_sticky_mode.sql"),
        include_str!("../../migrations/0002_sticky_mode.sql"),
    )
    .expect("copy migration 2");
    fs::write(
        migration_directory.path().join("0003_daily_copy_stats.sql"),
        include_str!("../../migrations/0003_daily_copy_stats.sql"),
    )
    .expect("copy migration 3");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .expect("connect v3 database");
    Migrator::new(migration_directory.path())
        .await
        .expect("load v3 migrations")
        .run(&pool)
        .await
        .expect("apply v3 migrations");
    pool
}

fn write_skill(root: &std::path::Path, folder: &str, frontmatter: &str, body: &str) {
    let directory = root.join(folder);
    fs::create_dir_all(&directory).expect("create skill directory");
    fs::write(
        directory.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n{body}"),
    )
    .expect("write SKILL.md");
}

#[tokio::test]
async fn fresh_database_has_skill_hub_schema_without_demo_rows() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database initializes");

    for table in [
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(database.pool())
            .await
            .expect("query Skill Hub table");
        assert_eq!(count, 0, "{table} must not contain demo data");
    }

    let categories: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
        .fetch_one(database.pool())
        .await
        .expect("count categories");
    assert_eq!(categories, 6);
}

#[tokio::test]
async fn migrates_real_v3_history_without_losing_existing_records() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v3_database(&path).await;
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-v3', 'V3 分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert v3 category");
    sqlx::query("INSERT INTO prompts (id, title, description, body, category_id, tags_json, is_favorite, is_pinned, copy_count, last_copied_at, created_at, updated_at, pin_order) VALUES ('prompt-v3', 'V3', '', '正文', 'category-v3', '[]', 0, 1, 4, 2, 1, 2, 1)")
        .execute(&pool)
        .await
        .expect("insert v3 prompt");
    sqlx::query(
        "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('v3-key', 'true', 1)",
    )
    .execute(&pool)
    .await
    .expect("insert v3 setting");
    sqlx::query("INSERT INTO daily_copy_stats (copy_date, copy_count) VALUES ('2026-10-16', 4)")
        .execute(&pool)
        .await
        .expect("insert v3 daily stats");
    let v3_migrations: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("v3 migration history and checksums");
    assert_eq!(
        v3_migrations
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    pool.close().await;

    let database = Database::connect_path(&path).await.expect("migrate to v4");
    let prompt: (i64, Option<i64>) =
        sqlx::query_as("SELECT copy_count, pin_order FROM prompts WHERE id = 'prompt-v3'")
            .fetch_one(database.pool())
            .await
            .expect("existing prompt");
    assert_eq!(prompt, (4, Some(1)));
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM categories WHERE id = 'category-v3'")
            .fetch_one(database.pool())
            .await
            .expect("existing category"),
        "V3 分类"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT value_json FROM app_settings WHERE key = 'v3-key'")
            .fetch_one(database.pool())
            .await
            .expect("existing setting"),
        "true"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT copy_count FROM daily_copy_stats WHERE copy_date = '2026-10-16'",
        )
        .fetch_one(database.pool())
        .await
        .expect("daily stats"),
        4
    );
    let v4_migrations: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(database.pool())
            .await
            .expect("v4 migration history and checksums");
    assert_eq!(
        v4_migrations
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(&v4_migrations[..3], v3_migrations.as_slice());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skills")
            .fetch_one(database.pool())
            .await
            .expect("Skill rows"),
        0
    );
    database.close().await;

    let reopened = Database::connect_path(&path)
        .await
        .expect("reopen migrated database");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(reopened.pool())
            .await
            .expect("no duplicate migrations"),
        4
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM categories")
            .fetch_one(reopened.pool())
            .await
            .expect("no duplicate categories"),
        1
    );
    for table in [
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(reopened.pool())
            .await
            .expect("no implicit Skill Hub rows");
        assert_eq!(count, 0, "{table} remains empty after reopen");
    }
}

#[tokio::test]
async fn migration_failure_keeps_existing_database_and_records() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v3_database(&path).await;
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-safe', '保留分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert category");
    sqlx::query("CREATE TABLE sh_libraries (sentinel TEXT NOT NULL)")
        .execute(&pool)
        .await
        .expect("create incompatible table");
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
        sqlx::query_scalar::<_, String>("SELECT name FROM categories WHERE id = 'category-safe'")
            .fetch_one(&reopened)
            .await
            .expect("preserved category"),
        "保留分类"
    );
}

#[tokio::test]
async fn scans_real_skills_and_preserves_unknown_metadata_and_revisions() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("技能库");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "中文技能",
        "name: 中文技能\ndescription: |\n  第一行描述\n  第二行描述\ncustom_field:\n  enabled: true",
        "访问 https://example.invalid 只是文本。",
    );
    fs::create_dir_all(library.join("中文技能/references")).expect("reference directory");
    fs::write(library.join("中文技能/references/说明.txt"), "多文件内容").expect("reference file");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    let configured = service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure library");
    assert_eq!(configured.status, LibraryStatus::Ready);

    let first = service.scan_library().await.expect("first scan");
    assert_eq!(first.valid_count, 1);
    assert_eq!(first.changed_count, 1);
    let summaries = service.list_skills().await.expect("list skills");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].name.as_deref(), Some("中文技能"));

    let detail = service
        .get_skill(&summaries[0].id)
        .await
        .expect("skill detail");
    assert_eq!(detail.status, SkillStatus::Valid);
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 2);
    assert_eq!(detail.metadata["custom_field"]["enabled"], true);

    let second = service.scan_library().await.expect("unchanged scan");
    assert_eq!(second.unchanged_count, 1);
    assert_eq!(second.changed_count, 0);
    let unchanged = service
        .get_skill(&summaries[0].id)
        .await
        .expect("unchanged detail");
    assert_eq!(unchanged.revisions.len(), 1);

    fs::write(library.join("中文技能/references/说明.txt"), "变更后的内容")
        .expect("change reference file");
    let changed = service.scan_library().await.expect("changed scan");
    assert_eq!(changed.changed_count, 1);
    let changed_detail = service
        .get_skill(&summaries[0].id)
        .await
        .expect("changed detail");
    assert_eq!(changed_detail.revisions.len(), 2);
    assert_ne!(
        changed_detail.revisions[0].manifest_hash,
        changed_detail.revisions[1].manifest_hash
    );

    database.close().await;
    let reopened = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("restart database");
    let restarted = SkillHubService::new(reopened.pool().clone());
    assert_eq!(
        restarted
            .get_library()
            .await
            .expect("persisted library")
            .expect("configured library")
            .canonical_path,
        library
            .canonicalize()
            .expect("canonical library")
            .to_string_lossy()
    );
    assert_eq!(
        restarted
            .get_skill(&summaries[0].id)
            .await
            .expect("persisted detail")
            .revisions
            .len(),
        2
    );
}

#[tokio::test]
async fn partial_invalid_and_duplicate_names_do_not_hide_valid_skills() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "valid", "name: 正常\ndescription: 有效", "正文");
    write_skill(&library, "dup-a", "name: Duplicate\ndescription: A", "A");
    write_skill(&library, "dup-b", "name: duplicate\ndescription: B", "B");
    write_skill(&library, "bad-yaml", "name: [\ndescription: bad", "bad");
    write_skill(
        &library,
        "empty-name",
        "name: '  '\ndescription: bad",
        "bad",
    );
    write_skill(
        &library,
        "empty-description",
        "name: Empty description\ndescription: '  '",
        "bad",
    );
    fs::create_dir(library.join("missing-entry")).expect("missing entry folder");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan");
    assert_eq!(report.valid_count, 1);
    assert_eq!(report.conflict_count, 2);
    assert_eq!(report.invalid_count, 4);

    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 7);
    assert_eq!(
        skills
            .iter()
            .filter(|skill| skill.status == SkillStatus::Valid)
            .count(),
        1
    );
    assert!(
        skills
            .iter()
            .filter(|skill| skill.error_code.as_deref() == Some("SKILL_NAME_CONFLICT"))
            .count()
            == 2
    );
    assert!(
        skills
            .iter()
            .filter(|skill| skill.error_code.as_deref() == Some("SKILL_INVALID"))
            .count()
            == 4
    );
}

#[tokio::test]
async fn deletion_marks_missing_and_retains_last_good_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "stable",
        "name: Stable\ndescription: Stable",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();

    fs::remove_dir_all(library.join("stable")).expect("delete skill folder");
    let report = service.scan_library().await.expect("rescan");
    assert_eq!(report.missing_count, 1);
    let detail = service.get_skill(&id).await.expect("retained detail");
    assert_eq!(detail.status, SkillStatus::Missing);
    assert_eq!(detail.error_code.as_deref(), Some("ENTRY_MISSING"));
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 1);
}

#[tokio::test]
async fn preview_only_reads_indexed_safe_current_text() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "preview",
        "name: Preview\ndescription: Preview",
        "正文",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skill = service.list_skills().await.expect("list").remove(0);

    let preview = service
        .preview_file(&skill.id, "SKILL.md")
        .await
        .expect("preview");
    assert!(preview.content.contains("正文"));
    assert_eq!(
        service
            .preview_file(&skill.id, "../secret")
            .await
            .expect_err("reject traversal")
            .code(),
        "PATH_ESCAPE"
    );
    assert_eq!(
        service
            .preview_file(&skill.id, "folder\\secret")
            .await
            .expect_err("reject non-normalized path")
            .code(),
        "PATH_ESCAPE"
    );
    assert_eq!(
        service
            .preview_file("unknown", "SKILL.md")
            .await
            .expect_err("unknown skill")
            .code(),
        "NOT_FOUND"
    );

    fs::write(library.join("preview/SKILL.md"), "changed after scan").expect("drift file");
    assert_eq!(
        service
            .preview_file(&skill.id, "SKILL.md")
            .await
            .expect_err("hash drift")
            .code(),
        "CONTENT_UPDATING"
    );
}

#[tokio::test]
async fn limits_are_enforced_without_committing_partial_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "limited",
        "name: Limited\ndescription: Limited",
        "body",
    );
    fs::write(library.join("limited/extra.txt"), "123456789").expect("large file");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let config = ScanConfig {
        max_file_bytes: 8,
        max_total_bytes: 64,
        max_files: 10,
        max_preview_bytes: 8,
        stability_attempts: 2,
    };
    let service = SkillHubService::with_config(database.pool().clone(), config);
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan");
    assert_eq!(report.invalid_count, 1);
    let detail = service
        .get_skill(&service.list_skills().await.expect("list")[0].id)
        .await
        .expect("detail");
    assert_eq!(detail.error_code.as_deref(), Some("FILE_TOO_LARGE"));
    assert!(detail.revisions.is_empty());
}

#[tokio::test]
async fn total_size_and_preview_limits_are_enforced_without_guessing_zero() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "total", "name: Total\ndescription: Total", "body");
    let entry_size = fs::metadata(library.join("total/SKILL.md"))
        .expect("entry metadata")
        .len();
    fs::write(library.join("total/payload.txt"), "1234567890").expect("payload");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let total_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: entry_size + 5,
            max_files: 10,
            max_preview_bytes: 1024,
            stability_attempts: 2,
        },
    );
    total_limited
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    total_limited
        .scan_library()
        .await
        .expect("total-limited scan");
    let total_skill = total_limited.list_skills().await.expect("list").remove(0);
    assert_eq!(
        total_skill.error_code.as_deref(),
        Some("FILE_LIMIT_EXCEEDED")
    );
    assert!(
        total_limited
            .get_skill(&total_skill.id)
            .await
            .expect("detail")
            .revisions
            .is_empty()
    );

    fs::remove_file(library.join("total/payload.txt")).expect("remove oversized total payload");
    fs::write(library.join("total/binary.bin"), [0xff, 0xfe, 0xfd]).expect("binary file");
    fs::write(library.join("total/large.txt"), "x".repeat(256)).expect("large preview file");
    let preview_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: 4096,
            max_files: 10,
            max_preview_bytes: 128,
            stability_attempts: 2,
        },
    );
    preview_limited
        .scan_library()
        .await
        .expect("preview-limited scan");
    let skill = preview_limited.list_skills().await.expect("list").remove(0);
    assert_eq!(
        preview_limited
            .preview_file(&skill.id, "binary.bin")
            .await
            .expect_err("binary preview rejected")
            .code(),
        "PREVIEW_UNAVAILABLE"
    );
    assert_eq!(
        preview_limited
            .preview_file(&skill.id, "large.txt")
            .await
            .expect_err("large preview rejected")
            .code(),
        "FILE_TOO_LARGE"
    );
}

#[tokio::test]
async fn missing_root_fails_job_and_preserves_index_as_missing() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "gone", "name: Gone\ndescription: Gone", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("baseline scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();
    fs::remove_dir_all(&library).expect("remove root");

    let error = service
        .scan_library()
        .await
        .expect_err("missing root rejected");
    assert_eq!(error.code(), "ENTRY_MISSING");
    let configured = service
        .get_library()
        .await
        .expect("library")
        .expect("configured");
    assert_eq!(configured.status, LibraryStatus::Missing);
    assert_eq!(configured.error_code.as_deref(), Some("ENTRY_MISSING"));
    let detail = service.get_skill(&id).await.expect("retained skill");
    assert_eq!(detail.status, SkillStatus::Missing);
    assert_eq!(detail.revisions.len(), 1);
    let failed_jobs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sh_operation_jobs WHERE kind = 'scan' AND state = 'failed'",
    )
    .fetch_one(database.pool())
    .await
    .expect("failed job count");
    assert_eq!(failed_jobs, 1);
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_root_reports_permission_denied_when_platform_enforces_mode_bits() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    fs::set_permissions(&library, fs::Permissions::from_mode(0o000)).expect("remove permissions");
    let platform_denies = matches!(
        fs::read_dir(&library),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    let result = service
        .configure_library(library.to_string_lossy().into_owned())
        .await;
    fs::set_permissions(&library, fs::Permissions::from_mode(0o700)).expect("restore permissions");
    if platform_denies {
        assert_eq!(
            result.expect_err("permission denied").code(),
            "PERMISSION_DENIED"
        );
    }
}

#[tokio::test]
async fn file_count_and_total_size_limits_use_distinct_stable_code() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "count", "name: Count\ndescription: Count", "body");
    fs::write(library.join("count/second.txt"), "x").expect("second file");
    write_skill(&library, "total", "name: Total\ndescription: Total", "body");
    fs::write(library.join("total/payload.txt"), "1234567890").expect("payload");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: 45,
            max_files: 1,
            max_preview_bytes: 1024,
            stability_attempts: 2,
        },
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 2);
    assert!(
        skills
            .iter()
            .all(|skill| skill.error_code.as_deref() == Some("FILE_LIMIT_EXCEEDED"))
    );
}

#[tokio::test]
async fn repeated_mutation_is_updating_and_keeps_last_good_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "moving",
        "name: Moving\ndescription: Moving",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();
    let hook = Arc::new(|attempt: usize, skill_root: &std::path::Path| {
        fs::write(skill_root.join("moving.txt"), format!("version-{attempt}"))
            .expect("mutate during stability check");
    });
    let mutating = SkillHubService::with_config_and_hook(
        database.pool().clone(),
        ScanConfig {
            stability_attempts: 3,
            ..ScanConfig::default()
        },
        hook,
    );
    let report = mutating.scan_library().await.expect("bounded scan");
    assert_eq!(report.updating_count, 1);
    let detail = mutating.get_skill(&id).await.expect("retained detail");
    assert_eq!(detail.status, SkillStatus::Updating);
    assert_eq!(detail.error_code.as_deref(), Some("CONTENT_UPDATING"));
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escape_broken_loop_and_in_root_links_are_never_followed() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let outside = directory.path().join("outside.txt");
    fs::write(&outside, "secret").expect("outside file");
    for (folder, name) in [
        ("escape", "Escape"),
        ("broken", "Broken"),
        ("loop", "Loop"),
        ("inside", "Inside"),
    ] {
        write_skill(
            &library,
            folder,
            &format!("name: {name}\ndescription: test"),
            "body",
        );
    }
    fs::write(library.join("inside/real.txt"), "inside").expect("inside file");
    symlink(&outside, library.join("escape/link.txt")).expect("escape link");
    symlink("missing-target", library.join("broken/link.txt")).expect("broken link");
    symlink("loop-link", library.join("loop/loop-link")).expect("loop link");
    symlink("real.txt", library.join("inside/link.txt")).expect("in-root link");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skills = service.list_skills().await.expect("list");
    let code = |folder: &str| {
        skills
            .iter()
            .find(|skill| skill.folder == folder)
            .and_then(|skill| skill.error_code.as_deref())
    };
    assert_eq!(code("escape"), Some("PATH_ESCAPE"));
    assert_eq!(code("broken"), Some("ENTRY_MISSING"));
    assert_eq!(code("loop"), Some("SYMLINK_UNSUPPORTED"));
    assert_eq!(code("inside"), Some("SYMLINK_UNSUPPORTED"));
}

#[cfg(unix)]
#[tokio::test]
async fn preview_rejects_an_intermediate_symlink_added_after_indexing() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "preview-link",
        "name: Preview Link\ndescription: Preview Link",
        "body",
    );
    fs::create_dir(library.join("preview-link/references")).expect("references directory");
    fs::write(
        library.join("preview-link/references/data.txt"),
        "same bytes",
    )
    .expect("indexed data");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();

    fs::remove_dir_all(library.join("preview-link/references")).expect("remove indexed directory");
    fs::create_dir(library.join("replacement")).expect("replacement directory");
    fs::write(library.join("replacement/data.txt"), "same bytes").expect("same replacement bytes");
    symlink("../replacement", library.join("preview-link/references"))
        .expect("intermediate symlink");

    assert_eq!(
        service
            .preview_file(&id, "references/data.txt")
            .await
            .expect_err("intermediate link rejected")
            .code(),
        "SYMLINK_UNSUPPORTED"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn executable_script_and_remote_url_are_inert_data() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "inert",
        "name: Inert\ndescription: https://example.invalid/never-fetch",
        "URL is inert",
    );
    let side_effect = directory.path().join("must-not-exist");
    let script = library.join("inert/run.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", side_effect.display()),
    )
    .expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("executable mode");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    assert!(!side_effect.exists());
    let id = service.list_skills().await.expect("list")[0].id.clone();
    let detail = service.get_skill(&id).await.expect("detail");
    let script_file = detail
        .current_files
        .iter()
        .find(|file| file.relative_path == "run.sh")
        .expect("indexed script");
    assert!(script_file.executable);
    assert_eq!(script_file.kind, "script");
}

#[tokio::test]
async fn prompt_backup_replace_and_skill_scan_remain_isolated() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "isolated",
        "name: Isolated\ndescription: Isolated",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let before = export_document(database.pool())
        .await
        .expect("export prompt data");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skill_id = service.list_skills().await.expect("list")[0].id.clone();
    commit_import(database.pool(), &before, ImportMode::Replace)
        .await
        .expect("replace prompt backup");
    assert_eq!(
        service
            .get_skill(&skill_id)
            .await
            .expect("skill survives")
            .revisions
            .len(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, Option<i64>>("SELECT SUM(copy_count) FROM prompts")
            .fetch_one(database.pool())
            .await
            .expect("prompt counts")
            .unwrap_or(0),
        0
    );
}

#[tokio::test]
async fn manual_scan_records_completed_job_and_logs() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan empty root");
    assert_eq!(report.valid_count, 0);

    let repository = SkillHubRepository::new(database.pool().clone());
    let (state, log_count): (String, i64) = sqlx::query_as(
        "SELECT j.state, COUNT(l.id) FROM sh_operation_jobs j JOIN sh_operation_logs l ON l.job_id = j.id WHERE j.id = ? GROUP BY j.id",
    )
    .bind(&report.job_id)
    .fetch_one(repository.pool())
    .await
    .expect("job and logs");
    assert_eq!(state, "completed");
    assert!(log_count >= 2);
}

#[tokio::test]
async fn list_query_filters_keyword_and_status_with_stable_dto() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "alpha",
        "name: Alpha Tool\ndescription: Finds Needles",
        "body",
    );
    fs::create_dir(library.join("invalid")).expect("invalid folder");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");

    assert_eq!(
        service
            .query_skills(SkillListQuery::default())
            .await
            .expect("all")
            .len(),
        2
    );
    let keyword = service
        .query_skills(SkillListQuery {
            keyword: Some("NEEDLES".to_string()),
            statuses: None,
        })
        .await
        .expect("description search");
    assert_eq!(keyword.len(), 1);
    assert_eq!(keyword[0].name.as_deref(), Some("Alpha Tool"));
    let invalid = service
        .query_skills(SkillListQuery {
            keyword: None,
            statuses: Some(vec![SkillStatus::Invalid]),
        })
        .await
        .expect("status search");
    assert_eq!(invalid.len(), 1);
    assert_eq!(invalid[0].folder, "invalid");

    let json = serde_json::to_value(SkillListQuery {
        keyword: Some("alpha".into()),
        statuses: Some(vec![SkillStatus::Valid]),
    })
    .expect("serialize query");
    assert_eq!(json["keyword"], "alpha");
    assert_eq!(json["statuses"][0], "valid");
}

#[tokio::test]
async fn configure_and_scan_operations_are_audited_without_raw_paths() {
    let directory = tempdir().expect("temporary directory");
    let first = directory.path().join("first-library");
    let second = directory.path().join("second-library");
    fs::create_dir(&first).expect("first library");
    fs::create_dir(&second).expect("second library");
    let missing = directory.path().join("private-missing-library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());

    service
        .configure_library(first.to_string_lossy().into_owned())
        .await
        .expect("first configure");
    assert_eq!(
        service
            .configure_library(missing.to_string_lossy().into_owned())
            .await
            .expect_err("invalid configure")
            .code(),
        "ENTRY_MISSING"
    );
    service
        .configure_library(second.to_string_lossy().into_owned())
        .await
        .expect("reselect");
    service.scan_library().await.expect("scan");

    let jobs: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT kind, state, input_hash, safe_summary FROM sh_operation_jobs ORDER BY started_at, rowid",
    )
    .fetch_all(database.pool())
    .await
    .expect("operation jobs");
    assert_eq!(
        jobs.iter()
            .map(|(kind, state, _, _)| (kind.as_str(), state.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("configure", "completed"),
            ("configure", "failed"),
            ("configure", "completed"),
            ("scan", "completed"),
        ]
    );
    assert!(jobs.iter().all(|(_, _, hash, _)| hash.len() == 64));
    let unsafe_path = directory.path().to_string_lossy();
    assert!(
        jobs.iter()
            .all(|(_, _, _, summary)| !summary.contains(unsafe_path.as_ref()))
    );
    let logs: Vec<String> = sqlx::query_scalar(
        "SELECT safe_detail FROM sh_operation_logs ORDER BY occurred_at, sequence",
    )
    .fetch_all(database.pool())
    .await
    .expect("operation logs");
    assert!(logs.len() >= 8);
    assert!(
        logs.iter()
            .all(|detail| !detail.contains(unsafe_path.as_ref()))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn backslash_root_child_is_opaque_and_bad_neighbor_does_not_abort_scan() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "valid\\folder",
        "name: Backslash Folder\ndescription: platform-valid child",
        "body",
    );
    fs::create_dir(library.join("bad-neighbor")).expect("bad neighbor");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("partial scan succeeds");
    assert_eq!(report.valid_count, 1);
    assert_eq!(report.invalid_count, 1);
    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 2);
    assert!(
        skills
            .iter()
            .any(|item| { item.folder == "valid\\folder" && item.status == SkillStatus::Valid })
    );
}

#[tokio::test]
async fn unknown_database_enum_values_fail_closed() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "one", "name: One\ndescription: One", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(database.pool())
        .await
        .expect("enable corruption fixture");
    sqlx::query("UPDATE sh_skills SET status = 'future_status'")
        .execute(database.pool())
        .await
        .expect("corrupt status");
    assert_eq!(
        service
            .list_skills()
            .await
            .expect_err("unknown skill status rejected")
            .code(),
        "DATABASE_ERROR"
    );
    sqlx::query("UPDATE sh_skills SET status = 'valid', error_code = NULL, error_message = NULL")
        .execute(database.pool())
        .await
        .expect("restore skill status");
    sqlx::query("UPDATE sh_libraries SET status = 'future_status'")
        .execute(database.pool())
        .await
        .expect("corrupt library status");
    assert_eq!(
        service
            .get_library()
            .await
            .expect_err("unknown library status rejected")
            .code(),
        "DATABASE_ERROR"
    );
}

#[test]
fn command_boundary_types_and_registered_command_names_are_stable() {
    let query = SkillListQuery {
        keyword: Some("needle".into()),
        statuses: Some(vec![SkillStatus::Valid]),
    };
    let query_json = serde_json::to_value(query).expect("query json");
    assert!(query_json.get("keyword").is_some());
    assert!(query_json.get("statuses").is_some());
    assert!(query_json.get("status_list").is_none());

    let payload: ErrorPayload = AppError::skill_hub("PATH_ESCAPE", "安全消息").into();
    assert_eq!(payload.code, "PATH_ESCAPE");
    assert_eq!(payload.message, "安全消息");
    assert_eq!(
        serde_json::to_value(&payload).expect("error json"),
        serde_json::json!({"code": "PATH_ESCAPE", "message": "安全消息"})
    );

    assert_eq!(
        serde_json::to_value(skill_hub_change_event("configured", "library", None))
            .expect("configured event"),
        serde_json::json!({"action":"configured", "libraryId":"library", "jobId":null})
    );
    assert_eq!(
        serde_json::to_value(skill_hub_change_event(
            "scanned",
            "library",
            Some("job".to_string())
        ))
        .expect("scanned event"),
        serde_json::json!({"action":"scanned", "libraryId":"library", "jobId":"job"})
    );

    let lib_source = include_str!("../lib.rs");
    for command in [
        "skill_hub_get_library",
        "skill_hub_configure_library",
        "skill_hub_scan_library",
        "skill_hub_list_skills",
        "skill_hub_get_skill",
        "skill_hub_preview_file",
    ] {
        assert_eq!(
            lib_source
                .matches(&format!("skill_hub_commands::{command}"))
                .count(),
            1,
            "{command} must be registered exactly once"
        );
    }
}

#[tokio::test]
async fn blocking_task_panic_marks_scan_job_and_library_failed() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(|point, _| {
            if point == FsRacePoint::BeforeOpenRoot {
                panic!("deterministic join failure");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    assert_eq!(
        service
            .scan_library()
            .await
            .expect_err("join failure")
            .code(),
        "ROOT_UNVERIFIED"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM sh_operation_jobs WHERE kind = 'scan' ORDER BY started_at DESC LIMIT 1",
        )
        .fetch_one(database.pool())
        .await
        .expect("job state"),
        "failed"
    );
    assert_eq!(
        service
            .get_library()
            .await
            .expect("library")
            .expect("configured")
            .status,
        LibraryStatus::Error
    );
}

#[cfg(unix)]
#[tokio::test]
async fn root_swap_before_capability_open_never_reads_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let saved = directory.path().join("saved-library");
    let external = directory.path().join("external");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&external).expect("external");
    write_skill(
        &library,
        "inside",
        "name: Inside\ndescription: Safe",
        "safe",
    );
    write_skill(
        &external,
        "outside",
        "name: Outside\ndescription: Secret",
        "EXTERNAL_SECRET_BYTES",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let library_for_hook = library.clone();
    let saved_for_hook = saved.clone();
    let external_for_hook = external.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, _| {
            if point == FsRacePoint::BeforeOpenRoot && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::rename(&library_for_hook, &saved_for_hook).expect("move authorized root");
                symlink(&external_for_hook, &library_for_hook).expect("swap root to symlink");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    assert_eq!(
        service
            .scan_library()
            .await
            .expect_err("swapped root rejected")
            .code(),
        "ROOT_UNVERIFIED"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_revisions")
            .fetch_one(database.pool())
            .await
            .expect("revision count"),
        0
    );
    let manifests: Vec<String> = sqlx::query_scalar("SELECT manifest_json FROM sh_skill_revisions")
        .fetch_all(database.pool())
        .await
        .expect("manifests");
    assert!(
        manifests
            .iter()
            .all(|value| !value.contains("EXTERNAL_SECRET_BYTES"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_swap_before_nofollow_open_never_hashes_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::write(library.join("race/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("outside-secret.txt");
    fs::write(&outside, "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/data.txt");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenScanFile
                && logical == std::path::Path::new("race/data.txt")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_file(&target).expect("remove safe file");
                symlink(&outside_for_hook, &target).expect("swap to outside symlink");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service
        .scan_library()
        .await
        .expect("scan records invalid skill");
    assert_eq!(report.invalid_count, 1);
    let detail = service
        .get_skill(&service.list_skills().await.expect("list")[0].id)
        .await
        .expect("detail");
    assert!(matches!(
        detail.error_code.as_deref(),
        Some("PATH_ESCAPE" | "SYMLINK_UNSUPPORTED")
    ));
    assert!(detail.revisions.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn preview_swap_before_nofollow_open_never_returns_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::write(library.join("race/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("outside-secret.txt");
    fs::write(&outside, "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/data.txt");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenPreviewFile
                && logical == std::path::Path::new("race/data.txt")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_file(&target).expect("remove safe file");
                symlink(&outside_for_hook, &target).expect("swap to outside symlink");
            }
        }),
    );
    let error = service
        .preview_file(&id, "data.txt")
        .await
        .expect_err("swapped preview rejected");
    assert!(matches!(
        error.code(),
        "PATH_ESCAPE" | "SYMLINK_UNSUPPORTED"
    ));
    assert!(!error.to_string().contains("EXTERNAL_SECRET_BYTES"));
}

#[cfg(unix)]
#[tokio::test]
async fn intermediate_swap_after_metadata_never_opens_external_directory() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::create_dir(library.join("race/references")).expect("references");
    fs::write(library.join("race/references/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("external-directory");
    fs::create_dir(&outside).expect("external directory");
    fs::write(outside.join("data.txt"), "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();

    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/references");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenPreviewDirectory
                && logical == std::path::Path::new("race/references")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_dir_all(&target).expect("remove authorized directory");
                symlink(&outside_for_hook, &target).expect("swap intermediate to symlink");
            }
        }),
    );
    let error = service
        .preview_file(&id, "references/data.txt")
        .await
        .expect_err("swapped intermediate rejected");
    assert!(matches!(
        error.code(),
        "PATH_ESCAPE" | "SYMLINK_UNSUPPORTED"
    ));
    assert!(!error.to_string().contains("EXTERNAL_SECRET_BYTES"));
}
