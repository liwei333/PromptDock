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
