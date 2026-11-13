use std::{fs, os::unix::fs::PermissionsExt};

use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::codex_registry::{list, register_selection},
};

#[tokio::test]
async fn codex_registry_deduplicates_by_identity_and_reads_back_after_reopen() {
    let temp = tempdir().unwrap();
    let database_path = temp.path().join("promptdock.sqlite3");
    let candidate = temp.path().join("candidate");
    fs::create_dir(&candidate).unwrap();
    let sample = candidate.join("SKILL.md");
    fs::write(&sample, "fixture content").unwrap();
    let database = Database::connect_path(&database_path).await.unwrap();
    let other_connection = Database::connect_path(&database_path).await.unwrap();
    let canonical = candidate.canonicalize().unwrap();

    let (first, second) = tokio::join!(
        register_selection(database.pool(), Some(candidate.clone())),
        register_selection(other_connection.pool(), Some(canonical.clone()))
    );
    let first = first.unwrap().unwrap();
    let second = second.unwrap().unwrap();
    assert_eq!(first.agent_id, second.agent_id);
    assert_eq!(first.root_identity, second.root_identity);
    assert_eq!(first.canonical_path, canonical.to_str().unwrap());
    assert_eq!(first.status, "candidate");
    assert_eq!(first.evidence, "directory_readable");
    assert_eq!(first.adapter_version, 1);
    let saved = list(database.pool()).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].agent_id, first.agent_id);
    let agents: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT detection_status, executable_path, version FROM sh_agents")
            .fetch_all(database.pool())
            .await
            .unwrap();
    assert_eq!(agents, vec![("unknown".into(), None, None)]);
    assert_eq!(fs::read_to_string(sample).unwrap(), "fixture content");
    assert_eq!(fs::read_dir(&candidate).unwrap().count(), 1);

    other_connection.close().await;
    database.close().await;
    // Readback should show the saved observation even if the directory is now absent.
    fs::rename(&candidate, temp.path().join("moved")).unwrap();
    let reopened = Database::connect_path(&database_path).await.unwrap();
    assert_eq!(list(reopened.pool()).await.unwrap(), saved);
}

#[tokio::test]
async fn codex_registry_cancel_and_rejected_paths_write_no_records() {
    let temp = tempdir().unwrap();
    let database = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let file = temp.path().join("file");
    fs::write(&file, "fixture").unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(temp.path(), &link).unwrap();
    assert!(
        register_selection(database.pool(), None)
            .await
            .unwrap()
            .is_none()
    );
    for (path, code) in [
        (file, "ROOT_UNVERIFIED"),
        (link, "SYMLINK_UNSUPPORTED"),
        (temp.path().join("missing"), "ENTRY_MISSING"),
    ] {
        let error = register_selection(database.pool(), Some(path))
            .await
            .unwrap_err();
        assert_eq!(error.code(), code);
    }
    if unsafe { libc::geteuid() } != 0 {
        let blocked = temp.path().join("unreadable");
        fs::create_dir(&blocked).unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = register_selection(database.pool(), Some(blocked.clone())).await;
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().code(), "PERMISSION_DENIED");
    }
    assert!(list(database.pool()).await.unwrap().is_empty());
    let agents: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_agents")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(agents, 0);
}

#[tokio::test]
async fn codex_workspace_associations_share_one_candidate_and_survive_reopen() {
    use crate::skill_hub::codex_registry::{associate, list_workspaces, register_workspace};

    let temp = tempdir().unwrap();
    let path = temp.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.unwrap();
    let pool = database.pool();
    let candidate = temp.path().join("candidate");
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    for dir in [&candidate, &first, &second] {
        fs::create_dir(dir).unwrap();
    }

    assert!(register_workspace(pool, None).await.unwrap().is_none());
    for invalid in [temp.path().join("missing"), path.clone()] {
        assert!(register_workspace(pool, Some(invalid)).await.is_err());
    }
    let blocked = temp.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    if unsafe { libc::geteuid() } != 0 {
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
        let result = register_workspace(pool, Some(blocked.clone())).await;
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().code(), "PERMISSION_DENIED");
    }
    assert_eq!(list_workspaces(pool).await.unwrap().len(), 1);

    let root = register_selection(pool, Some(candidate.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(root.workspace_id, "global");
    let first_workspace = register_workspace(pool, Some(first.clone()))
        .await
        .unwrap()
        .unwrap();
    let duplicate = register_workspace(pool, Some(first.canonicalize().unwrap()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(duplicate.id, first_workspace.id);
    let second_workspace = register_workspace(pool, Some(second.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first_workspace.identity, second_workspace.identity);
    assert_ne!(
        first_workspace.identity.as_deref(),
        Some(root.root_identity.as_str())
    );
    assert_eq!(
        first_workspace.canonical_path.as_deref(),
        first.canonicalize().unwrap().to_str()
    );
    assert_eq!(
        second_workspace.canonical_path.as_deref(),
        second.canonicalize().unwrap().to_str()
    );

    for (workspace_id, root_id) in [
        ("missing", root.id.as_str()),
        (&first_workspace.id, "missing"),
    ] {
        assert!(associate(pool, workspace_id, root_id).await.is_err());
    }
    for workspace in [&first_workspace, &first_workspace, &second_workspace] {
        associate(pool, &workspace.id, &root.id).await.unwrap();
    }
    assert_eq!(list_workspaces(pool).await.unwrap().len(), 3);
    let roots = list(pool).await.unwrap();
    assert_eq!(roots.len(), 3);
    for workspace_id in ["global", &first_workspace.id, &second_workspace.id] {
        let saved = roots
            .iter()
            .find(|item| item.workspace_id == workspace_id)
            .unwrap();
        assert_eq!(saved.id, root.id);
        assert_eq!(saved.agent_id, root.agent_id);
        assert_eq!(saved.root_identity, root.root_identity);
    }
    for table in ["sh_agents", "sh_agent_roots"] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }
    for dir in [candidate, first, second] {
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
    }
    let workspaces = list_workspaces(pool).await.unwrap();
    database.close().await;
    let reopened = Database::connect_path(&path).await.unwrap();
    assert_eq!(list_workspaces(reopened.pool()).await.unwrap(), workspaces);
    assert_eq!(list(reopened.pool()).await.unwrap(), roots);
}

#[tokio::test]
async fn migrates_0015_candidate_to_global_and_preserves_prompt_skill_and_checksums() {
    use sqlx::{SqlitePool, migrate::Migrator, sqlite::SqliteConnectOptions};

    let temp = tempdir().unwrap();
    let path = temp.path().join("promptdock.sqlite3");
    let legacy_migrations = temp.path().join("migrations");
    fs::create_dir(&legacy_migrations).unwrap();
    for entry in fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_str().unwrap().split('_').next().unwrap() <= "0015" {
            fs::copy(entry.path(), legacy_migrations.join(name)).unwrap();
        }
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    Migrator::new(legacy_migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("
        INSERT INTO categories (id, name, created_at, updated_at) VALUES ('cat', 'Existing', 1, 1);
        INSERT INTO prompts (id, title, body, category_id, created_at, updated_at)
          VALUES ('prompt', 'Existing prompt', 'Prompt body', 'cat', 1, 1);
        INSERT INTO sh_libraries (id, display_path, canonical_path, identity, active, status, validated_at, created_at, updated_at)
          VALUES ('library', '/library', '/library', '2:4', 1, 'ready', 1, 1, 1);
        INSERT INTO sh_skills (id, library_id, folder, name, status, first_seen_at, last_seen_at, updated_at)
          VALUES ('skill', 'library', 'skill', 'Existing Skill', 'valid', 1, 1, 1);
        INSERT INTO sh_agents (id, kind, platform, detection_status) VALUES ('agent', 'codex', 'macos', 'unknown');
        INSERT INTO sh_agent_roots VALUES ('root', 'agent', '/display', '/canonical', '2:6', 'manual', 'candidate', 'directory_readable', 1, 77);
    ").execute(&pool).await.unwrap();
    let checksums: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(checksums.len(), 15);
    pool.close().await;

    let upgraded = Database::connect_path(&path).await.unwrap();
    let pool = upgraded.pool();
    let roots = list(pool).await.unwrap();
    assert_eq!(roots.len(), 1);
    let root = &roots[0];
    assert_eq!(root.workspace_id, "global");
    assert_eq!(root.id, "root");
    assert_eq!(root.agent_id, "agent");
    assert_eq!(root.canonical_path, "/canonical");
    assert_eq!(root.root_identity, "2:6");
    assert_eq!(root.status, "candidate");
    assert_eq!(root.evidence, "directory_readable");
    assert_eq!(root.adapter_version, 1);
    assert_eq!(root.verified_at, 77);
    for (query, expected) in [
        (
            "SELECT display_path FROM sh_agent_roots WHERE id = 'root'",
            "/display",
        ),
        (
            "SELECT source FROM sh_agent_roots WHERE id = 'root'",
            "manual",
        ),
        (
            "SELECT body FROM prompts WHERE id = 'prompt'",
            "Prompt body",
        ),
        (
            "SELECT name FROM sh_skills WHERE id = 'skill'",
            "Existing Skill",
        ),
    ] {
        assert_eq!(
            sqlx::query_scalar::<_, String>(query)
                .fetch_one(pool)
                .await
                .unwrap(),
            expected
        );
    }
    let upgraded_checksums: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(upgraded_checksums.len(), 17);
    assert_eq!(&upgraded_checksums[..15], &checksums);
}

#[tokio::test]
async fn codex_installation_selection_records_latest_attempt_and_cancel_preserves_it() {
    use crate::skill_hub::codex_installation::{list_installations, verify_selection};

    let temp = tempdir().unwrap();
    let path = temp.path().join("promptdock.sqlite3");
    let database = Database::connect_path(&path).await.unwrap();
    let pool = database.pool();
    let root = register_selection(pool, Some(temp.path().to_path_buf()))
        .await
        .unwrap()
        .unwrap();
    assert!(list_installations(pool).await.unwrap().is_empty());

    let unsupported = temp.path().join("wrong.txt");
    fs::write(&unsupported, "not an app").unwrap();
    let first = verify_selection(pool, &root.agent_id, Some(unsupported))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.status, "unsupported");
    assert!(first.version.is_none());
    assert!(
        verify_selection(pool, &root.agent_id, None)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(list_installations(pool).await.unwrap(), vec![first]);

    let missing = temp.path().join("missing.app");
    let failed = verify_selection(pool, &root.agent_id, Some(missing.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.status, "failed");
    assert_eq!(failed.agent_id, root.agent_id);
    assert_eq!(failed.selected_path, missing.to_str().unwrap());
    assert!(failed.version.is_none());

    database.close().await;
    let reopened = Database::connect_path(&path).await.unwrap();
    assert_eq!(
        list_installations(reopened.pool()).await.unwrap(),
        vec![failed]
    );
    assert_eq!(list(reopened.pool()).await.unwrap(), vec![root]);
}

#[tokio::test]
async fn installation_migration_preserves_0016_shared_registration() {
    use crate::skill_hub::codex_installation::list_installations;
    use crate::skill_hub::codex_registry::{associate, list_workspaces, register_workspace};
    use sqlx::{SqlitePool, migrate::Migrator, sqlite::SqliteConnectOptions};

    let temp = tempdir().unwrap();
    let path = temp.path().join("promptdock.sqlite3");
    let legacy_migrations = temp.path().join("migrations");
    let candidate = temp.path().join("candidate");
    let project = temp.path().join("project");
    for dir in [&legacy_migrations, &candidate, &project] {
        fs::create_dir(dir).unwrap();
    }
    for entry in fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/migrations")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_str().unwrap().split('_').next().unwrap() <= "0016" {
            fs::copy(entry.path(), legacy_migrations.join(name)).unwrap();
        }
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    Migrator::new(legacy_migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    let root = register_selection(&pool, Some(candidate))
        .await
        .unwrap()
        .unwrap();
    let project = register_workspace(&pool, Some(project))
        .await
        .unwrap()
        .unwrap();
    associate(&pool, &project.id, &root.id).await.unwrap();
    let roots = list(&pool).await.unwrap();
    let workspaces = list_workspaces(&pool).await.unwrap();
    assert_eq!(roots.len(), 2);
    pool.close().await;

    let upgraded = Database::connect_path(&path).await.unwrap();
    assert_eq!(list(upgraded.pool()).await.unwrap(), roots);
    assert_eq!(list_workspaces(upgraded.pool()).await.unwrap(), workspaces);
    assert!(
        list_installations(upgraded.pool())
            .await
            .unwrap()
            .is_empty()
    );
}
