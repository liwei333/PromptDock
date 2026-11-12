#![cfg(unix)]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier, Mutex},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{ImportOperation, ImportOperationState},
        import_backup::checkpoint_import_backed_up,
        import_plans::ImportPlanStore,
        import_prepare::prepare_import_operation,
        import_stage::checkpoint_import_staged,
        import_switch::{
            SwitchOptions, SwitchTestFault, checkpoint_import_switching,
            checkpoint_import_switching_with_options,
        },
        repositories::SkillHubRepository,
        services::SkillHubService,
    },
};

struct BackedUpFixture {
    database: Database,
    service: SkillHubService,
    repository: SkillHubRepository,
    operation: ImportOperation,
    source: PathBuf,
    library: PathBuf,
    control_root: PathBuf,
}

fn write_skill_named(root: &Path, folder: &str) {
    let source = root.join(folder);
    fs::create_dir_all(source.join("references")).expect("create Skill directories");
    fs::write(
        source.join("SKILL.md"),
        "---\nname: Staged Checkpoint\ndescription: Private candidate\n---\nsource body",
    )
    .expect("write SKILL.md");
    fs::write(source.join("references/info.txt"), "reference bytes").expect("write reference");
}

async fn backed_up_fixture(root: &Path) -> BackedUpFixture {
    backed_up_fixture_with_folder(root, "new-skill", "stage-idempotency-key").await
}

async fn backed_up_fixture_with_folder(
    root: &Path,
    folder: &str,
    idempotency_key: &str,
) -> BackedUpFixture {
    let library = root.join("library");
    let incoming = root.join("incoming");
    let control_root = root.join("control");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    fs::create_dir(&control_root).expect("control root");
    write_skill_named(&incoming, folder);
    let source = incoming.join(folder);

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure library");
    service.scan_library().await.expect("scan library");
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let plan = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .expect("preview import");
    let token = store.lock().expect("plan store").insert(plan).token;
    let prepared = prepare_import_operation(&store, &service, &repository, &token, idempotency_key)
        .await
        .expect("prepare operation")
        .operation;
    let backed = checkpoint_import_backed_up(&service, &repository, &control_root, &prepared.id)
        .await
        .expect("backed-up checkpoint");

    let operation = checkpoint_import_staged(&service, &repository, &control_root, &backed.id)
        .await
        .expect("staged");
    BackedUpFixture {
        database,
        service,
        repository,
        operation,
        source,
        library,
        control_root,
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

type TreeEntry = (String, Vec<u8>, (u64, u64), u32);
fn tree_manifest(root: &Path) -> Vec<TreeEntry> {
    fn walk(root: &Path, current: &Path, output: &mut Vec<TreeEntry>) {
        use std::os::unix::fs::PermissionsExt;
        let mut entries = fs::read_dir(current)
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let m = fs::symlink_metadata(&path).unwrap();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            let bytes = if m.is_file() {
                fs::read(&path).unwrap()
            } else {
                Vec::new()
            };
            output.push((name, bytes, identity(&path), m.permissions().mode()));
            if m.is_dir() && !m.file_type().is_symlink() {
                walk(root, &path, output);
            }
        }
    }
    let mut entries = Vec::new();
    walk(root, root, &mut entries);
    entries
}

fn staged_path(fixture: &BackedUpFixture) -> PathBuf {
    fixture.control_root.join(format!(
        "skill_hub/journals/{}/staged.json",
        fixture.operation.id
    ))
}

fn candidate_path(fixture: &BackedUpFixture, operation: &ImportOperation) -> PathBuf {
    fixture.control_root.join(
        operation.recovery_metadata["stagingPath"]
            .as_str()
            .expect("staging path"),
    )
}

#[cfg(unix)]
fn identity(path: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let m = fs::symlink_metadata(path).unwrap();
    (m.dev(), m.ino())
}

async fn switch(f: &BackedUpFixture) -> Result<ImportOperation, crate::domain::errors::AppError> {
    checkpoint_import_switching(&f.service, &f.repository, &f.control_root, &f.operation.id).await
}
fn switching_path(f: &BackedUpFixture) -> PathBuf {
    staged_path(f).with_file_name("switching.json")
}
async fn assert_state(f: &BackedUpFixture, state: ImportOperationState, count: usize) {
    let operation = f
        .repository
        .get_import_operation(&f.operation.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.state, state);
    let events = f
        .repository
        .list_import_operation_events(&f.operation.id)
        .await
        .unwrap();
    assert_eq!(events.len(), count);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.sequence, index as i64);
    }
    if count == 4 {
        assert_eq!(events[3].code, "IMPORT_SWITCHING");
    }
    let facts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)")
        .fetch_one(f.database.pool()).await.unwrap();
    assert_eq!(facts, (0, 0, 0));
}

#[tokio::test]
async fn durable_intent_preserves_inputs_retries_and_reopens_file_database() {
    for folder in ["new-skill", r"valid\folder"] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture_with_folder(dir.path(), folder, "private-key").await;
        let candidate = candidate_path(&f, &f.operation);
        assert_eq!(candidate.file_name().unwrap(), folder);
        let journal = staged_path(&f).with_file_name("journal.json");
        let paths = [&f.source, &f.library, &candidate];
        let before: Vec<_> = paths
            .iter()
            .map(|p| (tree_manifest(p), identity(p)))
            .collect();
        let artifacts = [&journal, &staged_path(&f)];
        let files: Vec<_> = artifacts
            .iter()
            .map(|p| (fs::read(p).unwrap(), identity(p)))
            .collect();
        for (label, path) in [
            ("source", &f.source),
            ("central", &f.library),
            ("candidate", &candidate),
        ] {
            let listing: Vec<_> = tree_manifest(path)
                .into_iter()
                .map(|(name, bytes, inode, mode)| (name, bytes.len(), sha256(&bytes), inode, mode))
                .collect();
            eprintln!("EVIDENCE before {label} tree={listing:?}");
        }
        for (label, path) in [("journal", &journal), ("staged", &staged_path(&f))] {
            eprintln!(
                "EVIDENCE before {label} bytes={} sha256={} inode={:?}",
                fs::read(path).unwrap().len(),
                sha256(&fs::read(path).unwrap()),
                identity(path)
            );
        }
        let result = switch(&f).await.unwrap();
        assert_eq!(result.state, ImportOperationState::Switching);
        assert_state(&f, ImportOperationState::Switching, 4).await;
        for (p, b) in paths.iter().zip(before) {
            assert_eq!((tree_manifest(p), identity(p)), b);
        }
        for (p, b) in artifacts.iter().zip(files) {
            assert_eq!((fs::read(p).unwrap(), identity(p)), b);
        }
        let path = switching_path(&f);
        let bytes = fs::read(&path).unwrap();
        let inode = identity(&path);
        let checkpoint: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            checkpoint["previous"]["sha256"],
            sha256(&fs::read(staged_path(&f)).unwrap())
        );
        assert_eq!(
            checkpoint["candidate"]["relativePath"],
            f.operation.recovery_metadata["stagingPath"]
        );
        assert_eq!(checkpoint["target"]["proposedFolder"], folder);
        assert_eq!(checkpoint["target"]["disposition"], "target_absent");
        assert_eq!(checkpoint["lastCompletedState"], "staged");
        assert_eq!(
            result.recovery_metadata["switchingCheckpointSha256"],
            sha256(&bytes)
        );
        let text = String::from_utf8(bytes.clone()).unwrap();
        for private in [
            f.control_root.to_str().unwrap(),
            f.source.to_str().unwrap(),
            "private-key",
            "source body",
        ] {
            assert!(!text.contains(private));
        }
        assert_eq!(switch(&f).await.unwrap(), result);
        // A SWITCHING read must tolerate a target that a later switch may have created.
        fs::create_dir(f.library.join(folder)).unwrap();
        assert_eq!(switch(&f).await.unwrap(), result);
        assert_eq!(
            (fs::read(&path).unwrap(), identity(&path)),
            (bytes.clone(), inode)
        );
        eprintln!(
            "EVIDENCE folder={folder:?} relative={} sha256={} inode={inode:?} bytes={} recovery={} events=0..3 facts=0/0/0 inputs=unchanged",
            result.recovery_metadata["switchingCheckpointPath"],
            sha256(&bytes),
            text,
            result.recovery_metadata
        );
        f.database.pool().close().await;
        let db = Database::connect_path(dir.path().join("promptdock.sqlite3"))
            .await
            .unwrap();
        let repo = SkillHubRepository::new(db.pool().clone());
        let svc = SkillHubService::new(db.pool().clone());
        assert_eq!(
            checkpoint_import_switching(&svc, &repo, &f.control_root, &f.operation.id)
                .await
                .unwrap(),
            result
        );
        let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(integrity, "ok");
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(db.pool())
                .await
                .unwrap()
                .is_empty()
        );
        eprintln!("EVIDENCE close/reopen integrity_check=ok foreign_key_check=0");
    }
}

#[tokio::test]
async fn targets_before_and_after_durable_publication_block_transition_and_retry_same_inode() {
    for after in [false, true] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        let target = f.library.join("new-skill");
        let create_target = target.clone();
        let hook: Box<dyn FnOnce() + Send> =
            Box::new(move || fs::create_dir(create_target).unwrap());
        let mut options = SwitchOptions::default();
        if after {
            options.after_durable = Some(hook);
        } else {
            fs::create_dir(&target).unwrap();
        }
        let error = checkpoint_import_switching_with_options(
            &f.service,
            &f.repository,
            &f.control_root,
            &f.operation.id,
            options,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), "BASE_STALE");
        assert_state(&f, ImportOperationState::Staged, 3).await;
        if after {
            let bytes = fs::read(switching_path(&f)).unwrap();
            let inode = identity(&switching_path(&f));
            fs::remove_dir(&target).unwrap();
            switch(&f).await.unwrap();
            assert_eq!(
                (
                    fs::read(switching_path(&f)).unwrap(),
                    identity(&switching_path(&f))
                ),
                (bytes, inode)
            );
        } else {
            assert!(!switching_path(&f).exists());
        }
    }
}

#[tokio::test]
async fn sequence_three_insert_failure_rolls_back_and_retry_preserves_artifact() {
    let dir = tempdir().unwrap();
    let f = backed_up_fixture(dir.path()).await;
    sqlx::query("CREATE TRIGGER fail_switch BEFORE INSERT ON sh_import_operation_events WHEN NEW.sequence = 3 BEGIN SELECT RAISE(FAIL, 'injected'); END").execute(f.database.pool()).await.unwrap();
    assert_eq!(switch(&f).await.unwrap_err().code(), "DATABASE_ERROR");
    assert_state(&f, ImportOperationState::Staged, 3).await;
    let bytes = fs::read(switching_path(&f)).unwrap();
    let inode = identity(&switching_path(&f));
    sqlx::query("DROP TRIGGER fail_switch")
        .execute(f.database.pool())
        .await
        .unwrap();
    switch(&f).await.unwrap();
    assert_state(&f, ImportOperationState::Switching, 4).await;
    assert_eq!(
        (
            fs::read(switching_path(&f)).unwrap(),
            identity(&switching_path(&f))
        ),
        (bytes, inode)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_staged_calls_converge_on_one_winner_and_event() {
    let dir = tempdir().unwrap();
    let f = backed_up_fixture(dir.path()).await;
    let barrier = Arc::new(Barrier::new(2));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let (s, r, c, id, b) = (
            f.service.clone(),
            f.repository.clone(),
            f.control_root.clone(),
            f.operation.id.clone(),
            barrier.clone(),
        );
        tasks.push(tokio::spawn(async move {
            checkpoint_import_switching_with_options(
                &s,
                &r,
                &c,
                &id,
                SwitchOptions {
                    publish_barrier: Some(b),
                    ..Default::default()
                },
            )
            .await
        }));
    }
    let a = tasks.remove(0).await.unwrap().unwrap();
    let b = tasks.remove(0).await.unwrap().unwrap();
    assert_eq!(a, b);
    assert_state(&f, ImportOperationState::Switching, 4).await;
    assert_eq!(
        fs::read_dir(switching_path(&f).parent().unwrap())
            .unwrap()
            .count(),
        3
    );
}

#[tokio::test]
async fn malformed_unknown_byte_different_and_symlink_winners_are_preserved() {
    for kind in ["malformed", "unknown", "different", "symlink"] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        // Obtain canonical bytes using the real coordinator with DB event failure.
        sqlx::query("CREATE TRIGGER fail_switch BEFORE INSERT ON sh_import_operation_events WHEN NEW.sequence = 3 BEGIN SELECT RAISE(FAIL, 'injected'); END").execute(f.database.pool()).await.unwrap();
        assert!(switch(&f).await.is_err());
        sqlx::query("DROP TRIGGER fail_switch")
            .execute(f.database.pool())
            .await
            .unwrap();
        let path = switching_path(&f);
        let canonical = fs::read(&path).unwrap();
        if kind == "symlink" {
            fs::remove_file(&path).unwrap();
            let outside = dir.path().join("outside");
            fs::write(&outside, &canonical).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
        } else {
            let bytes = match kind {
                "malformed" => b"{".to_vec(),
                "unknown" => {
                    let mut v: Value = serde_json::from_slice(&canonical).unwrap();
                    v["unknown"] = json!(true);
                    serde_json::to_vec(&v).unwrap()
                }
                _ => {
                    let mut b = canonical;
                    b.push(b' ');
                    b
                }
            };
            fs::write(&path, bytes).unwrap();
        }
        let inode = identity(&path);
        let bytes = fs::read(&path).unwrap();
        let link = fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink();
        assert_eq!(
            switch(&f).await.unwrap_err().code(),
            "IMPORT_SWITCHING_INVALID"
        );
        assert_state(&f, ImportOperationState::Staged, 3).await;
        assert_eq!(identity(&path), inode);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(
            fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink(),
            link
        );
    }
}

#[tokio::test]
async fn candidate_and_checkpoint_chain_tampering_fail_closed() {
    for kind in [
        "missing", "extra", "content", "exec", "path", "hash", "journal", "recovery",
    ] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        let candidate = candidate_path(&f, &f.operation);
        match kind {
            "missing" => fs::remove_file(candidate.join("SKILL.md")).unwrap(),
            "extra" => fs::write(candidate.join("extra"), "extra").unwrap(),
            "content" => fs::write(candidate.join("SKILL.md"), "changed").unwrap(),
            "exec" => {
                use std::os::unix::fs::PermissionsExt;
                let p = candidate.join("SKILL.md");
                let mut m = fs::metadata(&p).unwrap().permissions();
                m.set_mode(m.mode() ^ 0o100);
                fs::set_permissions(p, m).unwrap();
            }
            "recovery" => {
                sqlx::query(
                    "UPDATE sh_import_operations SET recovery_metadata_json = '{}' WHERE id = ?",
                )
                .bind(&f.operation.id)
                .execute(f.database.pool())
                .await
                .unwrap();
            }
            "journal" => fs::write(staged_path(&f).with_file_name("journal.json"), "{}").unwrap(),
            _ => {
                let p = staged_path(&f);
                let mut v: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
                if kind == "path" {
                    v["candidate"]["relativePath"] = json!("skill_hub/staging/../../escape");
                } else {
                    v["previous"]["sha256"] = json!("0".repeat(64));
                }
                fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
            }
        }
        assert_eq!(
            switch(&f).await.unwrap_err().code(),
            "IMPORT_SWITCHING_INVALID",
            "{kind}"
        );
        assert!(!switching_path(&f).exists());
        assert_state(&f, ImportOperationState::Staged, 3).await;
    }
}

#[tokio::test]
async fn write_sync_publish_and_readback_failures_do_not_advance_and_retry() {
    for fault in [
        SwitchTestFault::Write,
        SwitchTestFault::Sync,
        SwitchTestFault::Publish,
        SwitchTestFault::ReadBack,
    ] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        let err = checkpoint_import_switching_with_options(
            &f.service,
            &f.repository,
            &f.control_root,
            &f.operation.id,
            SwitchOptions {
                fault: Some(fault),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "IMPORT_SWITCHING_IO");
        assert_state(&f, ImportOperationState::Staged, 3).await;
        switch(&f).await.unwrap();
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn stale_library_and_invalid_operation_ids_are_rejected_without_publication() {
    let dir = tempdir().unwrap();
    let f = backed_up_fixture(dir.path()).await;
    for id in ["../escape".to_string(), f.operation.id.to_uppercase()] {
        assert_eq!(
            checkpoint_import_switching(&f.service, &f.repository, &f.control_root, &id)
                .await
                .unwrap_err()
                .code(),
            "IMPORT_SWITCHING_INVALID"
        );
    }
    fs::rename(&f.library, dir.path().join("old-library")).unwrap();
    fs::create_dir(&f.library).unwrap();
    assert_eq!(switch(&f).await.unwrap_err().code(), "BASE_STALE");
    assert!(!switching_path(&f).exists());
    assert_state(&f, ImportOperationState::Staged, 3).await;
}

#[tokio::test]
async fn durable_checkpoint_tampered_before_transaction_is_rejected() {
    let dir = tempdir().unwrap();
    let f = backed_up_fixture(dir.path()).await;
    let path = switching_path(&f);
    let hook_path = path.clone();
    let err = checkpoint_import_switching_with_options(
        &f.service,
        &f.repository,
        &f.control_root,
        &f.operation.id,
        SwitchOptions {
            after_durable: Some(Box::new(move || {
                fs::write(hook_path, b"hostile replacement").unwrap()
            })),
            ..Default::default()
        },
    )
    .await
    .expect_err("changed durable intent must not advance database");
    assert_eq!(err.code(), "IMPORT_SWITCHING_INVALID");
    assert_eq!(fs::read(path).unwrap(), b"hostile replacement");
    assert_state(&f, ImportOperationState::Staged, 3).await;
}

#[tokio::test]
async fn invalid_states_and_switching_recovery_are_rejected_without_side_effects() {
    for state in [
        "PREPARED",
        "BACKED_UP",
        "FS_VERIFIED",
        "DB_COMMITTED",
        "CLEANUP_DONE",
        "RECOVERY_REQUIRED",
    ] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        // Test hostile persisted state using the existing schema's valid values.
        let lower = state.to_lowercase();
        let recovery = (lower == "recovery_required").then_some("staged");
        let terminal = matches!(lower.as_str(), "cleanup_done" | "failed" | "cancelled");
        let failure =
            matches!(lower.as_str(), "recovery_required" | "failed").then_some("INJECTED");
        sqlx::query("UPDATE sh_import_operations SET state = ?, recovery_from_state = ?, finished_at = ?, error_code = ?, error_summary = ? WHERE id = ?")
            .bind(&lower).bind(recovery).bind(terminal.then_some(1_i64)).bind(failure).bind(failure).bind(&f.operation.id).execute(f.database.pool()).await.unwrap();
        let before = tree_manifest(&f.control_root);
        assert_eq!(
            switch(&f).await.unwrap_err().code(),
            "IMPORT_STATE_CONFLICT",
            "{state}"
        );
        assert_eq!(tree_manifest(&f.control_root), before);
        assert_eq!(
            f.repository
                .list_import_operation_events(&f.operation.id)
                .await
                .unwrap()
                .len(),
            3
        );
    }
    let dir = tempdir().unwrap();
    let f = backed_up_fixture(dir.path()).await;
    switch(&f).await.unwrap();
    for key in [
        "journalSha256",
        "stagedCheckpointSha256",
        "switchingCheckpointSha256",
        "stagingPath",
        "lastCompletedState",
        "unknown",
    ] {
        let current = f
            .repository
            .get_import_operation(&f.operation.id)
            .await
            .unwrap()
            .unwrap();
        let mut metadata = current.recovery_metadata.clone();
        metadata[key] = json!("tampered");
        sqlx::query("UPDATE sh_import_operations SET recovery_metadata_json = ? WHERE id = ?")
            .bind(metadata.to_string())
            .bind(&f.operation.id)
            .execute(f.database.pool())
            .await
            .unwrap();
        let before = tree_manifest(&f.control_root);
        assert_eq!(
            switch(&f).await.unwrap_err().code(),
            "IMPORT_SWITCHING_INVALID",
            "{key}"
        );
        assert_eq!(tree_manifest(&f.control_root), before);
        sqlx::query("UPDATE sh_import_operations SET recovery_metadata_json = ? WHERE id = ?")
            .bind(current.recovery_metadata.to_string())
            .bind(&f.operation.id)
            .execute(f.database.pool())
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn candidate_path_schema_rejects_all_escape_and_wrong_binding_forms() {
    for variant in 0..14 {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        let p = staged_path(&f);
        let mut checkpoint: Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        let canonical = checkpoint["candidate"]["relativePath"]
            .as_str()
            .unwrap()
            .to_string();
        let pieces: Vec<_> = canonical.split('/').collect();
        let path = match variant {
            0 => format!("/{canonical}"),
            1 => format!("{canonical}/"),
            2 => format!("{canonical}/extra"),
            3 => canonical.replace("/candidates/", "//candidates/"),
            4 => canonical.replace("/candidates/", "/../"),
            5 => canonical.replace("/candidates/", "/./"),
            6 => canonical.replace("skill_hub/", "other/"),
            7 => canonical.replace(&f.operation.id, &uuid::Uuid::new_v4().to_string()),
            8 => canonical.replace(pieces[4], "not-a-uuid"),
            9 => canonical.replace(pieces[4], &pieces[4].to_uppercase()),
            10 => canonical.replace("new-skill", "wrong-folder"),
            11 => canonical.replace("new-skill", "new/skill"),
            12 => pieces[..5].join("/"),
            _ => String::new(),
        };
        checkpoint["candidate"]["relativePath"] = json!(path);
        fs::write(&p, serde_json::to_vec(&checkpoint).unwrap()).unwrap();
        let before = tree_manifest(&f.control_root);
        assert_eq!(
            switch(&f).await.unwrap_err().code(),
            "IMPORT_SWITCHING_INVALID",
            "variant {variant}"
        );
        assert_eq!(tree_manifest(&f.control_root), before);
        assert_state(&f, ImportOperationState::Staged, 3).await;
    }
}

#[tokio::test]
async fn target_and_candidate_symlinks_and_post_durability_changes_fail_closed() {
    for case in [
        "target-link",
        "candidate-link",
        "candidate-after",
        "library-after",
        "library-selection",
    ] {
        let dir = tempdir().unwrap();
        let f = backed_up_fixture(dir.path()).await;
        let target = f.library.join("new-skill");
        let candidate = candidate_path(&f, &f.operation);
        let mut options = SwitchOptions::default();
        match case {
            "target-link" => {
                std::os::unix::fs::symlink(dir.path().join("missing"), target).unwrap()
            }
            "candidate-link" => {
                fs::remove_file(candidate.join("SKILL.md")).unwrap();
                std::os::unix::fs::symlink(f.source.join("SKILL.md"), candidate.join("SKILL.md"))
                    .unwrap();
            }
            "candidate-after" => {
                options.after_durable = Some(Box::new(move || {
                    fs::write(candidate.join("SKILL.md"), "changed").unwrap()
                }))
            }
            "library-after" => {
                let lib = f.library.clone();
                let old = dir.path().join("old");
                options.after_durable = Some(Box::new(move || {
                    fs::rename(&lib, old).unwrap();
                    fs::create_dir(lib).unwrap();
                }));
            }
            _ => {
                let other = dir.path().join("other");
                fs::create_dir(&other).unwrap();
                f.service
                    .configure_library(other.to_str().unwrap().to_string())
                    .await
                    .unwrap();
            }
        }
        let err = checkpoint_import_switching_with_options(
            &f.service,
            &f.repository,
            &f.control_root,
            &f.operation.id,
            options,
        )
        .await
        .unwrap_err();
        assert_eq!(
            err.code(),
            if case.starts_with("candidate") {
                "IMPORT_SWITCHING_INVALID"
            } else {
                "BASE_STALE"
            }
        );
        assert_state(&f, ImportOperationState::Staged, 3).await;
    }
}

#[tokio::test]
async fn frozen_source_or_central_baseline_changes_are_stale_before_and_after_durability() {
    for source in [false, true] {
        for after in [false, true] {
            let dir = tempdir().unwrap();
            let f = backed_up_fixture(dir.path()).await;
            let change_path = if source {
                f.source.join("SKILL.md")
            } else {
                f.library.join("new-unindexed-folder")
            };
            let action = move || {
                if source {
                    fs::write(change_path, "changed source body").unwrap();
                } else {
                    fs::create_dir(change_path).unwrap();
                }
            };
            let mut options = SwitchOptions::default();
            if after {
                options.after_durable = Some(Box::new(action));
            } else {
                action();
            }
            let result = checkpoint_import_switching_with_options(
                &f.service,
                &f.repository,
                &f.control_root,
                &f.operation.id,
                options,
            )
            .await;
            assert!(
                result.is_err(),
                "frozen baseline/source changed but state advanced (source={source}, after={after})"
            );
            assert_eq!(result.unwrap_err().code(), "BASE_STALE");
            assert_eq!(switching_path(&f).exists(), after);
            assert_state(&f, ImportOperationState::Staged, 3).await;
        }
    }
}

#[tokio::test]
async fn identical_candidate_replacement_cannot_be_adopted_for_switch() {
    let temp = tempdir().unwrap();
    let fixture = backed_up_fixture(temp.path()).await;
    let candidate = candidate_path(&fixture, &fixture.operation);
    let original = temp.path().join("original-payload");
    fs::rename(&candidate, &original).unwrap();
    let folder = candidate.file_name().unwrap().to_str().unwrap();
    write_skill_named(candidate.parent().unwrap(), folder);
    assert_ne!(identity(&original), identity(&candidate));
    let content = |path: &Path| {
        tree_manifest(path)
            .into_iter()
            .map(|(name, bytes, _, mode)| (name, bytes, mode))
            .collect::<Vec<_>>()
    };
    assert_eq!(content(&original), content(&candidate));

    assert_eq!(
        switch(&fixture).await.unwrap_err().code(),
        "IMPORT_SWITCHING_INVALID"
    );
    assert_state(&fixture, ImportOperationState::Staged, 3).await;
    assert!(!switching_path(&fixture).exists());
    assert!(candidate.is_dir());
    assert!(original.is_dir());
}
