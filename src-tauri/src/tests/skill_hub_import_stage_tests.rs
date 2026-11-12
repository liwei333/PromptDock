use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Barrier, Mutex, mpsc},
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
        import_stage::{
            StageTestFault, StageTestRaceRole, checkpoint_import_staged,
            checkpoint_import_staged_with_after_copy_hook,
            checkpoint_import_staged_with_before_publish_hook, checkpoint_import_staged_with_fault,
            checkpoint_import_staged_with_publish_barrier, checkpoint_import_staged_with_race_role,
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

fn write_skill(root: &Path) {
    write_skill_named(root, "new-skill");
}

async fn backed_up_fixture(root: &Path) -> BackedUpFixture {
    backed_up_fixture_with_folder(root, "new-skill", "stage-idempotency-key").await
}

async fn backed_up_fixture_with_folder(
    root: &Path,
    folder: &str,
    idempotency_key: &str,
) -> BackedUpFixture {
    backed_up_fixture_with_source(root, folder, idempotency_key, |_| {}).await
}

async fn backed_up_fixture_with_source(
    root: &Path,
    folder: &str,
    idempotency_key: &str,
    setup_source: impl FnOnce(&Path),
) -> BackedUpFixture {
    let library = root.join("library");
    let incoming = root.join("incoming");
    let control_root = root.join("control");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    fs::create_dir(&control_root).expect("control root");
    write_skill_named(&incoming, folder);
    let source = incoming.join(folder);
    setup_source(&source);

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
    let operation = checkpoint_import_backed_up(&service, &repository, &control_root, &prepared.id)
        .await
        .expect("backed-up checkpoint");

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

fn tree_manifest(root: &Path) -> Vec<(String, String, u64, bool)> {
    fn walk(root: &Path, current: &Path, output: &mut Vec<(String, String, u64, bool)>) {
        let mut entries = fs::read_dir(current)
            .expect("read tree")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect tree");
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).expect("tree metadata");
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                walk(root, &path, output);
            } else if metadata.is_file() {
                let bytes = fs::read(&path).expect("tree file bytes");
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = false;
                output.push((
                    path.strip_prefix(root)
                        .expect("relative tree path")
                        .to_string_lossy()
                        .replace('\\', "/"),
                    sha256(&bytes),
                    bytes.len() as u64,
                    executable,
                ));
            }
        }
    }

    let mut output = Vec::new();
    walk(root, root, &mut output);
    output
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

async fn assert_backed_up_with_two_events(fixture: &BackedUpFixture) {
    let operation = fixture
        .repository
        .get_import_operation(&fixture.operation.id)
        .await
        .expect("operation query")
        .expect("operation exists");
    assert_eq!(operation.state, ImportOperationState::BackedUp);
    assert_eq!(
        operation.recovery_metadata,
        fixture.operation.recovery_metadata
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].code, "IMPORT_PREPARED");
    assert_eq!(events[1].code, "IMPORT_BACKED_UP");
}

fn candidate_count(fixture: &BackedUpFixture) -> usize {
    fs::read_dir(fixture.control_root.join(format!(
        "skill_hub/staging/{}/candidates",
        fixture.operation.id
    )))
    .expect("candidate directory")
    .count()
}

#[cfg(unix)]
fn file_identity(path: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path).expect("file identity metadata");
    (metadata.dev(), metadata.ino())
}

#[tokio::test]
async fn backed_up_new_import_copies_verified_candidate_and_transitions_to_staged() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let journal_path = fixture.control_root.join(format!(
        "skill_hub/journals/{}/journal.json",
        fixture.operation.id
    ));
    let journal_before = fs::read(&journal_path).expect("journal bytes");
    #[cfg(unix)]
    let journal_identity_before = file_identity(&journal_path);
    let source_before = tree_manifest(&fixture.source);
    let library_before = tree_manifest(&fixture.library);

    let staged = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("staged checkpoint");

    assert_eq!(staged.state, ImportOperationState::Staged);
    assert_eq!(
        fs::read(&journal_path).expect("journal after"),
        journal_before
    );
    #[cfg(unix)]
    assert_eq!(file_identity(&journal_path), journal_identity_before);
    let staged_relative = staged.recovery_metadata["stagedCheckpointPath"]
        .as_str()
        .expect("staged checkpoint path");
    let staged_bytes = fs::read(fixture.control_root.join(staged_relative)).expect("staged bytes");
    assert_eq!(
        staged.recovery_metadata["stagedCheckpointSha256"],
        sha256(&staged_bytes)
    );
    let checkpoint: Value = serde_json::from_slice(&staged_bytes).expect("staged JSON");
    assert_eq!(checkpoint["lastCompletedState"], "staged");
    assert_eq!(checkpoint["operationId"], fixture.operation.id);
    assert_eq!(checkpoint["schemaVersion"], 1);
    assert_eq!(checkpoint["checkpointVersion"], 2);
    assert_eq!(checkpoint["kind"], "import");
    assert_eq!(
        checkpoint["previous"]["path"],
        format!("skill_hub/journals/{}/journal.json", fixture.operation.id)
    );
    assert_eq!(checkpoint["previous"]["sha256"], sha256(&journal_before));
    assert_eq!(
        checkpoint["candidate"]["manifestHash"],
        fixture.operation.binding.source_manifest_hash
    );
    assert_eq!(
        checkpoint["candidate"]["fileCount"],
        fixture.operation.binding.source_manifest["fileCount"]
    );
    assert_eq!(
        checkpoint["candidate"]["totalBytes"],
        fixture.operation.binding.source_manifest["totalBytes"]
    );
    assert_eq!(
        checkpoint["candidate"]["files"],
        fixture.operation.binding.source_manifest["files"]
    );
    let candidate = checkpoint["candidate"]["relativePath"]
        .as_str()
        .expect("candidate path");
    let journal_relative = format!("skill_hub/journals/{}/journal.json", fixture.operation.id);
    assert_eq!(
        staged.recovery_metadata,
        json!({
            "schemaVersion": 1,
            "lastCompletedState": "staged",
            "backupDisposition": "target_absent",
            "journalVersion": 1,
            "journalPath": journal_relative,
            "journalSha256": sha256(&journal_before),
            "stagedCheckpointVersion": 2,
            "stagedCheckpointPath": staged_relative,
            "stagedCheckpointSha256": sha256(&staged_bytes),
            "stagingPath": candidate,
            "stagingManifestHash": fixture.operation.binding.source_manifest_hash,
        })
    );
    assert_eq!(
        tree_manifest(&fixture.control_root.join(candidate)),
        source_before
    );
    assert!(!fixture.library.join("new-skill").exists());
    assert_eq!(tree_manifest(&fixture.source), source_before);
    assert_eq!(tree_manifest(&fixture.library), library_before);
    assert!(!fixture.control_root.join("skill_hub/backups").exists());
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[0].from_state, None);
    assert_eq!(events[0].to_state, ImportOperationState::Prepared);
    assert_eq!(events[1].sequence, 1);
    assert_eq!(events[1].from_state, Some(ImportOperationState::Prepared));
    assert_eq!(events[1].to_state, ImportOperationState::BackedUp);
    assert_eq!(events[2].sequence, 2);
    assert_eq!(events[2].from_state, Some(ImportOperationState::BackedUp));
    assert_eq!(events[2].to_state, ImportOperationState::Staged);
    assert_eq!(events[2].code, "IMPORT_STAGED");
    let skill_facts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)",
    )
    .fetch_one(fixture.database.pool())
    .await
    .expect("Skill facts");
    assert_eq!(skill_facts, (0, 0, 0));
    let checkpoint_text = String::from_utf8(staged_bytes).expect("checkpoint UTF-8");
    assert!(!checkpoint_text.contains("source body"));
    assert!(!checkpoint_text.contains("stage-idempotency-key"));
    assert!(!checkpoint_text.contains("displayPath"));
    assert!(!checkpoint_text.contains(&fixture.control_root.to_string_lossy().into_owned()));
}

#[cfg(unix)]
#[tokio::test]
async fn verifier_macos_backslash_source_folder_reaches_staged() {
    let directory = tempdir().expect("temporary directory");
    let folder = "valid\\folder";
    let fixture =
        backed_up_fixture_with_folder(directory.path(), folder, "stage-backslash-folder-key").await;
    assert_eq!(fixture.operation.binding.source_manifest["folder"], folder);

    let source_before = tree_manifest(&fixture.source);
    let library_before = tree_manifest(&fixture.library);
    let journal_path = fixture.control_root.join(format!(
        "skill_hub/journals/{}/journal.json",
        fixture.operation.id
    ));
    let journal_before = fs::read(&journal_path).expect("journal bytes before stage");
    let journal_identity_before = file_identity(&journal_path);

    let staged = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("macOS opaque backslash folder reaches staged");

    assert_eq!(staged.state, ImportOperationState::Staged);
    let candidate_relative = staged.recovery_metadata["stagingPath"]
        .as_str()
        .expect("staging path");
    let candidate_parts = candidate_relative.split('/').collect::<Vec<_>>();
    assert_eq!(candidate_parts.len(), 6);
    assert_eq!(candidate_parts[0], "skill_hub");
    assert_eq!(candidate_parts[1], "staging");
    assert_eq!(candidate_parts[2], fixture.operation.id);
    assert_eq!(candidate_parts[3], "candidates");
    assert_eq!(
        uuid::Uuid::parse_str(candidate_parts[4])
            .expect("candidate UUID")
            .to_string(),
        candidate_parts[4]
    );
    assert_eq!(candidate_parts[5], folder);
    assert_eq!(
        candidate_relative,
        format!(
            "skill_hub/staging/{}/candidates/{}/{folder}",
            fixture.operation.id, candidate_parts[4]
        )
    );
    let candidate = fixture.control_root.join(candidate_relative);
    assert_eq!(
        candidate.file_name().expect("candidate folder"),
        std::ffi::OsStr::new(folder)
    );
    assert_eq!(tree_manifest(&candidate), source_before);
    assert_eq!(tree_manifest(&fixture.source), source_before);
    assert_eq!(tree_manifest(&fixture.library), library_before);
    assert!(!fixture.library.join(folder).exists());
    assert!(!fixture.control_root.join("skill_hub/backups").exists());
    assert_eq!(
        fs::read(&journal_path).expect("journal after stage"),
        journal_before
    );
    assert_eq!(file_identity(&journal_path), journal_identity_before);

    let checkpoint_path = staged_path(&fixture);
    let checkpoint_before = fs::read(&checkpoint_path).expect("staged checkpoint bytes");
    let checkpoint_identity_before = file_identity(&checkpoint_path);
    let candidate_identity_before = file_identity(&candidate);
    let checkpoint: Value =
        serde_json::from_slice(&checkpoint_before).expect("staged checkpoint JSON");
    assert_eq!(checkpoint["candidate"]["relativePath"], candidate_relative);
    assert_eq!(
        checkpoint["candidate"]["manifestHash"],
        fixture.operation.binding.source_manifest_hash
    );
    assert_eq!(
        checkpoint["candidate"]["fileCount"],
        fixture.operation.binding.source_manifest["fileCount"]
    );
    assert_eq!(
        checkpoint["candidate"]["totalBytes"],
        fixture.operation.binding.source_manifest["totalBytes"]
    );
    assert_eq!(
        checkpoint["candidate"]["files"],
        fixture.operation.binding.source_manifest["files"]
    );
    assert_eq!(staged.recovery_metadata["stagingPath"], candidate_relative);
    assert_eq!(
        staged.recovery_metadata["stagingManifestHash"],
        fixture.operation.binding.source_manifest_hash
    );

    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].sequence, 2);
    assert_eq!(events[2].code, "IMPORT_STAGED");
    let skill_facts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)",
    )
    .fetch_one(fixture.database.pool())
    .await
    .expect("Skill facts");
    assert_eq!(skill_facts, (0, 0, 0));

    let retried = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("staged retry");
    assert_eq!(retried, staged);
    assert_eq!(
        fs::read(&checkpoint_path).expect("checkpoint after retry"),
        checkpoint_before
    );
    assert_eq!(file_identity(&checkpoint_path), checkpoint_identity_before);
    assert_eq!(file_identity(&candidate), candidate_identity_before);
    assert_eq!(candidate_count(&fixture), 1);
    assert_eq!(
        fixture
            .repository
            .list_import_operation_events(&fixture.operation.id)
            .await
            .expect("events after retry")
            .len(),
        3
    );
}

#[tokio::test]
async fn staged_retry_reuses_candidate_checkpoint_and_single_sequence_two_event() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let first = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("first staged checkpoint");
    let checkpoint_before = fs::read(staged_path(&fixture)).expect("checkpoint before retry");
    #[cfg(unix)]
    let checkpoint_identity_before = file_identity(&staged_path(&fixture));
    let candidate_before = first.recovery_metadata["stagingPath"].clone();

    let retried = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("staged retry");

    assert_eq!(retried, first);
    assert_eq!(retried.recovery_metadata["stagingPath"], candidate_before);
    assert_eq!(
        fs::read(staged_path(&fixture)).expect("checkpoint after retry"),
        checkpoint_before
    );
    #[cfg(unix)]
    assert_eq!(
        file_identity(&staged_path(&fixture)),
        checkpoint_identity_before
    );
    assert_eq!(candidate_count(&fixture), 1);
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].sequence, 2);
    assert_eq!(events[2].code, "IMPORT_STAGED");
}

#[tokio::test]
async fn failed_staged_event_transaction_retains_checkpoint_and_reuses_candidate_on_retry() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    sqlx::query(
        "CREATE TRIGGER fail_import_staged BEFORE INSERT ON sh_import_operation_events WHEN NEW.code = 'IMPORT_STAGED' BEGIN SELECT RAISE(FAIL, 'injected staged event failure'); END",
    )
    .execute(fixture.database.pool())
    .await
    .expect("create failure trigger");

    let error = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect_err("event transaction fails");
    assert_eq!(error.code(), "DATABASE_ERROR");
    assert_backed_up_with_two_events(&fixture).await;
    let checkpoint_before = fs::read(staged_path(&fixture)).expect("retained checkpoint");
    let checkpoint: Value =
        serde_json::from_slice(&checkpoint_before).expect("retained checkpoint JSON");
    let candidate_before = checkpoint["candidate"]["relativePath"]
        .as_str()
        .expect("candidate path")
        .to_string();
    assert_eq!(candidate_count(&fixture), 1);

    sqlx::query("DROP TRIGGER fail_import_staged")
        .execute(fixture.database.pool())
        .await
        .expect("drop failure trigger");
    let retried = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("retry retained checkpoint");

    assert_eq!(retried.state, ImportOperationState::Staged);
    assert_eq!(retried.recovery_metadata["stagingPath"], candidate_before);
    assert_eq!(
        fs::read(staged_path(&fixture)).expect("checkpoint after retry"),
        checkpoint_before
    );
    assert_eq!(candidate_count(&fixture), 1);
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].code, "IMPORT_STAGED");
}

#[tokio::test]
async fn malformed_and_symlink_staged_winners_are_preserved_and_never_advance_database() {
    let directory = tempdir().expect("temporary directory");

    let malformed_root = directory.path().join("malformed");
    fs::create_dir(&malformed_root).expect("malformed root");
    let malformed = backed_up_fixture(&malformed_root).await;
    let malformed_path = staged_path(&malformed);
    fs::write(&malformed_path, b"{malformed").expect("write malformed winner");
    let malformed_before = fs::read(&malformed_path).expect("malformed bytes");
    let error = checkpoint_import_staged(
        &malformed.service,
        &malformed.repository,
        &malformed.control_root,
        &malformed.operation.id,
    )
    .await
    .expect_err("malformed winner rejected");
    assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
    assert_eq!(
        fs::read(&malformed_path).expect("winner bytes"),
        malformed_before
    );
    assert!(!malformed.control_root.join("skill_hub/staging").exists());
    assert_backed_up_with_two_events(&malformed).await;

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let symlink_root = directory.path().join("symlink");
        fs::create_dir(&symlink_root).expect("symlink root");
        let linked = backed_up_fixture(&symlink_root).await;
        let sentinel = symlink_root.join("outside-sentinel.json");
        fs::write(&sentinel, b"outside sentinel").expect("outside sentinel");
        symlink(&sentinel, staged_path(&linked)).expect("staged symlink");
        let error = checkpoint_import_staged(
            &linked.service,
            &linked.repository,
            &linked.control_root,
            &linked.operation.id,
        )
        .await
        .expect_err("symlink winner rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
        assert_eq!(
            fs::read(&sentinel).expect("outside sentinel"),
            b"outside sentinel"
        );
        assert!(
            fs::symlink_metadata(staged_path(&linked))
                .expect("staged metadata")
                .file_type()
                .is_symlink()
        );
        assert_backed_up_with_two_events(&linked).await;
    }
}

#[tokio::test]
async fn staged_retry_rejects_missing_extra_changed_and_executable_candidate_files() {
    let directory = tempdir().expect("temporary directory");
    for case in ["missing", "extra", "changed"] {
        let root = directory.path().join(case);
        fs::create_dir(&root).expect("case root");
        let fixture = backed_up_fixture(&root).await;
        let staged = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect("initial staged checkpoint");
        let candidate = candidate_path(&fixture, &staged);
        match case {
            "missing" => fs::remove_file(candidate.join("references/info.txt"))
                .expect("remove candidate file"),
            "extra" => {
                fs::write(candidate.join("extra.txt"), "extra").expect("write extra candidate file")
            }
            "changed" => fs::write(candidate.join("references/info.txt"), "changed")
                .expect("change candidate file"),
            _ => unreachable!(),
        }
        let error = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("candidate mismatch rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID", "case {case}");
        let events = fixture
            .repository
            .list_import_operation_events(&fixture.operation.id)
            .await
            .expect("events");
        assert_eq!(events.len(), 3);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let root = directory.path().join("executable");
        fs::create_dir(&root).expect("executable root");
        let fixture = backed_up_fixture(&root).await;
        let staged = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect("initial staged checkpoint");
        let file = candidate_path(&fixture, &staged).join("references/info.txt");
        let mut permissions = fs::metadata(&file)
            .expect("candidate metadata")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&file, permissions).expect("change executable bit");
        let error = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("candidate executable mismatch rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
    }
}

#[tokio::test]
async fn staging_parent_symlinks_never_write_outside_control_root() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let directory = tempdir().expect("temporary directory");
        for case in ["staging", "operation", "candidates"] {
            let root = directory.path().join(case);
            fs::create_dir(&root).expect("case root");
            let fixture = backed_up_fixture(&root).await;
            let outside = root.join("outside");
            fs::create_dir(&outside).expect("outside directory");
            let skill_hub = fixture.control_root.join("skill_hub");
            match case {
                "staging" => symlink(&outside, skill_hub.join("staging")).expect("staging symlink"),
                "operation" => {
                    fs::create_dir(skill_hub.join("staging")).expect("staging directory");
                    symlink(
                        &outside,
                        skill_hub.join("staging").join(&fixture.operation.id),
                    )
                    .expect("operation symlink");
                }
                "candidates" => {
                    let operation = skill_hub.join("staging").join(&fixture.operation.id);
                    fs::create_dir_all(&operation).expect("operation directory");
                    symlink(&outside, operation.join("candidates")).expect("candidates symlink");
                }
                _ => unreachable!(),
            }
            let error = checkpoint_import_staged(
                &fixture.service,
                &fixture.repository,
                &fixture.control_root,
                &fixture.operation.id,
            )
            .await
            .expect_err("parent symlink rejected");
            assert_eq!(error.code(), "IMPORT_STAGING_INVALID", "case {case}");
            assert_eq!(fs::read_dir(&outside).expect("outside listing").count(), 0);
            assert_backed_up_with_two_events(&fixture).await;
        }
    }
}

#[tokio::test]
async fn staged_checkpoint_and_database_survive_close_reopen_with_integrity() {
    let directory = tempdir().expect("temporary directory");
    let database_path = directory.path().join("promptdock.sqlite3");
    let fixture = backed_up_fixture(directory.path()).await;
    let operation_id = fixture.operation.id.clone();
    let control_root = fixture.control_root.clone();
    let staged = checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &operation_id,
    )
    .await
    .expect("staged checkpoint");
    let checkpoint_before = fs::read(staged_path(&fixture)).expect("checkpoint before close");
    let candidate_relative = staged.recovery_metadata["stagingPath"]
        .as_str()
        .expect("candidate relative path")
        .to_string();
    drop(fixture);

    let reopened = Database::connect_path(&database_path)
        .await
        .expect("reopen database");
    let repository = SkillHubRepository::new(reopened.pool().clone());
    let service = SkillHubService::new(reopened.pool().clone());
    let retried = checkpoint_import_staged(&service, &repository, &control_root, &operation_id)
        .await
        .expect("reopened staged retry");
    assert_eq!(retried.state, ImportOperationState::Staged);
    assert_eq!(retried.recovery_metadata["stagingPath"], candidate_relative);
    assert_eq!(
        fs::read(control_root.join(format!("skill_hub/journals/{operation_id}/staged.json")))
            .expect("checkpoint after reopen"),
        checkpoint_before
    );
    assert!(control_root.join(candidate_relative).is_dir());
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(reopened.pool())
        .await
        .expect("integrity check");
    assert_eq!(integrity, "ok");
    let foreign_key_violations: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pragma_foreign_key_check")
            .fetch_one(reopened.pool())
            .await
            .expect("foreign key check");
    assert_eq!(foreign_key_violations, 0);
}

#[tokio::test]
async fn source_change_after_a_copied_file_fails_closed_and_cleans_only_owned_candidate() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let source_entry = fixture.source.join("SKILL.md");
    let error = checkpoint_import_staged_with_after_copy_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move || {
            fs::write(
                source_entry,
                "---\nname: Staged Checkpoint\ndescription: Private candidate\n---\nchanged during copy",
            )
            .expect("mutate copied source file");
        },
    )
    .await
    .expect_err("source race rejected");

    assert_eq!(error.code(), "BASE_STALE");
    assert!(!staged_path(&fixture).exists());
    let candidates = fixture.control_root.join(format!(
        "skill_hub/staging/{}/candidates",
        fixture.operation.id
    ));
    assert_eq!(
        fs::read_dir(candidates).expect("candidate parent").count(),
        0
    );
    assert_backed_up_with_two_events(&fixture).await;

    let identity_root = directory.path().join("identity");
    fs::create_dir(&identity_root).expect("identity root");
    let identity = backed_up_fixture(&identity_root).await;
    let source = identity.source.clone();
    let moved = identity.source.with_extension("old");
    let incoming = identity
        .source
        .parent()
        .expect("source parent")
        .to_path_buf();
    let error = checkpoint_import_staged_with_after_copy_hook(
        &identity.service,
        &identity.repository,
        &identity.control_root,
        &identity.operation.id,
        move || {
            fs::rename(&source, moved).expect("move source during copy");
            write_skill(&incoming);
        },
    )
    .await
    .expect_err("source identity race rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert_eq!(
        fs::read_dir(identity.control_root.join(format!(
            "skill_hub/staging/{}/candidates",
            identity.operation.id
        )))
        .expect("candidate parent")
        .count(),
        0
    );
    assert_backed_up_with_two_events(&identity).await;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let executable_root = directory.path().join("executable-race");
        fs::create_dir(&executable_root).expect("executable race root");
        let executable = backed_up_fixture(&executable_root).await;
        let source_entry = executable.source.join("SKILL.md");
        let error = checkpoint_import_staged_with_after_copy_hook(
            &executable.service,
            &executable.repository,
            &executable.control_root,
            &executable.operation.id,
            move || {
                let mut permissions = fs::metadata(&source_entry)
                    .expect("source metadata")
                    .permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&source_entry, permissions).expect("change executable bit");
            },
        )
        .await
        .expect_err("source executable race rejected");
        assert_eq!(error.code(), "BASE_STALE");
        assert_eq!(
            fs::read_dir(executable.control_root.join(format!(
                "skill_hub/staging/{}/candidates",
                executable.operation.id
            )))
            .expect("candidate parent")
            .count(),
            0
        );
        assert_backed_up_with_two_events(&executable).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_backed_up_calls_converge_on_one_winner_candidate_and_event() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let barrier = Arc::new(Barrier::new(2));
    let first = checkpoint_import_staged_with_publish_barrier(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        Arc::clone(&barrier),
    );
    let second = checkpoint_import_staged_with_publish_barrier(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        barrier,
    );
    let (first, second) = tokio::join!(first, second);
    let first = first.expect("first concurrent stage");
    let second = second.expect("second concurrent stage");

    assert_eq!(first.state, ImportOperationState::Staged);
    assert_eq!(second.state, ImportOperationState::Staged);
    assert_eq!(
        first.recovery_metadata["stagingPath"],
        second.recovery_metadata["stagingPath"]
    );
    assert_eq!(candidate_count(&fixture), 1);
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].code, "IMPORT_STAGED");
}

#[tokio::test]
async fn copy_sync_and_checkpoint_faults_never_advance_database_and_retry_safely() {
    let directory = tempdir().expect("temporary directory");
    for fault in [
        StageTestFault::CandidateSetup,
        StageTestFault::CopyWrite,
        StageTestFault::FileSync,
        StageTestFault::CheckpointWrite,
        StageTestFault::CheckpointPublish,
        StageTestFault::CheckpointReadBack,
    ] {
        let root = directory.path().join(format!("{fault:?}"));
        fs::create_dir(&root).expect("fault root");
        let fixture = backed_up_fixture(&root).await;
        let error = checkpoint_import_staged_with_fault(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
            fault,
        )
        .await
        .expect_err("injected stage fault");
        assert_eq!(error.code(), "IMPORT_STAGING_IO", "fault {fault:?}");
        assert_backed_up_with_two_events(&fixture).await;

        let retried = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect("retry after injected fault");
        assert_eq!(retried.state, ImportOperationState::Staged);
        assert_eq!(candidate_count(&fixture), 1);
        let events = fixture
            .repository
            .list_import_operation_events(&fixture.operation.id)
            .await
            .expect("events");
        assert_eq!(events.len(), 3);
        assert_eq!(events[2].code, "IMPORT_STAGED");
    }
}

#[cfg(target_os = "macos")]
pub(super) struct MountedStagingImage {
    backing: Option<tempfile::TempDir>,
    pub(super) mount: PathBuf,
}

#[cfg(target_os = "macos")]
impl MountedStagingImage {
    fn create() -> Self {
        Self::with_filesystem("32m", "HFS+")
    }

    pub(super) fn with_filesystem(size: &str, filesystem: &str) -> Self {
        use std::process::Command;

        let backing = tempdir().unwrap();
        let image = backing.path().join("staging.dmg");
        let mount = backing.path().join("mount");
        fs::create_dir(&mount).unwrap();
        let created = Command::new("/usr/bin/hdiutil")
            .args([
                "create",
                "-size",
                size,
                "-fs",
                filesystem,
                "-volname",
                "PromptDockStagingTest",
            ])
            .arg(&image)
            .output()
            .unwrap();
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stderr)
        );
        let attached = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-noautoopen", "-mountpoint"])
            .arg(&mount)
            .arg(&image)
            .output()
            .unwrap();
        assert!(
            attached.status.success(),
            "{}",
            String::from_utf8_lossy(&attached.stderr)
        );
        Self {
            backing: Some(backing),
            mount,
        }
    }

    pub(super) fn detach(&mut self) -> bool {
        if self.backing.is_none() {
            return true;
        }
        let detached = std::process::Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(&self.mount)
            .status();
        if detached.is_ok_and(|status| status.success()) {
            self.backing.take();
            return true;
        }
        let retained = self.backing.take().unwrap().keep();
        eprintln!("test image still mounted at {}", retained.display());
        false
    }
}

#[cfg(target_os = "macos")]
impl Drop for MountedStagingImage {
    fn drop(&mut self) {
        self.detach();
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "creates and mounts an isolated test image using hdiutil"]
async fn import_to_a_library_on_another_volume_uses_same_volume_candidate() {
    use crate::skill_hub::{
        import_confirm::confirm_new_import,
        import_publish::{
            PublishFault, PublishOptions, finalize_published_import, publish_import_with_options,
        },
        import_recovery::{RecoveryOutcome, recover_interrupted_imports},
        import_switch::checkpoint_import_switching,
    };

    let mut image = MountedStagingImage::create();
    let host = tempdir().unwrap();
    let library = image.mount.join("library");
    let control = host.path().join("control");
    let incoming = host.path().join("incoming");
    fs::create_dir(&library).unwrap();
    fs::create_dir(&control).unwrap();
    write_skill(&incoming);
    let source = incoming.join("new-skill");
    let original = tree_manifest(&source);
    let (library_device, control_device) = (file_identity(&library).0, file_identity(&control).0);
    assert_ne!(library_device, control_device);
    eprintln!(
        "central library {} device {library_device}; control {} device {control_device}",
        library.display(),
        control.display()
    );

    let database = Database::connect_path(host.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    let repo = SkillHubRepository::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .unwrap();
    let plan = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .unwrap();
    let store = Mutex::new(ImportPlanStore::default());
    let token = store.lock().unwrap().insert(plan).token;
    let operation = confirm_new_import(
        &store,
        &service,
        &repo,
        &control,
        &token,
        "cross-volume-copy",
    )
    .await
    .expect("cross-volume import completes via same-volume candidate");
    assert_eq!(operation.state, ImportOperationState::CleanupDone);
    assert_eq!(operation.recovery_metadata["stagedCheckpointVersion"], 3);
    let staged = operation.recovery_metadata["stagingPath"].as_str().unwrap();
    assert!(staged.starts_with(&format!(".promptdock-import-{}-", operation.id)));
    assert!(!library.join(staged).exists());
    assert!(!library.join(staged).parent().unwrap().exists());
    assert!(!control.join("skill_hub/staging").exists());
    assert_eq!(tree_manifest(&library.join("new-skill")), original);
    assert_eq!(tree_manifest(&source), original);
    let events = repo
        .list_import_operation_events(&operation.id)
        .await
        .unwrap();
    assert_eq!(events.len(), 7);
    assert_eq!(events[6].code, "IMPORT_CLEANUP_DONE");
    let replay = finalize_published_import(&service, &repo, &control, &operation.id)
        .await
        .unwrap();
    assert_eq!(replay, operation);

    let recovery_source = incoming.join("recover-skill");
    write_skill_named(&incoming, "recover-skill");
    fs::write(recovery_source.join("SKILL.md"), "---\nname: Recovery on another volume\ndescription: Recovery fixture\n---\nRecovery bytes\n").unwrap();
    let recovery_manifest = tree_manifest(&recovery_source);
    let plan = service
        .preview_local_import(recovery_source.to_string_lossy().into_owned())
        .await
        .unwrap();
    let token = store.lock().unwrap().insert(plan).token;
    let prepared =
        prepare_import_operation(&store, &service, &repo, &token, "cross-volume-recovery")
            .await
            .unwrap()
            .operation;
    let id = &prepared.id;
    checkpoint_import_backed_up(&service, &repo, &control, id)
        .await
        .unwrap();
    let staged = checkpoint_import_staged(&service, &repo, &control, id)
        .await
        .unwrap();
    let candidate = library.join(staged.recovery_metadata["stagingPath"].as_str().unwrap());
    let candidate_identity = file_identity(&candidate);
    assert_eq!(candidate_identity.0, file_identity(&library).0);
    checkpoint_import_switching(&service, &repo, &control, id)
        .await
        .unwrap();
    let interrupted = publish_import_with_options(
        &service,
        &repo,
        &control,
        id,
        PublishOptions {
            fault: Some(PublishFault::AfterRename),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(interrupted.code(), "IMPORT_PUBLISH_IO");
    let target = library.join("recover-skill");
    assert_eq!(file_identity(&target), candidate_identity);
    assert!(!candidate.exists());
    fs::remove_dir(candidate.parent().unwrap()).unwrap();
    assert_eq!(
        repo.list_import_operation_events(id).await.unwrap().len(),
        4
    );
    database.pool().close().await;

    let reopened = Database::connect_path(host.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(reopened.pool().clone());
    let repo = SkillHubRepository::new(reopened.pool().clone());
    let unavailable = library.with_file_name("temporarily-unavailable-library");
    fs::rename(&library, &unavailable).unwrap();
    let reports = recover_interrupted_imports(&service, &repo, &control)
        .await
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].outcome, RecoveryOutcome::RetryLater);
    assert_eq!(reports[0].reason, Some("IMPORT_LIBRARY_UNAVAILABLE"));
    assert_eq!(
        repo.get_import_operation(id).await.unwrap().unwrap().state,
        ImportOperationState::Switching
    );
    assert_eq!(
        repo.list_import_operation_events(id).await.unwrap().len(),
        4
    );
    assert_eq!(
        file_identity(&unavailable.join("recover-skill")),
        candidate_identity
    );
    fs::rename(&unavailable, &library).unwrap();
    let reports = recover_interrupted_imports(&service, &repo, &control)
        .await
        .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].operation_id.as_deref(), Some(id.as_str()));
    assert_eq!(reports[0].outcome, RecoveryOutcome::Completed);
    assert_eq!(
        repo.get_import_operation(id).await.unwrap().unwrap().state,
        ImportOperationState::CleanupDone
    );
    assert_eq!(file_identity(&target), candidate_identity);
    assert_eq!(tree_manifest(&target), recovery_manifest);
    assert_eq!(tree_manifest(&recovery_source), recovery_manifest);
    assert_eq!(
        repo.list_import_operation_events(id).await.unwrap().len(),
        7
    );
    let indexes: i64 = sqlx::query_scalar("SELECT count(*) FROM sh_skills")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!(indexes, 2);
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
    reopened.pool().close().await;
    assert!(image.detach());
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "creates and mounts an isolated test image using hdiutil"]
async fn real_enospc_during_staging_recovers_after_freeing_disk_space() {
    use std::io::Write;

    use crate::skill_hub::{
        import_publish::{commit_published_import, finalize_published_import, publish_import},
        import_stage::checkpoint_import_staged_observing_write_error,
        import_switch::checkpoint_import_switching,
    };

    const MIB: u64 = 1024 * 1024;
    const FILE_BYTES: u64 = 2 * MIB;
    const METADATA_HEADROOM: u64 = 256 * 1024;
    let mut image = MountedStagingImage::create();
    let mount = image.mount.canonicalize().unwrap();
    assert_ne!(
        file_identity(&mount).0,
        file_identity(mount.parent().unwrap()).0
    );
    let volume = rustix::fs::statvfs(&mount).unwrap();
    assert!(volume.f_blocks.saturating_mul(volume.f_frsize) <= 64 * MIB);
    assert!(fs::read_dir(&mount).unwrap().all(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.')
    }));
    let directory = tempfile::tempdir_in(&mount).unwrap();
    let fixture = backed_up_fixture_with_source(
        directory.path(),
        "new-skill",
        "real-enospc-staging",
        |source| {
            fs::write(
                source.join("references/payload.bin"),
                vec![0x5a; FILE_BYTES as usize],
            )
            .unwrap();
        },
    )
    .await;
    let id = &fixture.operation.id;
    let source_before = tree_manifest(&fixture.source);
    let journal = staged_path(&fixture).with_file_name("journal.json");
    let history = (file_identity(&journal), fs::read(&journal).unwrap());
    let events = fixture
        .repository
        .list_import_operation_events(id)
        .await
        .unwrap();
    let filler_path = directory.path().join("disk-reservation");
    let mut filler = fs::File::create(&filler_path).unwrap();
    let block = [0x7b; 64 * 1024];
    let fill_error = (0..=1024)
        .find_map(|_| filler.write_all(&block).err())
        .expect("dedicated volume reaches disk-full limit");
    assert_eq!(
        fill_error.raw_os_error(),
        Some(rustix::io::Errno::NOSPC.raw_os_error())
    );
    let allocated = filler.metadata().unwrap().len();
    filler
        .set_len(allocated.checked_sub(METADATA_HEADROOM).unwrap())
        .unwrap();
    filler.sync_all().unwrap();
    drop(filler);
    let volume = rustix::fs::statvfs(&mount).unwrap();
    let available = volume.f_bavail.saturating_mul(volume.f_frsize);
    assert!(available < FILE_BYTES, "available={available}");
    eprintln!(
        "{fill_error}; staging in {} with {available} bytes free and a {FILE_BYTES}-byte source file",
        directory.path().display()
    );

    let (observe, observed) = mpsc::channel();
    let error = checkpoint_import_staged_observing_write_error(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        id,
        observe,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "IMPORT_STAGING_IO");
    let write_error = observed
        .try_recv()
        .expect("staging payload write returned a raw error");
    assert_eq!(write_error, rustix::io::Errno::NOSPC.raw_os_error());
    eprintln!("staging payload write returned ENOSPC ({write_error})");
    assert_backed_up_with_two_events(&fixture).await;
    assert_eq!(candidate_count(&fixture), 0);
    assert!(!staged_path(&fixture).exists());
    assert!(!fixture.library.join("new-skill").exists());
    assert_eq!(tree_manifest(&fixture.source), source_before);
    assert_eq!(
        (file_identity(&journal), fs::read(&journal).unwrap()),
        history
    );
    fixture.database.pool().close().await;

    fs::remove_file(filler_path).unwrap();
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    let repo = SkillHubRepository::new(database.pool().clone());
    let control = &fixture.control_root;
    assert_eq!(
        repo.get_import_operation(id).await.unwrap(),
        Some(fixture.operation.clone())
    );
    assert_eq!(repo.list_import_operation_events(id).await.unwrap(), events);
    checkpoint_import_staged(&service, &repo, control, id)
        .await
        .unwrap();
    checkpoint_import_switching(&service, &repo, control, id)
        .await
        .unwrap();
    publish_import(&service, &repo, control, id).await.unwrap();
    commit_published_import(&service, &repo, control, id)
        .await
        .unwrap();
    let settled = finalize_published_import(&service, &repo, control, id)
        .await
        .unwrap();
    assert_eq!(settled.state, ImportOperationState::CleanupDone);
    assert_eq!(
        tree_manifest(&fixture.library.join("new-skill")),
        source_before
    );
    assert_eq!(tree_manifest(&fixture.source), source_before);
    assert_eq!(
        (file_identity(&journal), fs::read(&journal).unwrap()),
        history
    );
    let completed = repo.list_import_operation_events(id).await.unwrap();
    assert_eq!(
        completed
            .iter()
            .map(|event| event.code.as_str())
            .collect::<Vec<_>>(),
        [
            "IMPORT_PREPARED",
            "IMPORT_BACKED_UP",
            "IMPORT_STAGED",
            "IMPORT_SWITCHING",
            "IMPORT_FS_VERIFIED",
            "IMPORT_DB_COMMITTED",
            "IMPORT_CLEANUP_DONE"
        ]
    );
    assert_eq!(&completed[..events.len()], &events);
    let indexed: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM sh_skills), \
                (SELECT count(*) FROM sh_skill_revisions), \
                (SELECT count(*) FROM sh_skill_files)",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(indexed, (1, 1, 3));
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
    database.pool().close().await;
    drop(directory);
    assert!(image.detach());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loser_cleanup_failure_returns_error_before_that_call_can_advance_database() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let barrier = Arc::new(Barrier::new(2));
    let (published_tx, published_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let winner_service = fixture.service.clone();
    let winner_repository = fixture.repository.clone();
    let winner_control_root = fixture.control_root.clone();
    let winner_operation_id = fixture.operation.id.clone();
    let winner_barrier = Arc::clone(&barrier);
    let winner = tokio::spawn(async move {
        checkpoint_import_staged_with_race_role(
            &winner_service,
            &winner_repository,
            &winner_control_root,
            &winner_operation_id,
            StageTestRaceRole::Winner {
                barrier: winner_barrier,
                published: published_tx,
                release: Arc::new(Mutex::new(release_rx)),
            },
        )
        .await
    });
    let loser = checkpoint_import_staged_with_race_role(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        StageTestRaceRole::Loser {
            barrier,
            published: Arc::new(Mutex::new(published_rx)),
        },
    )
    .await
    .expect_err("loser cleanup failure");
    assert_eq!(loser.code(), "IMPORT_STAGING_CLEANUP_FAILED");
    assert_backed_up_with_two_events(&fixture).await;

    release_tx.send(()).expect("release winner");
    let winner = winner
        .await
        .expect("winner join")
        .expect("winner staged result");
    assert_eq!(winner.state, ImportOperationState::Staged);
    assert_eq!(
        candidate_count(&fixture),
        2,
        "failed cleanup retains only the owned loser"
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 3);
    assert_eq!(events[2].code, "IMPORT_STAGED");
}

#[tokio::test]
async fn source_library_and_target_staleness_before_stage_never_create_candidate_or_checkpoint() {
    let directory = tempdir().expect("temporary directory");

    let source_root = directory.path().join("source");
    fs::create_dir(&source_root).expect("source root");
    let source = backed_up_fixture(&source_root).await;
    fs::write(source.source.join("references/info.txt"), "stale source")
        .expect("stale source content");
    let error = checkpoint_import_staged(
        &source.service,
        &source.repository,
        &source.control_root,
        &source.operation.id,
    )
    .await
    .expect_err("stale source rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!staged_path(&source).exists());
    assert!(!source.control_root.join("skill_hub/staging").exists());
    assert_backed_up_with_two_events(&source).await;

    let library_root = directory.path().join("library");
    fs::create_dir(&library_root).expect("library root");
    let library = backed_up_fixture(&library_root).await;
    let moved_library = library.library.with_extension("old");
    fs::rename(&library.library, moved_library).expect("move library");
    fs::create_dir(&library.library).expect("replace library identity");
    let error = checkpoint_import_staged(
        &library.service,
        &library.repository,
        &library.control_root,
        &library.operation.id,
    )
    .await
    .expect_err("stale library identity rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!staged_path(&library).exists());
    assert!(!library.control_root.join("skill_hub/staging").exists());
    assert_backed_up_with_two_events(&library).await;

    let target_root = directory.path().join("target");
    fs::create_dir(&target_root).expect("target root");
    let target = backed_up_fixture(&target_root).await;
    write_skill(&target.library);
    let error = checkpoint_import_staged(
        &target.service,
        &target.repository,
        &target.control_root,
        &target.operation.id,
    )
    .await
    .expect_err("occupied target rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!staged_path(&target).exists());
    assert!(!target.control_root.join("skill_hub/staging").exists());
    assert_backed_up_with_two_events(&target).await;
}

#[tokio::test]
async fn target_appearing_at_checkpoint_boundary_retains_durable_stage_but_not_database_transition()
{
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let library = fixture.library.clone();
    let error = checkpoint_import_staged_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move || write_skill(&library),
    )
    .await
    .expect_err("target race rejected");

    assert_eq!(error.code(), "BASE_STALE");
    assert!(staged_path(&fixture).is_file());
    assert_eq!(candidate_count(&fixture), 1);
    assert!(fixture.library.join("new-skill").is_dir());
    assert_backed_up_with_two_events(&fixture).await;
}

#[tokio::test]
async fn candidate_parent_and_file_symlinks_are_rejected_without_following_outside_targets() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let directory = tempdir().expect("temporary directory");
        let file_root = directory.path().join("file");
        fs::create_dir(&file_root).expect("file root");
        let file_fixture = backed_up_fixture(&file_root).await;
        let staged = checkpoint_import_staged(
            &file_fixture.service,
            &file_fixture.repository,
            &file_fixture.control_root,
            &file_fixture.operation.id,
        )
        .await
        .expect("stage file fixture");
        let candidate = candidate_path(&file_fixture, &staged);
        let outside_file = file_root.join("outside-file.txt");
        fs::write(&outside_file, b"outside-file").expect("outside file");
        fs::remove_file(candidate.join("references/info.txt")).expect("remove candidate file");
        symlink(&outside_file, candidate.join("references/info.txt"))
            .expect("candidate file symlink");
        let error = checkpoint_import_staged(
            &file_fixture.service,
            &file_fixture.repository,
            &file_fixture.control_root,
            &file_fixture.operation.id,
        )
        .await
        .expect_err("candidate file symlink rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
        assert_eq!(
            fs::read(&outside_file).expect("outside file"),
            b"outside-file"
        );

        let parent_root = directory.path().join("parent");
        fs::create_dir(&parent_root).expect("parent root");
        let parent_fixture = backed_up_fixture(&parent_root).await;
        let staged = checkpoint_import_staged(
            &parent_fixture.service,
            &parent_fixture.repository,
            &parent_fixture.control_root,
            &parent_fixture.operation.id,
        )
        .await
        .expect("stage parent fixture");
        let candidate = candidate_path(&parent_fixture, &staged);
        let candidate_id_dir = candidate.parent().expect("candidate id directory");
        let detached = parent_root.join("detached-candidate");
        fs::rename(candidate_id_dir, &detached).expect("detach candidate directory");
        symlink(&detached, candidate_id_dir).expect("candidate parent symlink");
        let outside_before =
            fs::read(detached.join("new-skill/SKILL.md")).expect("detached candidate bytes");
        let error = checkpoint_import_staged(
            &parent_fixture.service,
            &parent_fixture.repository,
            &parent_fixture.control_root,
            &parent_fixture.operation.id,
        )
        .await
        .expect_err("candidate parent symlink rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
        assert_eq!(
            fs::read(detached.join("new-skill/SKILL.md")).expect("detached candidate bytes"),
            outside_before
        );
    }
}

#[tokio::test]
async fn byte_different_operation_chain_and_manifest_checkpoint_winners_are_preserved() {
    let directory = tempdir().expect("temporary directory");
    for case in ["operation", "previous", "manifest", "unknown"] {
        let root = directory.path().join(case);
        fs::create_dir(&root).expect("case root");
        let fixture = backed_up_fixture(&root).await;
        sqlx::query(
            "CREATE TRIGGER fail_import_staged BEFORE INSERT ON sh_import_operation_events WHEN NEW.code = 'IMPORT_STAGED' BEGIN SELECT RAISE(FAIL, 'injected staged event failure'); END",
        )
        .execute(fixture.database.pool())
        .await
        .expect("create failure trigger");
        checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("retain staged checkpoint while backed up");
        let path = staged_path(&fixture);
        let original = fs::read(&path).expect("original checkpoint");
        let mut value: Value = serde_json::from_slice(&original).expect("checkpoint JSON");
        match case {
            "operation" => {
                value["operationId"] = Value::String("00000000-0000-4000-8000-000000000000".into())
            }
            "previous" => value["previous"]["sha256"] = Value::String("0".repeat(64)),
            "manifest" => value["candidate"]["manifestHash"] = Value::String("1".repeat(64)),
            "unknown" => {
                value
                    .as_object_mut()
                    .expect("checkpoint object")
                    .insert("rawBody".into(), Value::String("private".into()));
            }
            _ => unreachable!(),
        }
        let conflicting = serde_json::to_vec(&value).expect("conflicting checkpoint bytes");
        fs::write(&path, &conflicting).expect("replace fixture winner");
        let error = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("conflicting checkpoint rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID", "case {case}");
        assert_eq!(fs::read(&path).expect("winner after retry"), conflicting);
        assert_backed_up_with_two_events(&fixture).await;
    }
}

#[tokio::test]
async fn malformed_candidate_path_schema_is_rejected_without_advancing_database() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let source_before = tree_manifest(&fixture.source);
    let library_before = tree_manifest(&fixture.library);
    let journal_path = fixture.control_root.join(format!(
        "skill_hub/journals/{}/journal.json",
        fixture.operation.id
    ));
    let journal_before = fs::read(&journal_path).expect("journal bytes");
    sqlx::query(
        "CREATE TRIGGER fail_import_staged BEFORE INSERT ON sh_import_operation_events WHEN NEW.code = 'IMPORT_STAGED' BEGIN SELECT RAISE(FAIL, 'injected staged event failure'); END",
    )
    .execute(fixture.database.pool())
    .await
    .expect("create failure trigger");
    checkpoint_import_staged(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect_err("retain staged checkpoint while backed up");

    let path = staged_path(&fixture);
    let original = fs::read(&path).expect("original checkpoint");
    let original_value: Value = serde_json::from_slice(&original).expect("checkpoint JSON");
    let original_candidate = original_value["candidate"]["relativePath"]
        .as_str()
        .expect("candidate path");
    let parts = original_candidate.split('/').collect::<Vec<_>>();
    assert_eq!(parts.len(), 6);
    let candidate_id = parts[4];
    let folder = parts[5];
    let wrong_operation = "00000000-0000-4000-8000-000000000000";
    assert_ne!(fixture.operation.id, wrong_operation);
    let cases = vec![
        ("absolute", format!("/{original_candidate}")),
        (
            "dot",
            format!(
                "skill_hub/staging/{}/candidates/{candidate_id}/.",
                fixture.operation.id
            ),
        ),
        (
            "dot-dot",
            format!(
                "skill_hub/staging/{}/candidates/{candidate_id}/..",
                fixture.operation.id
            ),
        ),
        (
            "empty",
            format!(
                "skill_hub/staging/{}//{candidate_id}/{folder}",
                fixture.operation.id
            ),
        ),
        ("extra", format!("{original_candidate}/extra")),
        ("trailing", format!("{original_candidate}/")),
        (
            "missing",
            format!(
                "skill_hub/staging/{}/candidates/{candidate_id}",
                fixture.operation.id
            ),
        ),
        (
            "fixed-segment",
            format!(
                "skill_hub/not-staging/{}/candidates/{candidate_id}/{folder}",
                fixture.operation.id
            ),
        ),
        (
            "wrong-operation",
            format!("skill_hub/staging/{wrong_operation}/candidates/{candidate_id}/{folder}"),
        ),
        (
            "bad-candidate-uuid",
            format!(
                "skill_hub/staging/{}/candidates/not-a-uuid/{folder}",
                fixture.operation.id
            ),
        ),
        (
            "noncanonical-candidate-uuid",
            format!(
                "skill_hub/staging/{}/candidates/{}/{folder}",
                fixture.operation.id,
                candidate_id.to_ascii_uppercase()
            ),
        ),
        (
            "wrong-folder",
            format!(
                "skill_hub/staging/{}/candidates/{candidate_id}/wrong-folder",
                fixture.operation.id
            ),
        ),
        (
            "folder-forward-slash",
            format!("{original_candidate}/injected"),
        ),
    ];

    for (case, candidate_path) in cases {
        let mut value = original_value.clone();
        value["candidate"]["relativePath"] = Value::String(candidate_path);
        let conflicting = serde_json::to_vec(&value).expect("conflicting checkpoint bytes");
        fs::write(&path, &conflicting).expect("replace fixture winner");
        let error = checkpoint_import_staged(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("malformed candidate path rejected");
        assert_eq!(error.code(), "IMPORT_STAGING_INVALID", "case {case}");
        assert_eq!(
            fs::read(&path).expect("winner after retry"),
            conflicting,
            "case {case}"
        );
        assert_backed_up_with_two_events(&fixture).await;
    }

    assert_eq!(candidate_count(&fixture), 1);
    assert_eq!(tree_manifest(&fixture.source), source_before);
    assert_eq!(tree_manifest(&fixture.library), library_before);
    assert!(!fixture.library.join("new-skill").exists());
    assert_eq!(
        fs::read(journal_path).expect("journal after matrix"),
        journal_before
    );
}

#[tokio::test]
async fn malformed_checkpoint_winning_final_publish_race_cleans_unpublished_owned_candidate() {
    let directory = tempdir().expect("temporary directory");
    let fixture = backed_up_fixture(directory.path()).await;
    let winner_path = staged_path(&fixture);
    let hook_path = winner_path.clone();
    let error = checkpoint_import_staged_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move || {
            fs::write(hook_path, b"{malformed-race-winner").expect("publish malformed race winner");
        },
    )
    .await
    .expect_err("malformed race winner rejected");

    assert_eq!(error.code(), "IMPORT_STAGING_INVALID");
    assert_eq!(
        fs::read(&winner_path).expect("winner bytes"),
        b"{malformed-race-winner"
    );
    let candidates = fixture.control_root.join(format!(
        "skill_hub/staging/{}/candidates",
        fixture.operation.id
    ));
    assert_eq!(
        fs::read_dir(candidates).expect("candidate parent").count(),
        0
    );
    assert_backed_up_with_two_events(&fixture).await;
}
