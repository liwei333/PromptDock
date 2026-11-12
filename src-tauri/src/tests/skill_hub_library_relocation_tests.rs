use std::{
    fs,
    path::{Path, PathBuf},
};

use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{Settlement, SkillDetail},
        library_relocation::{confirm, pending, preview, recover, require_idle, settle},
        repositories::SkillHubRepository,
        services::SkillHubService,
        snapshots::{
            create_skill_snapshot, open_skill_snapshot,
            restore_apply::execution::confirm_skill_restore,
            restore_preview::preview_skill_restore,
        },
    },
};

async fn fixture(root: &Path) -> (Database, SkillHubRepository, SkillDetail, PathBuf, PathBuf) {
    let data = root.join("data");
    let original = root.join("old/library");
    let destination = root.join("new");
    fs::create_dir(&data).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::create_dir_all(original.join("review")).unwrap();
    fs::write(
        original.join("review/SKILL.md"),
        "---\nname: Review\ndescription: Review changes\n---\noriginal\n",
    )
    .unwrap();
    let database = Database::connect_path(data.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(original.to_str().unwrap().into())
        .await
        .unwrap();
    service.scan_library().await.unwrap();
    let id = service.list_skills().await.unwrap().remove(0).id;
    let detail = service.get_skill(&id).await.unwrap();
    let repo = SkillHubRepository::new(database.pool().clone());
    (database, repo, detail, original, destination)
}

#[tokio::test]
#[ignore = "creates and mounts an isolated APFS image using hdiutil"]
async fn cross_volume_relocation_preview_freezes_the_complete_tree() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let mut image =
        super::skill_hub_import_stage_tests::MountedStagingImage::with_filesystem("256m", "APFS");
    let temp = tempdir().unwrap();
    let host = temp.path().canonicalize().unwrap();
    let (db, repo, _, original, _) = fixture(&host).await;
    let control = host.join("data");
    let destination = image.mount.canonicalize().unwrap().join("destination");
    fs::create_dir(&destination).unwrap();
    assert_ne!(
        fs::metadata(&original).unwrap().dev(),
        fs::metadata(&destination).unwrap().dev()
    );
    eprintln!(
        "relocation preview {} -> {}",
        original.display(),
        destination.display()
    );
    fs::create_dir_all(original.join(".private/empty")).unwrap();
    let hidden = original.join(".private/receipt.json");
    fs::write(&hidden, b"hidden receipt").unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o600)).unwrap();

    let destination_path = destination.to_str().unwrap();
    let initial = preview(&repo, &control, destination_path)
        .await
        .expect("preview a complete cross-volume tree");
    let serialized = serde_json::to_value(&initial).unwrap();
    assert_eq!(serialized["crossVolume"]["fileCount"], 2);
    assert_eq!(serialized["crossVolume"]["directoryCount"], 3);
    let expected_bytes = fs::metadata(original.join("review/SKILL.md"))
        .unwrap()
        .len()
        + fs::metadata(&hidden).unwrap().len();
    assert_eq!(serialized["crossVolume"]["totalBytes"], expected_bytes);
    assert_eq!(
        preview(&repo, &control, destination_path)
            .await
            .unwrap()
            .plan_hash,
        initial.plan_hash
    );
    assert!(pending(&repo).await.unwrap().is_none());
    assert!(!destination.join("library").exists());

    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o700)).unwrap();
    let changed = preview(&repo, &control, destination_path).await.unwrap();
    assert_ne!(changed.plan_hash, initial.plan_hash);
    assert_eq!(
        confirm(&repo, &control, destination_path, &initial.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "BASE_STALE"
    );
    assert_eq!(
        confirm(&repo, &control, destination_path, &changed.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "LIBRARY_RELOCATION_CROSS_VOLUME"
    );
    assert!(pending(&repo).await.unwrap().is_none());
    assert!(original.is_dir());
    assert!(fs::read_dir(&destination).unwrap().next().is_none());
    assert_eq!(fs::read(&hidden).unwrap(), b"hidden receipt");

    let replacement = hidden.with_file_name("replacement");
    fs::write(&replacement, b"hidden receipt").unwrap();
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o700)).unwrap();
    fs::rename(replacement, &hidden).unwrap();
    let replaced = preview(&repo, &control, destination_path).await.unwrap();
    let changed_tree = serde_json::to_value(&changed).unwrap();
    let replaced_tree = serde_json::to_value(&replaced).unwrap();
    assert_eq!(
        changed_tree["crossVolume"]["contentSha256"],
        replaced_tree["crossVolume"]["contentSha256"]
    );
    assert_ne!(
        changed_tree["crossVolume"]["sourceSha256"],
        replaced_tree["crossVolume"]["sourceSha256"]
    );
    assert_ne!(changed.plan_hash, replaced.plan_hash);

    std::os::unix::fs::symlink(&control, original.join("outside-link")).unwrap();
    assert_eq!(
        preview(&repo, &control, destination_path)
            .await
            .unwrap_err()
            .code(),
        "LIBRARY_RELOCATION_UNSUPPORTED_ENTRY"
    );
    assert!(
        fs::symlink_metadata(original.join("outside-link"))
            .unwrap()
            .is_symlink()
    );
    assert!(fs::read_dir(&destination).unwrap().next().is_none());
    db.close().await;
    assert!(image.detach());
}

#[tokio::test]
async fn relocation_preserves_index_and_snapshot_through_rescan() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, skill, original, destination) = fixture(&root).await;
    let data = root.join("data");
    let before = repo.get_library().await.unwrap().unwrap();
    let revision = skill.current_revision_id.as_deref().unwrap();
    create_skill_snapshot(&repo, &data, &skill.id, revision)
        .await
        .unwrap();
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    assert!(pending(&repo).await.unwrap().is_none());
    assert!(original.is_dir());
    assert!(!destination.join("library").exists());
    confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
        .await
        .unwrap();

    let moved = repo.get_library().await.unwrap().unwrap();
    assert_eq!(moved.id, before.id);
    assert_eq!(moved.identity, before.identity);
    assert_eq!(
        moved.canonical_path,
        destination.join("library").to_str().unwrap()
    );
    assert_eq!(
        moved.last_successful_scan_at,
        before.last_successful_scan_at
    );
    assert!(!original.exists());
    assert!(pending(&repo).await.unwrap().is_none());
    let service = SkillHubService::new(database.pool().clone());
    service.scan_library().await.unwrap();
    assert_eq!(service.list_skills().await.unwrap().len(), 1);
    assert_eq!(
        service
            .get_skill(&skill.id)
            .await
            .unwrap()
            .current_revision_id
            .as_deref(),
        Some(revision)
    );
    open_skill_snapshot(&repo, &data, &skill.id, revision)
        .await
        .unwrap();
    let current_path = destination.join("library/review/SKILL.md");
    let original_bytes = fs::read(&current_path).unwrap();
    fs::write(
        &current_path,
        "---\nname: Review\ndescription: Review changes\n---\nnew content\n",
    )
    .unwrap();
    service.scan_library().await.unwrap();
    let current = repo.get_skill(&skill.id).await.unwrap();
    let current_revision = current.current_revision_id.as_deref().unwrap();
    assert_ne!(current_revision, revision);
    create_skill_snapshot(&repo, &data, &skill.id, current_revision)
        .await
        .unwrap();
    let restore = preview_skill_restore(&repo, &data, &skill.id, revision)
        .await
        .unwrap();
    confirm_skill_restore(
        &repo,
        &data,
        &skill.id,
        revision,
        &restore.plan_hash,
        &uuid::Uuid::new_v4().to_string(),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(current_path).unwrap(), original_bytes);
    assert_eq!(
        repo.get_skill(&skill.id)
            .await
            .unwrap()
            .current_revision_id
            .as_deref(),
        Some(revision)
    );
    assert!(!original.exists());
}

#[tokio::test]
async fn relocation_recovers_verified_rename_after_sql_failure_and_reopen() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, skill, original, destination) = fixture(&root).await;
    let data = root.join("data");
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER interrupt_relocation BEFORE UPDATE OF canonical_path ON sh_libraries BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert!(!original.exists());
    assert!(destination.join("library/review/SKILL.md").is_file());
    let operation = pending(&repo).await.unwrap().unwrap();
    assert_eq!(operation.plan.plan_hash, plan.plan_hash);
    assert_eq!(
        repo.get_library().await.unwrap().unwrap().canonical_path,
        original.to_str().unwrap()
    );
    sqlx::query("DROP TRIGGER interrupt_relocation")
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(
        require_idle(database.pool()).await.unwrap_err().code(),
        "LIBRARY_RELOCATION_PENDING"
    );
    database.close().await;
    fs::create_dir(&original).unwrap();
    fs::write(original.join("foreign"), b"leave this intact").unwrap();

    let reopened = Database::connect_path(data.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repo = SkillHubRepository::new(reopened.pool().clone());
    assert!(recover(&repo, &data).await.unwrap());
    assert!(!recover(&repo, &data).await.unwrap());
    assert_eq!(
        fs::read(original.join("foreign")).unwrap(),
        b"leave this intact"
    );
    assert!(pending(&repo).await.unwrap().is_none());
    assert_eq!(
        repo.get_library().await.unwrap().unwrap().canonical_path,
        destination.join("library").to_str().unwrap()
    );
    assert_eq!(
        repo.get_skill(&skill.id).await.unwrap().current_revision_id,
        skill.current_revision_id
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    let violations: i64 = sqlx::query_scalar("SELECT count(*) FROM pragma_foreign_key_check")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!((integrity.as_str(), violations), ("ok", 0));
}

#[tokio::test]
async fn relocation_rejects_occupied_or_replaced_destination_and_allows_cancelling_intent() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, _, original, destination) = fixture(&root).await;
    let data = root.join("data");
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    fs::create_dir(destination.join("library")).unwrap();
    fs::write(destination.join("library/keep"), "foreign").unwrap();
    assert_eq!(
        confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "LIBRARY_RELOCATION_CONFLICT"
    );
    assert!(original.is_dir());
    assert_eq!(
        fs::read_to_string(destination.join("library/keep")).unwrap(),
        "foreign"
    );
    assert!(pending(&repo).await.unwrap().is_none());

    fs::rename(&destination, root.join("foreign")).unwrap();
    fs::create_dir(&destination).unwrap();
    assert_eq!(
        confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "BASE_STALE"
    );
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    // Stop after the durable intent and before any filesystem work.
    sqlx::query("INSERT INTO sh_library_relocations (id, library_id, plan_json, plan_hash, state, created_at) VALUES ('test', ?, ?, ?, 'prepared', 1)")
        .bind(&plan.library_id).bind(serde_json::to_string(&plan).unwrap()).bind(&plan.plan_hash)
        .execute(database.pool()).await.unwrap();
    assert!(!recover(&repo, &data).await.unwrap());
    assert!(original.is_dir());
    fs::create_dir(destination.join("library")).unwrap();
    settle(&repo, &data, "test", Settlement::Cancel)
        .await
        .unwrap();
    assert!(pending(&repo).await.unwrap().is_none());
    assert!(destination.join("library").is_dir());
    assert!(original.is_dir());
}

#[tokio::test]
async fn relocation_preserves_a_previously_configured_nested_library() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, _, original, destination) = fixture(&root).await;
    let nested = original.join("separate");
    fs::create_dir(&nested).unwrap();
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(nested.to_str().unwrap().into())
        .await
        .unwrap();
    service
        .configure_library(original.to_str().unwrap().into())
        .await
        .unwrap();
    let result = preview(&repo, &root.join("data"), destination.to_str().unwrap()).await;
    assert_eq!(result.unwrap_err().code(), "LIBRARY_RELOCATION_BLOCKED");
    assert!(nested.is_dir());
    assert!(pending(&repo).await.unwrap().is_none());
    assert!(!destination.join("library").exists());
}

#[tokio::test]
async fn relocation_migration_preserves_existing_v12_index_and_checksums() {
    use sqlx::{
        migrate::Migrator,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };

    let temp = tempdir().unwrap();
    let migrations = temp.path().join("v12");
    fs::create_dir(&migrations).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_str().unwrap().starts_with("0013_") {
            continue;
        }
        fs::copy(entry.path(), migrations.join(name)).unwrap();
    }
    let path = temp.path().join("promptdock.sqlite3");
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    Migrator::new(migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let before: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(before.last().unwrap().0, 12);
    sqlx::query("INSERT INTO sh_libraries (id, display_path, canonical_path, identity, active, status, validated_at, created_at, updated_at)
        VALUES ('v12-library', '/tmp/v12-library', '/tmp/v12-library', 'v12-identity', 1, 'ready', 1, 1, 1)")
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO sh_skills (id, library_id, folder, status, error_code, error_message, first_seen_at, last_seen_at, updated_at)
        VALUES ('v12-skill', 'v12-library', 'review', 'invalid', 'invalid', 'invalid', 1, 1, 1)")
        .execute(&pool).await.unwrap();
    pool.close().await;
    let database = Database::connect_path(path).await.unwrap();
    let after: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(&after[..before.len()], &before);
    assert_eq!(after.last().unwrap().0, 13);
    let repo = SkillHubRepository::new(database.pool().clone());
    assert_eq!(repo.get_library().await.unwrap().unwrap().id, "v12-library");
    assert_eq!(repo.get_skill("v12-skill").await.unwrap().folder, "review");
    assert!(pending(&repo).await.unwrap().is_none());
}

#[tokio::test]
async fn relocation_keeps_live_migration_source_and_archive_recoverable() {
    use crate::skill_hub::migration_confirm::{
        archive::{archive_migration_source, restore_migration_source},
        confirm_central_migration,
    };

    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, _, original, destination) = fixture(&root).await;
    let data = root.join("data");
    let source = root.join("incoming/review");
    fs::create_dir_all(&source).unwrap();
    let bytes = fs::read(original.join("review/SKILL.md")).unwrap();
    fs::write(source.join("SKILL.md"), &bytes).unwrap();
    let service = SkillHubService::new(database.pool().clone());
    let path = source.to_str().unwrap();
    let migration = service
        .preview_local_migration(path.into(), &data)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    confirm_central_migration(
        &service,
        &repo,
        &data,
        &id,
        path,
        &migration.migration_hash,
        true,
    )
    .await
    .unwrap();
    let blocked = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), "LIBRARY_RELOCATION_BLOCKED");

    archive_migration_source(&repo, &id).await.unwrap();
    let archive = root
        .join("incoming")
        .join(format!(".promptdock-migrated-{id}"));
    let blocked = preview(&repo, &data, archive.to_str().unwrap())
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), "LIBRARY_RELOCATION_BLOCKED");
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
        .await
        .unwrap();
    restore_migration_source(&repo, &id).await.unwrap();
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), bytes);
    assert_eq!(
        fs::read(destination.join("library/review/SKILL.md")).unwrap(),
        bytes
    );
    assert!(!archive.exists());
}

#[tokio::test]
async fn relocation_rolls_back_a_moved_library_and_finishes_after_reopen() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (database, repo, skill, original, destination) = fixture(&root).await;
    let data = root.join("data");
    let plan = preview(&repo, &data, destination.to_str().unwrap())
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER stop_library_update BEFORE UPDATE OF canonical_path ON sh_libraries BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        confirm(&repo, &data, &plan.destination_parent, &plan.plan_hash)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert!(!original.exists());
    let operation = pending(&repo).await.unwrap().unwrap();
    sqlx::query("CREATE TRIGGER stop_relocation_cancel BEFORE UPDATE OF state ON sh_library_relocations WHEN NEW.state = 'cancelled' BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(database.pool()).await.unwrap();
    assert_eq!(
        settle(&repo, &data, &operation.id, Settlement::Cancel)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert!(original.join("review/SKILL.md").is_file());
    assert!(!destination.join("library").exists());
    fs::remove_dir(&destination).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::create_dir(destination.join("library")).unwrap();
    fs::write(destination.join("library/foreign"), b"keep").unwrap();
    sqlx::query("DROP TRIGGER stop_relocation_cancel")
        .execute(database.pool())
        .await
        .unwrap();
    database.close().await;
    let reopened = Database::connect_path(data.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repo = SkillHubRepository::new(reopened.pool().clone());
    assert!(recover(&repo, &data).await.unwrap());
    assert_eq!(
        fs::read(destination.join("library/foreign")).unwrap(),
        b"keep"
    );
    assert!(pending(&repo).await.unwrap().is_none());
    assert_eq!(
        repo.get_library().await.unwrap().unwrap().canonical_path,
        original.to_str().unwrap()
    );
    assert_eq!(
        repo.get_skill(&skill.id).await.unwrap().current_revision_id,
        skill.current_revision_id
    );
}
