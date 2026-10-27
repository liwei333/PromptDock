use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{ImportOperation, ImportOperationState},
        import_backup::{
            JournalTestFault, checkpoint_import_backed_up,
            checkpoint_import_backed_up_with_before_publish_hook,
            checkpoint_import_backed_up_with_fault,
        },
        import_plans::ImportPlanStore,
        import_prepare::prepare_import_operation,
        repositories::SkillHubRepository,
        services::SkillHubService,
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct FixtureFile {
    relative_path: String,
    sha256: String,
    size_bytes: u64,
    executable: bool,
}

struct PreparedFixture {
    database: Database,
    service: SkillHubService,
    repository: SkillHubRepository,
    operation: ImportOperation,
    source: PathBuf,
    library: PathBuf,
    control_root: PathBuf,
    plan_token: String,
}

fn write_skill(root: &Path, folder: &str, body: &str) {
    let directory = root.join(folder);
    fs::create_dir_all(directory.join("references")).expect("create Skill directories");
    fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: Backup Checkpoint\ndescription: Deterministic journal\n---\n{body}"),
    )
    .expect("write SKILL.md");
    fs::write(directory.join("references/info.txt"), "reference bytes").expect("write reference");
}

fn fixture_manifest(root: &Path) -> Vec<FixtureFile> {
    fn walk(root: &Path, current: &Path, output: &mut Vec<FixtureFile>) {
        let mut entries = fs::read_dir(current)
            .expect("read fixture tree")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect fixture tree");
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).expect("fixture metadata");
            if metadata.is_dir() {
                walk(root, &path, output);
            } else if metadata.is_file() {
                let bytes = fs::read(&path).expect("fixture bytes");
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = false;
                output.push(FixtureFile {
                    relative_path: path
                        .strip_prefix(root)
                        .expect("relative fixture path")
                        .to_string_lossy()
                        .replace('\\', "/"),
                    sha256: format!("{:x}", Sha256::digest(&bytes)),
                    size_bytes: bytes.len() as u64,
                    executable,
                });
            }
        }
    }

    let mut output = Vec::new();
    walk(root, root, &mut output);
    output
}

fn tree_entries(root: &Path) -> Vec<String> {
    fn walk(root: &Path, current: &Path, output: &mut Vec<String>) {
        let mut entries = fs::read_dir(current)
            .expect("read tree")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect tree");
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("relative tree path")
                .to_string_lossy()
                .replace('\\', "/");
            let metadata = fs::symlink_metadata(&path).expect("tree metadata");
            output.push(relative);
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                walk(root, &path, output);
            }
        }
    }

    let mut output = Vec::new();
    walk(root, root, &mut output);
    output
}

#[cfg(unix)]
type FileIdentity = (u64, u64);

#[cfg(not(unix))]
type FileIdentity = ();

#[cfg(unix)]
fn file_identity(path: &Path) -> FileIdentity {
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::symlink_metadata(path).expect("winner metadata");
    (metadata.dev(), metadata.ino())
}

#[cfg(not(unix))]
fn file_identity(_path: &Path) -> FileIdentity {}

fn write_synced_new_file(path: &Path, bytes: &[u8]) {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .expect("create race winner");
    file.write_all(bytes).expect("write race winner");
    file.sync_all().expect("sync race winner");
}

fn assert_no_temporary_journal(control_root: &Path) {
    assert!(
        tree_entries(control_root)
            .iter()
            .all(|entry| !entry.ends_with(".tmp")),
        "temporary journal survived"
    );
}

async fn assert_no_follow_on_mutation(
    fixture: &PreparedFixture,
    source_before: &[FixtureFile],
    library_before: &[FixtureFile],
) {
    assert_eq!(fixture_manifest(&fixture.source), source_before);
    assert_eq!(fixture_manifest(&fixture.library), library_before);
    assert!(!fixture.control_root.join("skill_hub/backups").exists());
    assert!(!fixture.control_root.join("skill_hub/staging").exists());
    assert_no_temporary_journal(&fixture.control_root);
    let skill_facts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)",
    )
    .fetch_one(fixture.database.pool())
    .await
    .expect("Skill fact counts");
    assert_eq!(skill_facts, (0, 0, 0));
}

fn journal_path(fixture: &PreparedFixture) -> PathBuf {
    fixture
        .control_root
        .join("skill_hub/journals")
        .join(&fixture.operation.id)
        .join("journal.json")
}

async fn assert_prepared_with_only_initial_event(fixture: &PreparedFixture) {
    let operation = fixture
        .repository
        .get_import_operation(&fixture.operation.id)
        .await
        .expect("read operation")
        .expect("operation exists");
    assert_eq!(operation.state, ImportOperationState::Prepared);
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[0].code, "IMPORT_PREPARED");
}

async fn prepared_fixture(root: &Path) -> PreparedFixture {
    let library = root.join("library");
    let incoming = root.join("incoming");
    let control_root = root.join("control");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    fs::create_dir(&control_root).expect("control root");
    write_skill(
        &incoming,
        "new-skill",
        "private source body must never enter the journal",
    );
    let source = incoming.join("new-skill");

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
    let operation = prepare_import_operation(
        &store,
        &service,
        &repository,
        &token,
        "private-idempotency-key",
    )
    .await
    .expect("prepare operation")
    .operation;

    PreparedFixture {
        database,
        service,
        repository,
        operation,
        source,
        library,
        control_root,
        plan_token: token,
    }
}

#[tokio::test]
async fn prepared_new_import_persists_deterministic_journal_before_backed_up_transition() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);

    let backed_up = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("checkpoint import");

    assert_eq!(backed_up.state, ImportOperationState::BackedUp);
    let relative_journal = format!("skill_hub/journals/{}/journal.json", fixture.operation.id);
    let journal_path = fixture.control_root.join(&relative_journal);
    let journal_bytes = fs::read(&journal_path).expect("journal bytes");
    let journal_hash = format!("{:x}", Sha256::digest(&journal_bytes));
    let journal: Value = serde_json::from_slice(&journal_bytes).expect("journal JSON");
    assert_eq!(journal["schemaVersion"], 1);
    assert_eq!(journal["journalVersion"], 1);
    assert_eq!(journal["operationId"], fixture.operation.id);
    assert_eq!(journal["kind"], "import");
    assert_eq!(journal["lastCompletedState"], "backed_up");
    assert_eq!(journal["backupDisposition"], "target_absent");
    assert_eq!(journal["backupPath"], Value::Null);
    assert_eq!(
        backed_up.recovery_metadata,
        json!({
            "schemaVersion": 1,
            "journalVersion": 1,
            "journalPath": relative_journal,
            "journalSha256": journal_hash,
            "backupDisposition": "target_absent",
            "lastCompletedState": "backed_up",
        })
    );
    let text = String::from_utf8(journal_bytes.clone()).expect("UTF-8 journal");
    assert!(!text.contains("private source body"));
    assert!(!text.contains("private-idempotency-key"));
    assert!(!text.contains(&fixture.plan_token));
    assert!(!text.contains("displayPath"));

    let retried = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("idempotent retry");
    assert_eq!(retried, backed_up);
    assert_eq!(
        fs::read(journal_path).expect("retry journal"),
        journal_bytes
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[0].code, "IMPORT_PREPARED");
    assert_eq!(events[1].sequence, 1);
    assert_eq!(events[1].code, "IMPORT_BACKED_UP");
    assert_eq!(fixture_manifest(&fixture.source), source_before);
    assert_eq!(fixture_manifest(&fixture.library), library_before);
    assert!(!fixture.control_root.join("skill_hub/backups").exists());
    assert!(!fixture.control_root.join("skill_hub/staging").exists());
    assert_eq!(
        tree_entries(&fixture.control_root),
        vec![
            "skill_hub",
            "skill_hub/journals",
            &format!("skill_hub/journals/{}", fixture.operation.id),
            &format!("skill_hub/journals/{}/journal.json", fixture.operation.id),
        ]
    );
    let skill_facts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)",
    )
    .fetch_one(fixture.database.pool())
    .await
    .expect("Skill fact counts");
    assert_eq!(skill_facts, (0, 0, 0));
}

#[tokio::test]
async fn stale_source_content_identity_and_executable_bit_fail_before_journal_creation() {
    let directory = tempdir().expect("temporary directory");

    let content_root = directory.path().join("content");
    fs::create_dir(&content_root).expect("content root");
    let content = prepared_fixture(&content_root).await;
    fs::write(
        content.source.join("references/info.txt"),
        "changed reference bytes",
    )
    .expect("change source content");
    let error = checkpoint_import_backed_up(
        &content.service,
        &content.repository,
        &content.control_root,
        &content.operation.id,
    )
    .await
    .expect_err("stale content rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!journal_path(&content).exists());
    assert_prepared_with_only_initial_event(&content).await;

    let identity_root = directory.path().join("identity");
    fs::create_dir(&identity_root).expect("identity root");
    let identity = prepared_fixture(&identity_root).await;
    let moved = identity.source.with_extension("old");
    fs::rename(&identity.source, &moved).expect("move original source");
    write_skill(
        identity.source.parent().expect("source parent"),
        "new-skill",
        "private source body must never enter the journal",
    );
    let error = checkpoint_import_backed_up(
        &identity.service,
        &identity.repository,
        &identity.control_root,
        &identity.operation.id,
    )
    .await
    .expect_err("stale identity rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!journal_path(&identity).exists());
    assert_prepared_with_only_initial_event(&identity).await;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let executable_root = directory.path().join("executable");
        fs::create_dir(&executable_root).expect("executable root");
        let executable = prepared_fixture(&executable_root).await;
        let file = executable.source.join("references/info.txt");
        let mut permissions = fs::metadata(&file).expect("file metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&file, permissions).expect("change executable bit");
        let error = checkpoint_import_backed_up(
            &executable.service,
            &executable.repository,
            &executable.control_root,
            &executable.operation.id,
        )
        .await
        .expect_err("stale executable bit rejected");
        assert_eq!(error.code(), "BASE_STALE");
        assert!(!journal_path(&executable).exists());
        assert_prepared_with_only_initial_event(&executable).await;
    }

    let library_root = directory.path().join("library-identity");
    fs::create_dir(&library_root).expect("library identity root");
    let library_identity = prepared_fixture(&library_root).await;
    let moved_library = library_identity.library.with_extension("old");
    fs::rename(&library_identity.library, &moved_library).expect("move original library");
    fs::create_dir(&library_identity.library).expect("replace library identity");
    let error = checkpoint_import_backed_up(
        &library_identity.service,
        &library_identity.repository,
        &library_identity.control_root,
        &library_identity.operation.id,
    )
    .await
    .expect_err("stale library identity rejected");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!journal_path(&library_identity).exists());
    assert_prepared_with_only_initial_event(&library_identity).await;
}

#[tokio::test]
async fn target_appearing_after_prepare_fails_closed_without_central_or_journal_mutation() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    write_skill(
        &fixture.library,
        "new-skill",
        "central target appeared after prepare",
    );
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);

    let error = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect_err("appearing target rejected");

    assert_eq!(error.code(), "BASE_STALE");
    assert!(!journal_path(&fixture).exists());
    assert_eq!(fixture_manifest(&fixture.source), source_before);
    assert_eq!(fixture_manifest(&fixture.library), library_before);
    assert_prepared_with_only_initial_event(&fixture).await;
}

#[cfg(unix)]
#[tokio::test]
async fn journal_parent_symlinks_never_write_outside_control_root() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");

    let control_root_case = directory.path().join("control-root-link");
    fs::create_dir(&control_root_case).expect("control root link case");
    let control_root_fixture = prepared_fixture(&control_root_case).await;
    let outside_control = control_root_case.join("outside-control");
    fs::create_dir(&outside_control).expect("outside control");
    fs::write(outside_control.join("sentinel.txt"), "unchanged").expect("control sentinel");
    fs::remove_dir(&control_root_fixture.control_root).expect("remove original control root");
    symlink(&outside_control, &control_root_fixture.control_root).expect("control root symlink");
    let outside_before = tree_entries(&outside_control);
    let error = checkpoint_import_backed_up(
        &control_root_fixture.service,
        &control_root_fixture.repository,
        &control_root_fixture.control_root,
        &control_root_fixture.operation.id,
    )
    .await
    .expect_err("control root symlink rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    assert_eq!(tree_entries(&outside_control), outside_before);
    assert_prepared_with_only_initial_event(&control_root_fixture).await;

    let journals_root = directory.path().join("journals-link");
    fs::create_dir(&journals_root).expect("journals link root");
    let journals_fixture = prepared_fixture(&journals_root).await;
    let outside_journals = journals_root.join("outside-journals");
    fs::create_dir(&outside_journals).expect("outside journals");
    fs::write(outside_journals.join("sentinel.txt"), "unchanged").expect("journals sentinel");
    fs::create_dir(journals_fixture.control_root.join("skill_hub")).expect("skill hub directory");
    symlink(
        &outside_journals,
        journals_fixture.control_root.join("skill_hub/journals"),
    )
    .expect("journals symlink");
    let outside_before = tree_entries(&outside_journals);
    let error = checkpoint_import_backed_up(
        &journals_fixture.service,
        &journals_fixture.repository,
        &journals_fixture.control_root,
        &journals_fixture.operation.id,
    )
    .await
    .expect_err("journals symlink rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    assert_eq!(tree_entries(&outside_journals), outside_before);
    assert_prepared_with_only_initial_event(&journals_fixture).await;

    let operation_root = directory.path().join("operation-link");
    fs::create_dir(&operation_root).expect("operation link root");
    let operation_fixture = prepared_fixture(&operation_root).await;
    let outside_operation = operation_root.join("outside-operation");
    fs::create_dir(&outside_operation).expect("outside operation");
    fs::write(outside_operation.join("sentinel.txt"), "unchanged").expect("operation sentinel");
    fs::create_dir_all(operation_fixture.control_root.join("skill_hub/journals"))
        .expect("journals directory");
    symlink(
        &outside_operation,
        operation_fixture
            .control_root
            .join("skill_hub/journals")
            .join(&operation_fixture.operation.id),
    )
    .expect("operation symlink");
    let outside_before = tree_entries(&outside_operation);
    let error = checkpoint_import_backed_up(
        &operation_fixture.service,
        &operation_fixture.repository,
        &operation_fixture.control_root,
        &operation_fixture.operation.id,
    )
    .await
    .expect_err("operation symlink rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    assert_eq!(tree_entries(&outside_operation), outside_before);
    assert_prepared_with_only_initial_event(&operation_fixture).await;

    let file_root = directory.path().join("journal-file-link");
    fs::create_dir(&file_root).expect("journal file link root");
    let file_fixture = prepared_fixture(&file_root).await;
    let outside_file = file_root.join("outside-journal.json");
    fs::write(&outside_file, "sentinel journal bytes").expect("outside journal sentinel");
    let path = journal_path(&file_fixture);
    fs::create_dir_all(path.parent().expect("journal parent")).expect("journal parent");
    symlink(&outside_file, &path).expect("journal file symlink");
    let error = checkpoint_import_backed_up(
        &file_fixture.service,
        &file_fixture.repository,
        &file_fixture.control_root,
        &file_fixture.operation.id,
    )
    .await
    .expect_err("journal file symlink rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    assert_eq!(
        fs::read_to_string(outside_file).expect("outside journal unchanged"),
        "sentinel journal bytes"
    );
    assert_prepared_with_only_initial_event(&file_fixture).await;
}

#[tokio::test]
async fn malformed_or_conflicting_existing_journal_is_never_overwritten() {
    let directory = tempdir().expect("temporary directory");

    for (case, original) in [
        ("malformed", b"{malformed".to_vec()),
        (
            "conflicting",
            serde_json::to_vec(&json!({
                "schemaVersion": 1,
                "journalVersion": 1,
                "operationId": "00000000-0000-4000-8000-000000000000",
                "kind": "import",
                "lastCompletedState": "backed_up"
            }))
            .expect("conflicting JSON"),
        ),
    ] {
        let root = directory.path().join(case);
        fs::create_dir(&root).expect("case root");
        let fixture = prepared_fixture(&root).await;
        let path = journal_path(&fixture);
        fs::create_dir_all(path.parent().expect("journal parent")).expect("journal parent");
        fs::write(&path, &original).expect("preexisting journal");

        let error = checkpoint_import_backed_up(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("conflicting journal rejected");

        assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
        assert_eq!(fs::read(path).expect("unchanged journal"), original);
        assert_prepared_with_only_initial_event(&fixture).await;
    }
}

#[tokio::test]
async fn byte_different_journal_winning_pre_publish_race_is_not_replaced() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);
    let winner = Arc::new(Mutex::new(None::<(Vec<u8>, FileIdentity)>));
    let winner_from_hook = Arc::clone(&winner);

    let error = checkpoint_import_backed_up_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move |operation_dir, expected_bytes| {
            let path = operation_dir.join("journal.json");
            let mut different_bytes = expected_bytes.to_vec();
            different_bytes.push(b'\n');
            write_synced_new_file(&path, &different_bytes);
            *winner_from_hook.lock().expect("winner state") =
                Some((different_bytes, file_identity(&path)));
        },
    )
    .await
    .expect_err("byte-different race winner rejected");

    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    let (winner_bytes, winner_identity) = winner
        .lock()
        .expect("winner state")
        .clone()
        .expect("winner");
    let path = journal_path(&fixture);
    assert_eq!(fs::read(&path).expect("winner bytes"), winner_bytes);
    assert_eq!(file_identity(&path), winner_identity);
    assert_prepared_with_only_initial_event(&fixture).await;
    assert_no_follow_on_mutation(&fixture, &source_before, &library_before).await;
}

#[tokio::test]
async fn malformed_journal_winning_pre_publish_race_is_not_replaced() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);
    let winner_bytes = b"{malformed-race-winner".to_vec();
    let winner_identity = Arc::new(Mutex::new(None::<FileIdentity>));
    let winner_identity_from_hook = Arc::clone(&winner_identity);
    let winner_bytes_from_hook = winner_bytes.clone();

    let error = checkpoint_import_backed_up_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move |operation_dir, _expected_bytes| {
            let path = operation_dir.join("journal.json");
            write_synced_new_file(&path, &winner_bytes_from_hook);
            *winner_identity_from_hook.lock().expect("winner identity") =
                Some(file_identity(&path));
        },
    )
    .await
    .expect_err("malformed race winner rejected");

    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    let path = journal_path(&fixture);
    assert_eq!(fs::read(&path).expect("winner bytes"), winner_bytes);
    assert_eq!(
        file_identity(&path),
        winner_identity
            .lock()
            .expect("winner identity")
            .expect("winner")
    );
    assert_prepared_with_only_initial_event(&fixture).await;
    assert_no_follow_on_mutation(&fixture, &source_before, &library_before).await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_winning_pre_publish_race_is_not_replaced_or_followed() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);
    let outside = directory.path().join("outside-sentinel.json");
    let outside_bytes = b"outside sentinel must remain unchanged".to_vec();
    fs::write(&outside, &outside_bytes).expect("outside sentinel");
    let outside_from_hook = outside.clone();
    let winner_identity = Arc::new(Mutex::new(None::<FileIdentity>));
    let winner_identity_from_hook = Arc::clone(&winner_identity);

    let error = checkpoint_import_backed_up_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move |operation_dir, _expected_bytes| {
            let path = operation_dir.join("journal.json");
            symlink(&outside_from_hook, &path).expect("create race winner symlink");
            *winner_identity_from_hook.lock().expect("winner identity") =
                Some(file_identity(&path));
        },
    )
    .await
    .expect_err("symlink race winner rejected");

    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    let path = journal_path(&fixture);
    assert!(
        fs::symlink_metadata(&path)
            .expect("winner metadata")
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read_link(&path).expect("winner target"), outside);
    assert_eq!(
        file_identity(&path),
        winner_identity
            .lock()
            .expect("winner identity")
            .expect("winner")
    );
    assert_eq!(fs::read(&outside).expect("outside bytes"), outside_bytes);
    assert_prepared_with_only_initial_event(&fixture).await;
    assert_no_follow_on_mutation(&fixture, &source_before, &library_before).await;
}

#[tokio::test]
async fn exact_journal_winning_pre_publish_race_is_reused_without_replacement() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    let source_before = fixture_manifest(&fixture.source);
    let library_before = fixture_manifest(&fixture.library);
    let winner_identity = Arc::new(Mutex::new(None::<FileIdentity>));
    let winner_identity_from_hook = Arc::clone(&winner_identity);

    let backed_up = checkpoint_import_backed_up_with_before_publish_hook(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
        move |operation_dir, expected_bytes| {
            let path = operation_dir.join("journal.json");
            write_synced_new_file(&path, expected_bytes);
            *winner_identity_from_hook.lock().expect("winner identity") =
                Some(file_identity(&path));
        },
    )
    .await
    .expect("matching race winner reused");

    assert_eq!(backed_up.state, ImportOperationState::BackedUp);
    let path = journal_path(&fixture);
    assert_eq!(
        file_identity(&path),
        winner_identity
            .lock()
            .expect("winner identity")
            .expect("winner")
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].sequence, 1);
    assert_eq!(events[1].code, "IMPORT_BACKED_UP");
    assert_no_follow_on_mutation(&fixture, &source_before, &library_before).await;
}

#[tokio::test]
async fn failed_backed_up_event_transaction_keeps_prepared_and_reuses_journal_on_retry() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    sqlx::query(
        "CREATE TRIGGER fail_import_backed_up BEFORE INSERT ON sh_import_operation_events WHEN NEW.code = 'IMPORT_BACKED_UP' BEGIN SELECT RAISE(FAIL, 'injected backed-up event failure'); END",
    )
    .execute(fixture.database.pool())
    .await
    .expect("failure trigger");

    let error = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect_err("event insert failure");
    assert_eq!(error.code(), "DATABASE_ERROR");
    assert_prepared_with_only_initial_event(&fixture).await;
    let bytes_before = fs::read(journal_path(&fixture)).expect("retained journal");

    sqlx::query("DROP TRIGGER fail_import_backed_up")
        .execute(fixture.database.pool())
        .await
        .expect("remove failure trigger");
    let retried = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("retry checkpoint");
    assert_eq!(retried.state, ImportOperationState::BackedUp);
    assert_eq!(
        fs::read(journal_path(&fixture)).expect("journal"),
        bytes_before
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].sequence, 1);
    assert_eq!(events[1].code, "IMPORT_BACKED_UP");
}

#[tokio::test]
async fn journal_write_rename_and_readback_failures_never_advance_database_and_are_retryable() {
    let directory = tempdir().expect("temporary directory");
    for (case, fault, journal_is_published) in [
        ("write", JournalTestFault::Write, false),
        ("rename", JournalTestFault::Rename, false),
        ("readback", JournalTestFault::ReadBack, true),
    ] {
        let root = directory.path().join(case);
        fs::create_dir(&root).expect("fault root");
        let fixture = prepared_fixture(&root).await;

        let error = checkpoint_import_backed_up_with_fault(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
            fault,
        )
        .await
        .expect_err("injected journal failure");

        assert_eq!(error.code(), "IMPORT_JOURNAL_IO");
        assert_eq!(journal_path(&fixture).exists(), journal_is_published);
        assert_prepared_with_only_initial_event(&fixture).await;
        assert!(
            tree_entries(&fixture.control_root)
                .iter()
                .all(|entry| !entry.ends_with(".tmp")),
            "temporary journal survived {case} failure"
        );

        let retried = checkpoint_import_backed_up(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect("retry after journal failure");
        assert_eq!(retried.state, ImportOperationState::BackedUp);
        let events = fixture
            .repository
            .list_import_operation_events(&fixture.operation.id)
            .await
            .expect("events");
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].sequence, 1);
        assert_eq!(events[1].code, "IMPORT_BACKED_UP");
    }
}

#[tokio::test]
async fn concurrent_checkpoints_and_backed_up_retry_produce_one_transition_event() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;

    let first = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    );
    let second = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    );
    let (first, second) = tokio::join!(first, second);
    let first = first.expect("first concurrent checkpoint");
    let second = second.expect("second concurrent checkpoint");
    assert_eq!(first, second);
    assert_eq!(first.state, ImportOperationState::BackedUp);
    let bytes = fs::read(journal_path(&fixture)).expect("journal");

    let retry = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect("backed-up retry");
    assert_eq!(retry, first);
    assert_eq!(
        fs::read(journal_path(&fixture)).expect("retry journal"),
        bytes
    );
    let events = fixture
        .repository
        .list_import_operation_events(&fixture.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[1].sequence, 1);
    assert_eq!(events[1].code, "IMPORT_BACKED_UP");
}

#[tokio::test]
async fn invalid_missing_wrong_state_and_malformed_persistence_fail_closed() {
    let directory = tempdir().expect("temporary directory");

    let base_root = directory.path().join("base");
    fs::create_dir(&base_root).expect("base root");
    let base = prepared_fixture(&base_root).await;
    let error = checkpoint_import_backed_up(
        &base.service,
        &base.repository,
        &base.control_root,
        "../not-a-uuid",
    )
    .await
    .expect_err("invalid operation ID");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    let error = checkpoint_import_backed_up(
        &base.service,
        &base.repository,
        &base.control_root,
        "00000000-0000-4000-8000-000000000001",
    )
    .await
    .expect_err("missing operation");
    assert_eq!(error.code(), "NOT_FOUND");
    assert!(tree_entries(&base.control_root).is_empty());

    for (case, column) in [
        ("source", "source_manifest_json"),
        ("baseline", "baseline_manifest_json"),
        ("recovery", "recovery_metadata_json"),
    ] {
        let root = directory.path().join(case);
        fs::create_dir(&root).expect("case root");
        let mut fixture = prepared_fixture(&root).await;
        let raw_operation_id = match case {
            "source" => "00000000-0000-4000-8000-000000000101",
            "baseline" => "00000000-0000-4000-8000-000000000102",
            _ => "00000000-0000-4000-8000-000000000103",
        };
        let source_expression = if column == "source_manifest_json" {
            "'{}'"
        } else {
            "source_manifest_json"
        };
        let baseline_expression = if column == "baseline_manifest_json" {
            "'{}'"
        } else {
            "baseline_manifest_json"
        };
        let recovery_expression = if column == "recovery_metadata_json" {
            "'{}'"
        } else {
            "recovery_metadata_json"
        };
        let statement = format!(
            "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) SELECT ?, kind, ?, plan_hash, source_identity, source_manifest_hash, {source_expression}, library_id, library_identity, baseline_identity, baseline_hash, {baseline_expression}, {recovery_expression}, 'prepared', created_at, updated_at FROM sh_import_operations WHERE id = ?"
        );
        sqlx::query(&statement)
            .bind(raw_operation_id)
            .bind(format!("malformed-{case}"))
            .bind(&fixture.operation.id)
            .execute(fixture.database.pool())
            .await
            .expect("insert malformed persisted JSON");
        sqlx::query(
            "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES (?, ?, 0, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 1)",
        )
        .bind(format!("malformed-{case}-event"))
        .bind(raw_operation_id)
        .execute(fixture.database.pool())
        .await
        .expect("insert malformed operation event");
        fixture.operation.id = raw_operation_id.to_string();
        let error = checkpoint_import_backed_up(
            &fixture.service,
            &fixture.repository,
            &fixture.control_root,
            &fixture.operation.id,
        )
        .await
        .expect_err("malformed persistence rejected");
        assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
        assert!(!journal_path(&fixture).exists());
        assert_prepared_with_only_initial_event(&fixture).await;
    }

    let ownership_root = directory.path().join("ownership-reason");
    fs::create_dir(&ownership_root).expect("ownership root");
    let mut ownership = prepared_fixture(&ownership_root).await;
    let raw_operation_id = "00000000-0000-4000-8000-000000000104";
    sqlx::query(
        "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) SELECT ?, kind, 'malformed-ownership-reason', plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, json_set(baseline_manifest_json, '$.ownership.reason', '/private/path private-idempotency-key'), recovery_metadata_json, 'prepared', created_at, updated_at FROM sh_import_operations WHERE id = ?",
    )
    .bind(raw_operation_id)
    .bind(&ownership.operation.id)
    .execute(ownership.database.pool())
    .await
    .expect("insert malformed ownership reason");
    sqlx::query(
        "INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES ('malformed-ownership-event', ?, 0, NULL, 'prepared', 'IMPORT_PREPARED', '{}', 1)",
    )
    .bind(raw_operation_id)
    .execute(ownership.database.pool())
    .await
    .expect("insert malformed ownership event");
    ownership.operation.id = raw_operation_id.to_string();
    let error = checkpoint_import_backed_up(
        &ownership.service,
        &ownership.repository,
        &ownership.control_root,
        &ownership.operation.id,
    )
    .await
    .expect_err("malformed ownership reason rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
    assert!(!journal_path(&ownership).exists());
    assert_prepared_with_only_initial_event(&ownership).await;

    let state_root = directory.path().join("state");
    fs::create_dir(&state_root).expect("state root");
    let state = prepared_fixture(&state_root).await;
    state
        .repository
        .transition_import_operation(
            &state.operation.id,
            crate::skill_hub::domain::ImportOperationTransition {
                expected_state: ImportOperationState::Prepared,
                next_state: ImportOperationState::BackedUp,
                recovery_metadata: json!({"direct": true}),
                failure: None,
            },
        )
        .await
        .expect("direct backed-up transition");
    state
        .repository
        .transition_import_operation(
            &state.operation.id,
            crate::skill_hub::domain::ImportOperationTransition {
                expected_state: ImportOperationState::BackedUp,
                next_state: ImportOperationState::Staged,
                recovery_metadata: json!({"direct": true}),
                failure: None,
            },
        )
        .await
        .expect("direct staged transition");
    let error = checkpoint_import_backed_up(
        &state.service,
        &state.repository,
        &state.control_root,
        &state.operation.id,
    )
    .await
    .expect_err("wrong state rejected");
    assert_eq!(error.code(), "IMPORT_STATE_CONFLICT");
    assert!(!journal_path(&state).exists());
}

#[tokio::test]
async fn backed_up_operation_requires_matching_journal_and_recovery_metadata() {
    let directory = tempdir().expect("temporary directory");

    let missing_root = directory.path().join("missing");
    fs::create_dir(&missing_root).expect("missing root");
    let missing = prepared_fixture(&missing_root).await;
    checkpoint_import_backed_up(
        &missing.service,
        &missing.repository,
        &missing.control_root,
        &missing.operation.id,
    )
    .await
    .expect("initial checkpoint");
    fs::remove_file(journal_path(&missing)).expect("remove journal");
    let error = checkpoint_import_backed_up(
        &missing.service,
        &missing.repository,
        &missing.control_root,
        &missing.operation.id,
    )
    .await
    .expect_err("missing backed-up journal rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");

    let metadata_root = directory.path().join("metadata");
    fs::create_dir(&metadata_root).expect("metadata root");
    let metadata = prepared_fixture(&metadata_root).await;
    checkpoint_import_backed_up(
        &metadata.service,
        &metadata.repository,
        &metadata.control_root,
        &metadata.operation.id,
    )
    .await
    .expect("initial checkpoint");
    sqlx::query(
        "UPDATE sh_import_operations SET recovery_metadata_json = '{\"schemaVersion\":1,\"lastCompletedState\":\"backed_up\"}' WHERE id = ?",
    )
    .bind(&metadata.operation.id)
    .execute(metadata.database.pool())
    .await
    .expect("corrupt recovery metadata");
    let error = checkpoint_import_backed_up(
        &metadata.service,
        &metadata.repository,
        &metadata.control_root,
        &metadata.operation.id,
    )
    .await
    .expect_err("mismatched metadata rejected");
    assert_eq!(error.code(), "IMPORT_JOURNAL_INVALID");
}

#[tokio::test]
async fn backed_up_journal_and_database_survive_close_and_reopen_with_integrity() {
    let directory = tempdir().expect("temporary directory");
    let database_path = directory.path().join("promptdock.sqlite3");
    let fixture = prepared_fixture(directory.path()).await;
    let operation_id = fixture.operation.id.clone();
    let control_root = fixture.control_root.clone();
    let backed_up = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &control_root,
        &operation_id,
    )
    .await
    .expect("checkpoint before reopen");
    let journal_before = fs::read(journal_path(&fixture)).expect("journal before reopen");
    drop(fixture.service);
    drop(fixture.repository);
    fixture.database.close().await;

    let reopened = Database::connect_path(&database_path)
        .await
        .expect("reopen database");
    let service = SkillHubService::new(reopened.pool().clone());
    let repository = SkillHubRepository::new(reopened.pool().clone());
    let retried = checkpoint_import_backed_up(&service, &repository, &control_root, &operation_id)
        .await
        .expect("checkpoint after reopen");
    assert_eq!(retried, backed_up);
    let reopened_journal = control_root
        .join("skill_hub/journals")
        .join(&operation_id)
        .join("journal.json");
    assert_eq!(
        fs::read(reopened_journal).expect("reopened journal"),
        journal_before
    );
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(reopened.pool())
        .await
        .expect("integrity check");
    assert_eq!(integrity, "ok");
    let foreign_key_violations = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(reopened.pool())
        .await
        .expect("foreign key check");
    assert!(foreign_key_violations.is_empty());
}

#[tokio::test]
async fn stable_errors_do_not_expose_paths_body_token_or_idempotency_key() {
    let directory = tempdir().expect("temporary directory");
    let fixture = prepared_fixture(directory.path()).await;
    fs::write(fixture.source.join("SKILL.md"), "private-secret-body").expect("change source");
    let error = checkpoint_import_backed_up(
        &fixture.service,
        &fixture.repository,
        &fixture.control_root,
        &fixture.operation.id,
    )
    .await
    .expect_err("stale source");
    let message = error.to_string();
    assert_eq!(error.code(), "BASE_STALE");
    for secret in [
        fixture.control_root.to_string_lossy().as_ref(),
        fixture.source.to_string_lossy().as_ref(),
        fixture.library.to_string_lossy().as_ref(),
        "private-secret-body",
        "private-idempotency-key",
    ] {
        assert!(!message.contains(secret), "error leaked {secret}");
    }
}
