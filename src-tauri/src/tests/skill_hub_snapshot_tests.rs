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
    let library = root.join("library");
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

async fn assert_snapshot_upgrade(version: u32) {
    use sqlx::{migrate::Migrator, sqlite::SqliteConnectOptions};
    let temp = tempdir().unwrap();
    let root = temp.path();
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
    let path = root.join("promptdock.sqlite3");
    let old = sqlx::SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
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
    let skill_id = index_in_pool(root, &old).await;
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
        (1..=8).collect::<Vec<_>>()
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
