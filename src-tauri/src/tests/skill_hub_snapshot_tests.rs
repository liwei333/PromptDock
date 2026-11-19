use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{SkillDetail, SkillListQuery},
        repositories::SkillHubRepository,
        services::SkillHubService,
        snapshots::{
            create_skill_snapshot, create_skill_snapshot_with_hook, open_skill_snapshot,
            restore_preview::{preview_skill_restore, preview_skill_restore_with_hook},
        },
    },
};

async fn indexed_skill(root: &Path) -> (Database, SkillHubRepository, SkillDetail) {
    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let id = index_in_pool(root, database.pool()).await;
    let repo = SkillHubRepository::new(database.pool().clone());
    let detail = repo.get_skill(&id).await.unwrap();
    (database, repo, detail)
}

async fn index_in_pool(root: &Path, pool: &sqlx::SqlitePool) -> String {
    index_library(&root.join("library"), pool).await
}

async fn index_library(library: &Path, pool: &sqlx::SqlitePool) -> String {
    let skill = library.join("review");
    fs::create_dir_all(skill.join("scripts")).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: Review\ndescription: Keep decisions\n---\noriginal text",
    )
    .unwrap();
    let script = skill.join("scripts/local.sh");
    fs::write(&script, b"#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let service = SkillHubService::new(pool.clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .unwrap();
    service.scan_library().await.unwrap();
    service
        .query_skills(SkillListQuery::default())
        .await
        .unwrap()
        .remove(0)
        .id
}

#[tokio::test]
#[ignore = "creates and mounts an isolated APFS image using hdiutil"]
async fn restore_on_another_volume_resumes_and_rolls_back_after_sqlite_reopen() {
    use std::os::unix::fs::MetadataExt;

    use crate::skill_hub::{
        import_recovery::RecoveryOutcome,
        snapshots::restore_apply::{
            execution::{
                execute_skill_restore, recover_interrupted_restores, roll_back_skill_restore,
            },
            prepare_skill_restore,
        },
    };

    let mut image =
        super::skill_hub_import_stage_tests::MountedStagingImage::with_filesystem("256m", "APFS");
    for rollback in [false, true] {
        let temp = tempdir().unwrap();
        let host = temp.path();
        let library = image.mount.join(if rollback {
            "rollback-library"
        } else {
            "forward-library"
        });
        let path = host.join("promptdock.sqlite3");
        let database = Database::connect_path(&path).await.unwrap();
        let skill = index_library(&library, database.pool()).await;
        let repo = SkillHubRepository::new(database.pool().clone());
        let live = library.join("review");
        let device = fs::metadata(&live).unwrap().dev();
        assert_ne!(device, fs::metadata(host).unwrap().dev());
        eprintln!(
            "rollback={rollback}; central library {} device {device}; control {}",
            library.display(),
            host.display()
        );
        let original_inode = fs::metadata(&live).unwrap().ino();
        let historical_bytes = fs::read(live.join("SKILL.md")).unwrap();
        let history = repo
            .get_skill(&skill)
            .await
            .unwrap()
            .current_revision_id
            .unwrap();
        create_skill_snapshot(&repo, host, &skill, &history)
            .await
            .unwrap();
        let current_bytes =
            b"---\nname: Updated Review\ndescription: Current revision\n---\nnew body";
        fs::write(live.join("SKILL.md"), current_bytes).unwrap();
        SkillHubService::new(database.pool().clone())
            .scan_library()
            .await
            .unwrap();
        let preview = preview_skill_restore(&repo, host, &skill, &history)
            .await
            .unwrap();
        let operation = uuid::Uuid::new_v4().to_string();
        let container = library.join(format!(".promptdock-restore-{operation}"));
        let prepare = || {
            prepare_skill_restore(
                &repo,
                host,
                &skill,
                &history,
                &operation,
                &preview.plan_hash,
            )
        };
        let mut original_attempt_inode = None;
        if !rollback {
            fs::create_dir(&container).unwrap();
            let sentinel = container.join("unrelated.txt");
            fs::write(&sentinel, b"preserve this directory").unwrap();
            assert!(prepare().await.is_err());
            assert_eq!(fs::read(sentinel).unwrap(), b"preserve this directory");
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sh_skill_restore_operations")
                .fetch_one(database.pool())
                .await
                .unwrap();
            assert_eq!(count, 0);
            fs::rename(&container, library.join(".unrelated-restore-fixture")).unwrap();

            sqlx::query("CREATE TRIGGER stop_restore_prepare BEFORE INSERT ON sh_skill_restore_operations BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
                .execute(database.pool()).await.unwrap();
            assert_eq!(prepare().await.unwrap_err().code(), "DATABASE_ERROR");
            let receipt_path = host
                .join("skill_hub/restores")
                .join(format!("{operation}.json"));
            let receipt: serde_json::Value =
                serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
            let temporarily_detached = receipt_path.with_extension("detached");
            fs::rename(&receipt_path, &temporarily_detached).unwrap();
            assert!(prepare().await.is_err());
            assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), current_bytes);
            assert_eq!(
                fs::read(container.join("candidate/SKILL.md")).unwrap(),
                historical_bytes
            );
            fs::rename(&temporarily_detached, &receipt_path).unwrap();
            let attempt = library.join(receipt["attempt"].as_str().unwrap());
            original_attempt_inode = Some(fs::metadata(&container).unwrap().ino());
            fs::rename(&container, &attempt).unwrap();
            sqlx::query("DROP TRIGGER stop_restore_prepare")
                .execute(database.pool())
                .await
                .unwrap();
        }
        prepare()
            .await
            .expect("prepare restore across control and library volumes");
        if let Some(expected) = original_attempt_inode {
            assert_eq!(fs::metadata(&container).unwrap().ino(), expected);
        }
        let private = container.join("candidate");
        let target_inode = fs::metadata(&private).unwrap().ino();
        assert_eq!(fs::metadata(&private).unwrap().dev(), device);
        assert_ne!(original_inode, target_inode);
        assert_eq!(
            fs::read(private.join("SKILL.md")).unwrap(),
            historical_bytes
        );
        assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), current_bytes);
        let intent: String =
            sqlx::query_scalar("SELECT intent_json FROM sh_skill_restore_operations WHERE id = ?")
                .bind(&operation)
                .fetch_one(database.pool())
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&intent).unwrap()["version"],
            2
        );
        assert_eq!(
            fs::read(container.join("intent.json")).unwrap(),
            intent.as_bytes()
        );
        sqlx::query("CREATE TRIGGER stop_restore_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
            .execute(database.pool()).await.unwrap();
        assert_eq!(
            execute_skill_restore(&repo, host, &operation)
                .await
                .unwrap_err()
                .code(),
            "DATABASE_ERROR"
        );
        assert_eq!(fs::metadata(&live).unwrap().ino(), target_inode);
        assert_eq!(fs::metadata(&private).unwrap().ino(), original_inode);
        SkillHubService::new(database.pool().clone())
            .scan_library()
            .await
            .unwrap();
        assert_eq!(
            repo.get_skill(&skill)
                .await
                .unwrap()
                .current_revision_id
                .as_deref(),
            Some(preview.current_revision_id.as_str())
        );
        drop(repo);
        database.close().await;

        let mut reopened = Database::connect_path(&path).await.unwrap();
        if rollback {
            let repo = SkillHubRepository::new(reopened.pool().clone());
            assert_eq!(
                roll_back_skill_restore(&repo, host, &operation)
                    .await
                    .unwrap_err()
                    .code(),
                "DATABASE_ERROR"
            );
            assert_eq!(fs::metadata(&live).unwrap().ino(), original_inode);
            assert_eq!(fs::metadata(&private).unwrap().ino(), target_inode);
            let requested: bool = sqlx::query_scalar(
                "SELECT rollback_requested FROM sh_skill_restore_operations WHERE id = ?",
            )
            .bind(&operation)
            .fetch_one(reopened.pool())
            .await
            .unwrap();
            assert!(requested);
            drop(repo);
            reopened.close().await;
            reopened = Database::connect_path(&path).await.unwrap();
        }
        let repo = SkillHubRepository::new(reopened.pool().clone());
        sqlx::query("DROP TRIGGER stop_restore_event")
            .execute(reopened.pool())
            .await
            .unwrap();
        let results = recover_interrupted_restores(&repo, host).await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].outcome, RecoveryOutcome::Completed);
        let (state, event, revision, live_inode, other_inode, expected_bytes) = if rollback {
            (
                "rolled_back",
                "SKILL_RESTORE_ROLLED_BACK",
                preview.current_revision_id.as_str(),
                original_inode,
                target_inode,
                current_bytes.as_slice(),
            )
        } else {
            (
                "committed",
                "SKILL_RESTORE_COMMITTED",
                history.as_str(),
                target_inode,
                original_inode,
                historical_bytes.as_slice(),
            )
        };
        assert_eq!(fs::metadata(&live).unwrap().ino(), live_inode);
        assert_eq!(fs::metadata(&private).unwrap().ino(), other_inode);
        assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), expected_bytes);
        for directory in [&live, &private] {
            let script = directory.join("scripts/local.sh");
            assert_eq!(fs::read(&script).unwrap(), b"#!/bin/sh\nexit 1\n");
            assert_eq!(
                fs::metadata(script).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        assert_eq!(
            repo.get_skill(&skill)
                .await
                .unwrap()
                .current_revision_id
                .as_deref(),
            Some(revision)
        );
        let actual: Vec<(String, String)> = sqlx::query_as("SELECT o.state, e.code FROM sh_skill_restore_operations o JOIN sh_skill_restore_events e ON e.operation_id = o.id")
            .fetch_all(reopened.pool()).await.unwrap();
        assert_eq!(actual, [(state.to_owned(), event.to_owned())]);
        let skills: i64 = sqlx::query_scalar("SELECT count(*) FROM sh_skills")
            .fetch_one(reopened.pool())
            .await
            .unwrap();
        assert_eq!(skills, 1);
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(reopened.pool())
            .await
            .unwrap();
        assert_eq!(integrity, "ok");
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(reopened.pool())
                .await
                .unwrap()
                .is_empty()
        );
        drop(repo);
        reopened.close().await;
    }
    assert!(image.detach());
}

#[tokio::test]
async fn durable_snapshot_retries_after_db_failure_and_remains_available_as_history() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let revision = skill.current_revision_id.as_deref().unwrap();
    let source = root.join("library/review/SKILL.md");
    let original = fs::read(&source).unwrap();
    sqlx::query("CREATE TRIGGER stop_snapshot BEFORE INSERT ON sh_skill_snapshots BEGIN SELECT RAISE(FAIL, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert!(
        create_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    let stored = root
        .join("skill_hub/snapshots")
        .join(revision)
        .join("files");
    assert_eq!(fs::read(stored.join("SKILL.md")).unwrap(), original);
    let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&stored).unwrap());
    assert!(
        open_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER stop_snapshot")
        .execute(database.pool())
        .await
        .unwrap();
    database.pool().close().await;

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    let saved = create_skill_snapshot(&repo, root, &skill.id, revision)
        .await
        .unwrap();
    let again = create_skill_snapshot(&repo, root, &skill.id, revision)
        .await
        .unwrap();
    assert_eq!(saved, again);
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&fs::metadata(&stored).unwrap()),
        inode
    );
    assert_eq!(
        fs::metadata(stored.join("scripts/local.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_snapshots")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(fs::read(&source).unwrap(), original);

    fs::write(
        &source,
        b"---\nname: Review\ndescription: Keep decisions\n---\nchanged text",
    )
    .unwrap();
    SkillHubService::new(database.pool().clone())
        .scan_library()
        .await
        .unwrap();
    assert_eq!(
        open_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .unwrap(),
        saved
    );
    assert_eq!(fs::read(stored.join("SKILL.md")).unwrap(), original);
    let snapshot_directory = stored.parent().unwrap();
    assert_eq!(
        fs::metadata(snapshot_directory)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    fs::set_permissions(snapshot_directory, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        open_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    fs::set_permissions(snapshot_directory, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(stored.join("SKILL.md"), b"unexpected edit").unwrap();
    assert!(
        open_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read(stored.join("SKILL.md")).unwrap(),
        b"unexpected edit"
    );
}

#[tokio::test]
async fn snapshot_rejects_stale_source_and_never_adopts_an_unknown_destination() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let revision = skill.current_revision_id.as_deref().unwrap();
    let source = root.join("library/review/SKILL.md");
    let original = fs::read(&source).unwrap();
    fs::write(&source, b"changed on disk").unwrap();
    assert!(
        create_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    let target = root.join("skill_hub/snapshots").join(revision);
    assert!(!target.exists());
    fs::write(&source, original).unwrap();
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("unknown"), b"keep it").unwrap();
    assert!(
        create_skill_snapshot(&repo, root, &skill.id, revision)
            .await
            .is_err()
    );
    assert_eq!(fs::read(target.join("unknown")).unwrap(), b"keep it");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_snapshots")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn snapshot_refuses_late_artifact_change_before_indexing() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let revision = skill.current_revision_id.as_deref().unwrap();
    let artifact = root.join("skill_hub/snapshots").join(revision);
    let file = artifact.join("files/SKILL.md");
    let result = create_skill_snapshot_with_hook(&repo, root, &skill.id, revision, || {
        let mut bytes = fs::read(&file).unwrap();
        bytes[0] ^= 1;
        fs::write(&file, bytes).unwrap();
    })
    .await;
    assert_eq!(result.unwrap_err().code(), "SNAPSHOT_INVALID");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_snapshots")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(artifact.join("snapshot.json").is_file());
}

#[tokio::test]
async fn snapshot_upgrade_preserves_v6_skill_and_prompt_facts() {
    assert_snapshot_upgrade(6).await;
}

#[tokio::test]
async fn restore_upgrade_preserves_v7_saved_snapshot_and_prompt_facts() {
    assert_snapshot_upgrade(7).await;
}

#[tokio::test]
async fn restore_execution_upgrade_resumes_a_real_v8_preparation() {
    assert_restore_preparation_upgrade(8).await;
}

#[tokio::test]
async fn migration_schema_upgrade_preserves_a_real_v9_restore_preparation() {
    assert_restore_preparation_upgrade(9).await;
}

#[tokio::test]
async fn migration_archive_schema_upgrade_preserves_a_real_v10_restore_preparation() {
    assert_restore_preparation_upgrade(10).await;
}

#[tokio::test]
async fn migration_termination_schema_upgrade_preserves_a_real_v11_restore_preparation() {
    assert_restore_preparation_upgrade(11).await;
}

async fn assert_restore_preparation_upgrade(version: u32) {
    use crate::skill_hub::snapshots::restore_apply::execution::execute_skill_restore;
    let temp = tempdir().unwrap();
    let root = temp.path();
    let old = historical_snapshot_pool(root, version).await;
    let skill_id = index_in_pool(root, &old).await;
    let old_repo = SkillHubRepository::new(old.clone());
    let indexed_revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sh_skills WHERE id = ?")
            .bind(&skill_id)
            .fetch_one(&old)
            .await
            .unwrap();
    let (_, target, operation) =
        prepare_restore_fixture(root, &old_repo, &skill_id, indexed_revision).await;
    old.close().await;

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let migration_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_migrations")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(migration_rows, 0);
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(database.pool())
            .await
            .unwrap()
            .is_empty()
    );
    let repo = SkillHubRepository::new(database.pool().clone());
    let (state, rollback_requested): (String, bool) = sqlx::query_as(
        "SELECT state, rollback_requested FROM sh_skill_restore_operations WHERE id = ?",
    )
    .bind(&operation)
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!((state.as_str(), rollback_requested), ("prepared", false));
    execute_skill_restore(&repo, root, &operation)
        .await
        .unwrap();
    assert_eq!(
        repo.get_skill(&skill_id).await.unwrap().current_revision_id,
        Some(target)
    );
}

async fn historical_snapshot_pool(root: &Path, version: u32) -> sqlx::SqlitePool {
    use sqlx::{migrate::Migrator, sqlite::SqliteConnectOptions};
    let migrations = root.join("historical");
    fs::create_dir(&migrations).unwrap();
    for entry in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_str()
            .unwrap()
            .split('_')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap()
            <= version
        {
            fs::copy(entry.path(), migrations.join(entry.file_name())).unwrap();
        }
    }
    let old = sqlx::SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(root.join("promptdock.sqlite3"))
            .create_if_missing(true)
            .foreign_keys(true),
    )
    .await
    .unwrap();
    Migrator::new(migrations)
        .await
        .unwrap()
        .run(&old)
        .await
        .unwrap();
    old
}

async fn assert_snapshot_upgrade(version: u32) {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let path = root.join("promptdock.sqlite3");
    let old = historical_snapshot_pool(root, version).await;
    // Seed the unchanged index tables with a real scan from a separate database.
    // The current scanner requires v8, while the database under test stays at v6/v7.
    let seed_path = root.join("current-seed.sqlite3");
    let seed = Database::connect_path(&seed_path).await.unwrap();
    let skill_id = index_in_pool(root, seed.pool()).await;
    seed.close().await;
    let mut connection = old.acquire().await.unwrap();
    sqlx::query("ATTACH DATABASE ? AS current_seed")
        .bind(seed_path.to_str().unwrap())
        .execute(&mut *connection)
        .await
        .unwrap();
    let mut transaction = sqlx::Connection::begin(&mut *connection).await.unwrap();
    sqlx::query("PRAGMA defer_foreign_keys = ON")
        .execute(&mut *transaction)
        .await
        .unwrap();
    for table in [
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
    ] {
        sqlx::query(&format!(
            "INSERT INTO {table} SELECT * FROM current_seed.{table}"
        ))
        .execute(&mut *transaction)
        .await
        .unwrap();
    }
    transaction.commit().await.unwrap();
    sqlx::query("DETACH DATABASE current_seed")
        .execute(&mut *connection)
        .await
        .unwrap();
    drop(connection);
    let revision: String =
        sqlx::query_scalar("SELECT current_revision_id FROM sh_skills WHERE id = ?")
            .bind(&skill_id)
            .fetch_one(&old)
            .await
            .unwrap();
    let files: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT relative_path, sha256, size_bytes FROM sh_skill_files WHERE revision_id = ? ORDER BY relative_path"
    ).bind(&revision).fetch_all(&old).await.unwrap();
    sqlx::query("INSERT INTO categories (id,name,created_at,updated_at) VALUES ('legacy-category','Legacy',1,1)")
        .execute(&old).await.unwrap();
    sqlx::query("INSERT INTO prompts (id,title,body,category_id,created_at,updated_at) VALUES ('legacy-prompt','Legacy','preserved body','legacy-category',1,1)")
        .execute(&old).await.unwrap();
    let saved_snapshot = if version == 7 {
        let old_repo = SkillHubRepository::new(old.clone());
        Some(
            create_skill_snapshot(&old_repo, root, &skill_id, &revision)
                .await
                .unwrap(),
        )
    } else {
        None
    };
    let version_checksums: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&old)
            .await
            .unwrap();
    assert_eq!(version_checksums.len(), version as usize);
    old.close().await;

    let database = Database::connect_path(&path).await.unwrap();
    let pool = database.pool();
    let migrated: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(&migrated[..version as usize], version_checksums);
    assert_eq!(
        migrated.iter().map(|row| row.0).collect::<Vec<_>>(),
        (1..=17).chain(std::iter::once(19)).collect::<Vec<_>>()
    );
    let body: String = sqlx::query_scalar("SELECT body FROM prompts WHERE id = 'legacy-prompt'")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(body, "preserved body");
    let repo = SkillHubRepository::new(pool.clone());
    let after = repo.get_skill(&skill_id).await.unwrap();
    assert_eq!(after.current_revision_id, Some(revision.clone()));
    assert_eq!(
        after
            .current_files
            .into_iter()
            .map(|file| (file.relative_path, file.sha256, file.size_bytes))
            .collect::<Vec<_>>(),
        files
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_snapshots")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(count, i64::from(saved_snapshot.is_some()));
    if let Some(saved_snapshot) = saved_snapshot {
        assert_eq!(
            open_skill_snapshot(&repo, root, &skill_id, &revision)
                .await
                .unwrap(),
            saved_snapshot
        );
    }
    let operations: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_restore_operations")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(operations, 0);
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(pool)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn skill_detail_reports_saved_snapshot_and_handles_malformed_timestamp() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let revision = skill.current_revision_id.as_deref().unwrap();
    assert!(skill.revisions[0].snapshot_created_at.is_none());
    create_skill_snapshot(&repo, root, &skill.id, revision)
        .await
        .unwrap();
    let detail = repo.get_skill(&skill.id).await.unwrap();
    assert!(detail.revisions[0].snapshot_created_at.is_some());
    sqlx::query(
        "UPDATE sh_skill_snapshots SET created_at = 'not a timestamp' WHERE revision_id = ?",
    )
    .bind(revision)
    .execute(database.pool())
    .await
    .unwrap();
    assert_eq!(
        repo.get_skill(&skill.id).await.unwrap_err().code(),
        "DATABASE_ERROR"
    );
}

#[tokio::test]
async fn restore_preview_compares_verified_history_without_writing_and_rejects_stale_live_tree() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let historical = skill.current_revision_id.as_deref().unwrap();
    create_skill_snapshot(&repo, root, &skill.id, historical)
        .await
        .unwrap();
    let source = root.join("library/review");
    let modified = b"---\nname: Review\ndescription: Keep decisions\n---\nnew body";
    fs::write(source.join("SKILL.md"), modified).unwrap();
    fs::remove_file(source.join("scripts/local.sh")).unwrap();
    fs::remove_dir(source.join("scripts")).unwrap();
    fs::write(source.join("notes.txt"), b"new notes").unwrap();
    SkillHubService::new(database.pool().clone())
        .scan_library()
        .await
        .unwrap();

    let first = preview_skill_restore(&repo, root, &skill.id, historical)
        .await
        .unwrap();
    let repeated = preview_skill_restore(&repo, root, &skill.id, historical)
        .await
        .unwrap();
    assert_eq!(first, repeated);
    assert_eq!(first.target_revision_id, historical);
    assert_ne!(first.current_revision_id, historical);
    assert_eq!(first.added, ["scripts/local.sh"]);
    assert_eq!(first.modified, ["SKILL.md"]);
    assert_eq!(first.removed, ["notes.txt"]);
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), modified);
    assert!(source.join("notes.txt").is_file());
    assert!(!source.join("scripts/local.sh").exists());
    let snapshots: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skill_snapshots")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(snapshots, 1);

    let prior_directory = root.join("prior-live-directory");
    fs::rename(&source, &prior_directory).unwrap();
    fs::create_dir(&source).unwrap();
    for file in ["SKILL.md", "notes.txt"] {
        fs::copy(prior_directory.join(file), source.join(file)).unwrap();
    }
    let same_bytes_new_identity = preview_skill_restore(&repo, root, &skill.id, historical)
        .await
        .unwrap();
    assert_eq!(
        same_bytes_new_identity.current_manifest_hash,
        first.current_manifest_hash
    );
    assert_ne!(same_bytes_new_identity.plan_hash, first.plan_hash);

    let notes = source.join("notes.txt");
    let late = preview_skill_restore_with_hook(&repo, root, &skill.id, historical, || {
        fs::write(&notes, b"changed after file verification").unwrap();
    })
    .await;
    assert_eq!(late.unwrap_err().code(), "BASE_STALE");
    assert_eq!(
        preview_skill_restore(&repo, root, &skill.id, historical)
            .await
            .unwrap_err()
            .code(),
        "BASE_STALE"
    );
}

#[tokio::test]
async fn restore_preparation_rejects_stale_confirmation_and_reuses_durable_candidate_after_reopen()
{
    use crate::skill_hub::snapshots::restore_apply::prepare_skill_restore;
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, repo, skill) = indexed_skill(root).await;
    let target = skill.current_revision_id.as_deref().unwrap();
    create_skill_snapshot(&repo, root, &skill.id, target)
        .await
        .unwrap();
    let live = root.join("library/review");
    let live_id = fs::metadata(&live).unwrap().ino();
    let original = fs::read(live.join("SKILL.md")).unwrap();
    let current = [original.as_slice(), b"\nnew revision"].concat();
    fs::write(live.join("SKILL.md"), &current).unwrap();
    SkillHubService::new(database.pool().clone())
        .scan_library()
        .await
        .unwrap();
    let preview = preview_skill_restore(&repo, root, &skill.id, target)
        .await
        .unwrap();
    let operation = uuid::Uuid::new_v4().to_string();

    assert_eq!(
        prepare_skill_restore(&repo, root, &skill.id, target, &operation, &"0".repeat(64))
            .await
            .unwrap_err()
            .code(),
        "BASE_STALE"
    );
    assert!(!root.join("skill_hub/restores").exists());
    assert!(
        !root
            .join("skill_hub/snapshots")
            .join(&preview.current_revision_id)
            .exists()
    );

    let unknown = uuid::Uuid::new_v4().to_string();
    let unknown_path = root.join("skill_hub/restores").join(&unknown);
    fs::create_dir_all(&unknown_path).unwrap();
    fs::write(unknown_path.join("intent.json"), b"unrecognized").unwrap();
    assert!(
        prepare_skill_restore(&repo, root, &skill.id, target, &unknown, &preview.plan_hash)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read(unknown_path.join("intent.json")).unwrap(),
        b"unrecognized"
    );

    sqlx::query("CREATE TRIGGER stop_restore BEFORE INSERT ON sh_skill_restore_operations BEGIN SELECT RAISE(FAIL, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        prepare_skill_restore(
            &repo,
            root,
            &skill.id,
            target,
            &operation,
            &preview.plan_hash
        )
        .await
        .unwrap_err()
        .code(),
        "DATABASE_ERROR"
    );
    let operation_dir = root.join("skill_hub/restores").join(&operation);
    let intent = fs::read(operation_dir.join("intent.json")).unwrap();
    let candidate = operation_dir.join("candidate");
    let candidate_id = fs::metadata(&candidate).unwrap().ino();
    assert_eq!(fs::read(candidate.join("SKILL.md")).unwrap(), original);
    assert_ne!(
        fs::metadata(candidate.join("scripts/local.sh"))
            .unwrap()
            .mode()
            & 0o111,
        0
    );
    assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), current);
    assert_eq!(fs::metadata(&live).unwrap().ino(), live_id);
    drop(repo);
    database.pool().close().await;
    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    sqlx::query("DROP TRIGGER stop_restore")
        .execute(database.pool())
        .await
        .unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    let prepare = || {
        prepare_skill_restore(
            &repo,
            root,
            &skill.id,
            target,
            &operation,
            &preview.plan_hash,
        )
    };
    let (first, second) = tokio::join!(prepare(), prepare());
    assert_eq!(first.unwrap(), second.unwrap());
    let sibling = operation_dir.join("keep.txt");
    fs::write(&sibling, b"unowned").unwrap();
    assert_eq!(prepare().await.unwrap_err().code(), "SNAPSHOT_INVALID");
    assert_eq!(fs::read(&sibling).unwrap(), b"unowned");
    fs::remove_file(&sibling).unwrap();
    prepare().await.unwrap();
    assert_eq!(fs::read(operation_dir.join("intent.json")).unwrap(), intent);
    assert_eq!(fs::metadata(&candidate).unwrap().ino(), candidate_id);
    assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), current);
    assert_eq!(fs::metadata(&live).unwrap().ino(), live_id);
    assert_eq!(
        repo.get_skill(&skill.id).await.unwrap().current_revision_id,
        Some(preview.current_revision_id.clone())
    );
    let backup = root
        .join("skill_hub/snapshots")
        .join(&preview.current_revision_id);
    assert_eq!(fs::read(backup.join("files/SKILL.md")).unwrap(), current);
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT id, before_revision_id, target_revision_id, state FROM sh_skill_restore_operations",
    )
    .fetch_all(database.pool())
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(
            operation,
            preview.current_revision_id,
            target.to_owned(),
            "prepared".into()
        )]
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(database.pool())
            .await
            .unwrap()
            .is_empty()
    );
}

async fn prepared_restore(root: &Path) -> (Database, String, String, String, String) {
    let (database, repo, skill) = indexed_skill(root).await;
    let (before, target, operation) =
        prepare_restore_fixture(root, &repo, &skill.id, skill.current_revision_id.unwrap()).await;
    (database, skill.id, before, target, operation)
}

async fn prepare_restore_fixture(
    root: &Path,
    repo: &SkillHubRepository,
    skill_id: &str,
    target: String,
) -> (String, String, String) {
    use crate::skill_hub::snapshots::restore_apply::prepare_skill_restore;

    create_skill_snapshot(repo, root, skill_id, &target)
        .await
        .unwrap();
    fs::write(
        root.join("library/review/SKILL.md"),
        b"---\nname: Updated Review\ndescription: Current revision\n---\nnew body",
    )
    .unwrap();
    SkillHubService::new(repo.pool().clone())
        .scan_library()
        .await
        .unwrap();
    let preview = preview_skill_restore(repo, root, skill_id, &target)
        .await
        .unwrap();
    let operation = uuid::Uuid::new_v4().to_string();
    prepare_skill_restore(
        repo,
        root,
        skill_id,
        &target,
        &operation,
        &preview.plan_hash,
    )
    .await
    .unwrap();
    (preview.current_revision_id, target, operation)
}

#[tokio::test]
async fn restore_execution_reopens_after_event_failure_and_commits_once() {
    use crate::skill_hub::snapshots::restore_apply::execution::execute_skill_restore;
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, target, operation) = prepared_restore(root).await;
    let live = root.join("library/review");
    let private = root
        .join("skill_hub/restores")
        .join(&operation)
        .join("candidate");
    let before_id = fs::metadata(&live).unwrap().ino();
    let target_id = fs::metadata(&private).unwrap().ino();
    let before_bytes = fs::read(live.join("SKILL.md")).unwrap();
    let target_bytes = fs::read(private.join("SKILL.md")).unwrap();
    sqlx::query("CREATE TRIGGER stop_restore_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    assert_eq!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), target_id);
    assert_eq!(fs::metadata(&private).unwrap().ino(), before_id);
    assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), target_bytes);
    assert_eq!(fs::read(private.join("SKILL.md")).unwrap(), before_bytes);
    let detail = repo.get_skill(&skill).await.unwrap();
    assert_eq!(detail.current_revision_id.as_deref(), Some(before.as_str()));
    assert_eq!(detail.name.as_deref(), Some("Updated Review"));
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM sh_skill_restore_operations")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        "prepared"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_restore_events")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        0
    );
    drop(repo);
    database.close().await;

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    sqlx::query("DROP TRIGGER stop_restore_event")
        .execute(database.pool())
        .await
        .unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    let (first, second) = tokio::join!(
        execute_skill_restore(&repo, root, &operation),
        execute_skill_restore(&repo, root, &operation)
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(fs::metadata(&live).unwrap().ino(), target_id);
    assert_eq!(fs::metadata(&private).unwrap().ino(), before_id);
    let detail = repo.get_skill(&skill).await.unwrap();
    assert_eq!(detail.current_revision_id.as_deref(), Some(target.as_str()));
    assert_eq!(detail.name.as_deref(), Some("Review"));
    assert_eq!(detail.description.as_deref(), Some("Keep decisions"));
    assert_eq!(detail.revisions.len(), 2);
    assert_eq!(sqlx::query_as::<_, (String, String)>(
        "SELECT o.state, e.code FROM sh_skill_restore_operations o JOIN sh_skill_restore_events e ON e.operation_id = o.id"
    ).fetch_all(database.pool()).await.unwrap(), [("committed".into(), "SKILL_RESTORE_COMMITTED".into())]);
    assert_eq!(
        sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        "ok"
    );
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(database.pool())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn restore_rollback_keeps_unknown_objects_and_recovers_only_the_owned_pair() {
    use crate::skill_hub::{
        import_recovery::RecoveryOutcome,
        snapshots::restore_apply::execution::{
            execute_skill_restore, recover_interrupted_restores, roll_back_skill_restore,
        },
    };
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, _, operation) = prepared_restore(root).await;
    let live = root.join("library/review");
    let private = root
        .join("skill_hub/restores")
        .join(&operation)
        .join("candidate");
    let before_id = fs::metadata(&live).unwrap().ino();
    let target_id = fs::metadata(&private).unwrap().ino();
    let repo = SkillHubRepository::new(database.pool().clone());
    fs::write(live.join("extra.txt"), b"external content").unwrap();
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read(live.join("extra.txt")).unwrap(),
        b"external content"
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), before_id);
    fs::remove_file(live.join("extra.txt")).unwrap();

    sqlx::query("CREATE TRIGGER stop_restore_commit BEFORE UPDATE ON sh_skill_restore_operations WHEN NEW.state = 'committed' BEGIN SELECT RAISE(IGNORE); END")
        .execute(database.pool()).await.unwrap();
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), target_id);
    let saved_original = root.join("saved-original");
    fs::rename(&private, &saved_original).unwrap();
    fs::create_dir(&private).unwrap();
    fs::write(private.join("external.txt"), b"keep me").unwrap();
    assert!(
        roll_back_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    assert_eq!(fs::read(private.join("external.txt")).unwrap(), b"keep me");
    assert_eq!(fs::metadata(&live).unwrap().ino(), target_id);
    fs::rename(&private, root.join("unknown-object")).unwrap();
    fs::rename(saved_original, &private).unwrap();
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    let sha: String = sqlx::query_scalar(
        "SELECT sha256 FROM sh_skill_files WHERE revision_id = ? AND relative_path = 'SKILL.md'",
    )
    .bind(&before)
    .fetch_one(database.pool())
    .await
    .unwrap();
    sqlx::query(
        "UPDATE sh_skill_files SET sha256 = ? WHERE revision_id = ? AND relative_path = 'SKILL.md'",
    )
    .bind("0".repeat(64))
    .bind(&before)
    .execute(database.pool())
    .await
    .unwrap();
    assert!(
        roll_back_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), target_id);
    sqlx::query(
        "UPDATE sh_skill_files SET sha256 = ? WHERE revision_id = ? AND relative_path = 'SKILL.md'",
    )
    .bind(sha)
    .bind(&before)
    .execute(database.pool())
    .await
    .unwrap();
    sqlx::query("CREATE TRIGGER stop_rollback_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        roll_back_skill_restore(&repo, root, &operation)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), before_id);
    assert_eq!(
        sqlx::query_as::<_, (String, bool)>(
            "SELECT state, rollback_requested FROM sh_skill_restore_operations"
        )
        .fetch_one(database.pool())
        .await
        .unwrap(),
        ("prepared".into(), true)
    );
    drop(repo);
    database.close().await;
    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER stop_rollback_event")
        .execute(database.pool())
        .await
        .unwrap();
    let recovered = recover_interrupted_restores(&repo, root).await.unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].outcome, RecoveryOutcome::Completed);
    roll_back_skill_restore(&repo, root, &operation)
        .await
        .unwrap();
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    assert_eq!(fs::metadata(&live).unwrap().ino(), before_id);
    assert_eq!(fs::metadata(&private).unwrap().ino(), target_id);
    assert_eq!(
        repo.get_skill(&skill).await.unwrap().current_revision_id,
        Some(before)
    );
    assert_eq!(sqlx::query_as::<_, (String, String)>(
        "SELECT o.state, e.code FROM sh_skill_restore_operations o JOIN sh_skill_restore_events e ON e.operation_id = o.id"
    ).fetch_all(database.pool()).await.unwrap(), [("rolled_back".into(), "SKILL_RESTORE_ROLLED_BACK".into())]);
}

#[tokio::test]
async fn restore_execution_rejects_late_candidate_edit_before_exchange() {
    use crate::skill_hub::snapshots::restore_apply::execution::execute_skill_restore_with_hook;
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, _, operation) = prepared_restore(root).await;
    let live = root.join("library/review");
    let private = root
        .join("skill_hub/restores")
        .join(&operation)
        .join("candidate");
    let live_id = fs::metadata(&live).unwrap().ino();
    let candidate_id = fs::metadata(&private).unwrap().ino();
    let live_body = fs::read(live.join("SKILL.md")).unwrap();
    let changed = b"external candidate edit";
    let repo = SkillHubRepository::new(database.pool().clone());
    let result = execute_skill_restore_with_hook(&repo, root, &operation, || {
        fs::write(private.join("SKILL.md"), changed).unwrap();
    })
    .await;
    assert_eq!(result.unwrap_err().code(), "RESTORE_CONFLICT");
    assert_eq!(fs::metadata(&live).unwrap().ino(), live_id);
    assert_eq!(fs::metadata(&private).unwrap().ino(), candidate_id);
    assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), live_body);
    assert_eq!(fs::read(private.join("SKILL.md")).unwrap(), changed);
    assert_eq!(
        repo.get_skill(&skill).await.unwrap().current_revision_id,
        Some(before)
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM sh_skill_restore_operations")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        "prepared"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_restore_events")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn restore_startup_resumes_owned_exchange_but_never_makes_first_move() {
    use crate::skill_hub::{
        import_recovery::RecoveryOutcome,
        snapshots::restore_apply::execution::{
            execute_skill_restore, recover_interrupted_restores,
        },
    };
    use std::os::unix::fs::MetadataExt;

    for moved in [false, true] {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let (database, skill, before, target, operation) = prepared_restore(root).await;
        let live = root.join("library/review");
        let candidate = root
            .join("skill_hub/restores")
            .join(&operation)
            .join("candidate");
        let before_id = fs::metadata(&live).unwrap().ino();
        let target_id = fs::metadata(&candidate).unwrap().ino();
        let repo = SkillHubRepository::new(database.pool().clone());
        if moved {
            sqlx::query("CREATE TRIGGER stop_restore_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
                .execute(database.pool()).await.unwrap();
            assert!(
                execute_skill_restore(&repo, root, &operation)
                    .await
                    .is_err()
            );
            sqlx::query("DROP TRIGGER stop_restore_event")
                .execute(database.pool())
                .await
                .unwrap();
        }
        let malformed_id = uuid::Uuid::new_v4().to_string();
        if moved {
            sqlx::query(
                "INSERT INTO sh_skills (id, library_id, folder, status, first_seen_at, last_seen_at, updated_at)
                 SELECT 'malformed-skill', library_id, 'malformed', 'valid', 0, 0, 0 FROM sh_skills WHERE id = ?",
            ).bind(&skill).execute(database.pool()).await.unwrap();
            sqlx::query(
                "INSERT INTO sh_skill_restore_operations
                    (id, skill_id, before_revision_id, target_revision_id, plan_hash, intent_json, state, created_at)
                 VALUES (?, 'malformed-skill', ?, ?, ?, '{}', 'prepared', 0)",
            ).bind(&malformed_id).bind(&before).bind(&target).bind("0".repeat(64))
                .execute(database.pool()).await.unwrap();
        }
        drop(repo);
        database.close().await;
        let database = Database::connect_path(root.join("promptdock.sqlite3"))
            .await
            .unwrap();
        let repo = SkillHubRepository::new(database.pool().clone());
        let results = recover_interrupted_restores(&repo, root).await.unwrap();
        assert_eq!(results.len(), 1 + usize::from(moved));
        if moved {
            assert_eq!(
                results[0].operation_id.as_deref(),
                Some(malformed_id.as_str())
            );
            assert_eq!(results[0].outcome, RecoveryOutcome::NeedsReview);
        }
        let recovered = results.last().unwrap();
        assert_eq!(recovered.operation_id.as_deref(), Some(operation.as_str()));
        let (outcome, revision, inode) = if moved {
            (RecoveryOutcome::Completed, target, target_id)
        } else {
            (RecoveryOutcome::AwaitingConfirmation, before, before_id)
        };
        assert_eq!(recovered.outcome, outcome);
        assert_eq!(
            repo.get_skill(&skill).await.unwrap().current_revision_id,
            Some(revision)
        );
        assert_eq!(fs::metadata(&live).unwrap().ino(), inode);
        let again = recover_interrupted_restores(&repo, root).await.unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(
            again[0].outcome,
            if moved {
                RecoveryOutcome::NeedsReview
            } else {
                RecoveryOutcome::AwaitingConfirmation
            }
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_restore_events")
                .fetch_one(database.pool())
                .await
                .unwrap(),
            i64::from(moved)
        );
    }
}

#[tokio::test]
async fn scan_preserves_pending_restore_and_uses_its_indexed_name_for_conflicts() {
    use crate::skill_hub::snapshots::restore_apply::execution::execute_skill_restore;
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, _, operation) = prepared_restore(root).await;
    let repo = SkillHubRepository::new(database.pool().clone());
    let service = SkillHubService::new(database.pool().clone());
    sqlx::query("CREATE TRIGGER stop_restore_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    let other = root.join("library/other");
    fs::create_dir(&other).unwrap();
    fs::write(
        other.join("SKILL.md"),
        b"---\nname: Review\ndescription: Unrelated skill\n---\nnew",
    )
    .unwrap();
    let report = service.scan_library().await.unwrap();
    assert_eq!(
        (
            report.updating_count,
            report.valid_count,
            report.conflict_count
        ),
        (1, 1, 0)
    );
    let held = repo.get_skill(&skill).await.unwrap();
    assert_eq!(held.current_revision_id.as_deref(), Some(before.as_str()));
    assert_eq!(held.name.as_deref(), Some("Updated Review"));
    let listed = service.list_skills().await.unwrap();
    assert!(
        listed
            .iter()
            .any(|item| item.folder == "other" && item.status.as_str() == "valid")
    );
    fs::rename(
        root.join("library/review"),
        root.join("library/held-target"),
    )
    .unwrap();
    let report = service.scan_library().await.unwrap();
    assert_eq!(
        (
            report.updating_count,
            report.missing_count,
            report.valid_count
        ),
        (1, 0, 1)
    );
    assert!(
        !service
            .list_skills()
            .await
            .unwrap()
            .iter()
            .any(|item| item.folder == "held-target")
    );
    let held = repo.get_skill(&skill).await.unwrap();
    assert_eq!(held.current_revision_id, Some(before));
    assert_eq!(held.status.as_str(), "valid");
}

#[tokio::test]
async fn restore_confirmation_retry_is_bound_to_skill_revision_and_preview() {
    use crate::skill_hub::snapshots::restore_apply::execution::{
        confirm_skill_restore, settle_skill_restore,
    };
    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, target, operation) = prepared_restore(root).await;
    let repo = SkillHubRepository::new(database.pool().clone());
    let plan = preview_skill_restore(&repo, root, &skill, &target)
        .await
        .unwrap();
    let pending = repo
        .get_skill(&skill)
        .await
        .unwrap()
        .pending_restore
        .unwrap();
    assert_eq!(pending.operation_id, operation);
    assert_eq!(pending.target_revision_id, target);
    assert!(!pending.rollback_requested);
    for (skill, revision, hash) in [
        ("different-skill", target.as_str(), plan.plan_hash.as_str()),
        (skill.as_str(), before.as_str(), plan.plan_hash.as_str()),
        (skill.as_str(), target.as_str(), "different-hash"),
    ] {
        assert_eq!(
            confirm_skill_restore(&repo, root, skill, revision, hash, &operation)
                .await
                .unwrap_err()
                .code(),
            "RESTORE_CONFLICT"
        );
    }
    assert!(
        settle_skill_restore(&repo, root, "different-skill", &operation, true)
            .await
            .is_err()
    );
    assert_eq!(
        repo.get_skill(&skill)
            .await
            .unwrap()
            .current_revision_id
            .as_deref(),
        Some(before.as_str())
    );
    for _ in 0..2 {
        confirm_skill_restore(&repo, root, &skill, &target, &plan.plan_hash, &operation)
            .await
            .unwrap();
    }
    let detail = repo.get_skill(&skill).await.unwrap();
    assert_eq!(detail.current_revision_id, Some(target));
    assert!(detail.pending_restore.is_none());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_restore_events")
            .fetch_one(database.pool())
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn restore_can_end_without_exchange_and_preserve_external_edits() {
    use crate::skill_hub::{
        import_recovery::RecoveryOutcome,
        snapshots::restore_apply::execution::{
            execute_skill_restore, recover_interrupted_restores, settle_skill_restore,
        },
    };
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let (database, skill, before, _, operation) = prepared_restore(root).await;
    let live = root.join("library/review");
    let private = root
        .join("skill_hub/restores")
        .join(&operation)
        .join("candidate");
    let original_inode = fs::metadata(&live).unwrap().ino();
    let candidate_inode = fs::metadata(&private).unwrap().ino();
    let candidate = fs::read(private.join("SKILL.md")).unwrap();
    let changed =
        b"---\nname: External update\ndescription: Edited after confirmation\n---\nexternal";
    fs::write(live.join("SKILL.md"), changed).unwrap();
    fs::write(live.join("new.txt"), b"keep external data").unwrap();
    fs::set_permissions(&live, fs::Permissions::from_mode(0o700)).unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    assert!(
        execute_skill_restore(&repo, root, &operation)
            .await
            .is_err()
    );
    let results = recover_interrupted_restores(&repo, root).await.unwrap();
    assert_eq!(results[0].outcome, RecoveryOutcome::NeedsReview);
    let service = SkillHubService::new(database.pool().clone());
    assert_eq!(service.scan_library().await.unwrap().updating_count, 1);

    sqlx::query("CREATE TRIGGER stop_cancel_event BEFORE INSERT ON sh_skill_restore_events BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        settle_skill_restore(&repo, root, &skill, &operation, true)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(
        repo.get_skill(&skill)
            .await
            .unwrap()
            .current_revision_id
            .as_deref(),
        Some(before.as_str())
    );
    drop(repo);
    drop(service);
    database.close().await;

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    sqlx::query("DROP TRIGGER stop_cancel_event")
        .execute(database.pool())
        .await
        .unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    let results = recover_interrupted_restores(&repo, root).await.unwrap();
    assert_eq!(results[0].outcome, RecoveryOutcome::Completed);
    settle_skill_restore(&repo, root, &skill, &operation, true)
        .await
        .unwrap();
    let after = repo.get_skill(&skill).await.unwrap();
    assert!(after.pending_restore.is_none());
    assert_eq!(after.current_revision_id.as_deref(), Some(before.as_str()));
    assert_eq!(fs::metadata(&live).unwrap().ino(), original_inode);
    assert_eq!(fs::metadata(&live).unwrap().mode() & 0o777, 0o700);
    assert_eq!(fs::read(live.join("SKILL.md")).unwrap(), changed);
    assert_eq!(
        fs::read(live.join("new.txt")).unwrap(),
        b"keep external data"
    );
    assert_eq!(fs::metadata(&private).unwrap().ino(), candidate_inode);
    assert_eq!(fs::read(private.join("SKILL.md")).unwrap(), candidate);
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT code FROM sh_skill_restore_events WHERE operation_id = ?"
        )
        .bind(&operation)
        .fetch_one(database.pool())
        .await
        .unwrap(),
        "SKILL_RESTORE_ROLLED_BACK"
    );
    let report = SkillHubService::new(database.pool().clone())
        .scan_library()
        .await
        .unwrap();
    assert_eq!((report.updating_count, report.changed_count), (0, 1));
    assert_eq!(
        repo.get_skill(&skill).await.unwrap().name.as_deref(),
        Some("External update")
    );
}
