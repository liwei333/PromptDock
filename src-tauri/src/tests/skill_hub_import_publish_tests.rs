#![cfg(target_os = "macos")]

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
        import_confirm::confirm_new_import,
        import_plans::ImportPlanStore,
        import_prepare::prepare_import_operation,
        import_publish::{
            PublishFault, PublishOptions, commit_published_import,
            commit_published_import_after_read, finalize_published_import, publish_import,
            publish_import_with_options,
        },
        import_recovery::{RecoveryOutcome, recover_interrupted_imports},
        import_stage::checkpoint_import_staged,
        import_switch::checkpoint_import_switching,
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
    fs::write(source.join("references/tool.sh"), "#!/bin/sh\nexit 93\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(
        source.join("references/tool.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
}

async fn backed_up_fixture(root: &Path) -> BackedUpFixture {
    backed_up_fixture_with_folder(root, "new-skill", "stage-idempotency-key", |_| {}).await
}

async fn backed_up_fixture_with_folder(
    root: &Path,
    folder: &str,
    idempotency_key: &str,
    before_preview: impl FnOnce(&Path),
) -> BackedUpFixture {
    let library = root.join("libraries/library");
    let incoming = root.join("incoming");
    let control_root = root.join("controls/control");
    fs::create_dir_all(&library).expect("library");
    fs::create_dir(library.join(".unrelated")).unwrap();
    fs::write(
        library.join(".unrelated/sentinel"),
        "unchanged central bytes",
    )
    .unwrap();
    fs::create_dir(&incoming).expect("incoming");
    fs::create_dir_all(&control_root).expect("control root");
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
    before_preview(&library);
    let repository = SkillHubRepository::new(database.pool().clone());
    let operation = switch_fixture(
        &service,
        &repository,
        &control_root,
        &source,
        idempotency_key,
    )
    .await;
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

async fn switch_fixture(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    source: &Path,
    idempotency_key: &str,
) -> ImportOperation {
    let store = Mutex::new(ImportPlanStore::default());
    let plan = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .expect("preview import");
    let token = store.lock().expect("plan store").insert(plan).token;
    let prepared = prepare_import_operation(&store, service, repository, &token, idempotency_key)
        .await
        .expect("prepare operation")
        .operation;
    let backed = checkpoint_import_backed_up(service, repository, control_root, &prepared.id)
        .await
        .expect("backed-up checkpoint");

    let operation = checkpoint_import_staged(service, repository, control_root, &backed.id)
        .await
        .expect("staged");
    checkpoint_import_switching(service, repository, control_root, &operation.id)
        .await
        .unwrap()
}

async fn add_switching_fixture(f: &BackedUpFixture, folder: &str) -> ImportOperation {
    let incoming = f.source.parent().unwrap();
    write_skill_named(incoming, folder);
    let source = incoming.join(folder);
    let path = source.join("SKILL.md");
    let content = fs::read_to_string(&path)
        .unwrap()
        .replace("Staged Checkpoint", folder);
    fs::write(path, content).unwrap();
    switch_fixture(&f.service, &f.repository, &f.control_root, &source, folder).await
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

async fn publish(f: &BackedUpFixture) -> Result<ImportOperation, crate::domain::errors::AppError> {
    publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id).await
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
    if count == 5 {
        assert_eq!(events[4].code, "IMPORT_FS_VERIFIED");
    }
    let facts: (i64, i64, i64) = sqlx::query_as("SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)")
        .fetch_one(f.database.pool()).await.unwrap();
    assert_eq!(facts, (0, 0, 0));
}

#[tokio::test]
async fn real_exclusive_publish_preserves_identity_manifest_source_and_history_and_reopens() {
    for folder in ["new-skill", r"valid\folder"] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture_with_folder(temp.path(), folder, "private-key", |_| {}).await;
        let candidate = candidate_path(&f, &f.operation);
        let target = f.library.join(folder);
        let expected = tree_manifest(&candidate);
        let physical = identity(&candidate);
        let source = (identity(&f.source), tree_manifest(&f.source));
        let unrelated = (
            identity(&f.library.join(".unrelated")),
            tree_manifest(&f.library.join(".unrelated")),
        );
        let history: Vec<_> = ["journal.json", "staged.json", "switching.json"]
            .iter()
            .map(|name| {
                let p = staged_path(&f).with_file_name(name);
                (p.clone(), fs::read(&p).unwrap(), identity(&p))
            })
            .collect();
        let result = publish(&f).await.unwrap();
        assert_eq!(result.state, ImportOperationState::FsVerified);
        assert!(!candidate.exists());
        assert_eq!(identity(&target), physical);
        assert_eq!(tree_manifest(&target), expected);
        assert_eq!(
            (
                identity(&f.library.join(".unrelated")),
                tree_manifest(&f.library.join(".unrelated"))
            ),
            unrelated
        );
        assert_eq!(fs::read_dir(&f.library).unwrap().count(), 2);
        assert_eq!((identity(&f.source), tree_manifest(&f.source)), source);
        for (p, b, i) in history {
            assert_eq!((fs::read(&p).unwrap(), identity(&p)), (b.clone(), i));
            eprintln!(
                "HISTORY name={} identity={i:?} sha256={}",
                p.file_name().unwrap().to_string_lossy(),
                sha256(&b)
            );
        }
        assert_state(&f, ImportOperationState::FsVerified, 5).await;
        let intent = staged_path(&f).with_file_name("publish-intent.json");
        let checkpoint = staged_path(&f).with_file_name("fs-verified.json");
        let artifacts = [
            (fs::read(&intent).unwrap(), identity(&intent)),
            (fs::read(&checkpoint).unwrap(), identity(&checkpoint)),
        ];
        eprintln!(
            "NATIVE_PUBLISH folder={folder:?} before={physical:?} after={:?} source_unchanged=true candidate_absent=true manifest={} intent_sha256={} fs_sha256={} events=0..4 facts=0/0/0",
            identity(&target),
            f.operation.binding.source_manifest["files"],
            sha256(&artifacts[0].0),
            sha256(&artifacts[1].0)
        );
        eprintln!(
            "DURABLE_RECOVERY operation={} metadata={}",
            result.id, result.recovery_metadata
        );
        eprintln!(
            "UNCHANGED source_identity={:?} source_snapshot_sha256={} unrelated_identity={:?} unrelated_snapshot_sha256={}",
            source.0,
            sha256(&serde_json::to_vec(&source).unwrap()),
            unrelated.0,
            sha256(&serde_json::to_vec(&unrelated).unwrap())
        );
        assert_eq!(publish(&f).await.unwrap(), result);
        f.database.pool().close().await;
        let db = Database::connect_path(temp.path().join("promptdock.sqlite3"))
            .await
            .unwrap();
        let service = SkillHubService::new(db.pool().clone());
        let repo = SkillHubRepository::new(db.pool().clone());
        assert_eq!(
            publish_import(&service, &repo, &f.control_root, &result.id)
                .await
                .unwrap(),
            result
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            "ok"
        );
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(db.pool())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            (fs::read(&intent).unwrap(), identity(&intent)),
            artifacts[0]
        );
        assert_eq!(
            (fs::read(&checkpoint).unwrap(), identity(&checkpoint)),
            artifacts[1]
        );
    }
}

async fn with_options(
    f: &BackedUpFixture,
    options: PublishOptions,
) -> Result<ImportOperation, crate::domain::errors::AppError> {
    publish_import_with_options(
        &f.service,
        &f.repository,
        &f.control_root,
        &f.operation.id,
        options,
    )
    .await
}

#[tokio::test]
async fn process_exit_preserves_publish_evidence_for_restart() {
    use std::process::{Command, exit};

    const ROOT: &str = "PROMPTDOCK_TEST_PUBLISH_PROCESS_ROOT";
    const ID: &str = "PROMPTDOCK_TEST_PUBLISH_PROCESS_ID";
    const POINT: &str = "PROMPTDOCK_TEST_PUBLISH_PROCESS_POINT";
    const INTERRUPTED: i32 = 77;

    if let Some(root) = std::env::var_os(ROOT) {
        let root = PathBuf::from(root);
        let database = Database::connect_path(root.join("promptdock.sqlite3"))
            .await
            .unwrap();
        let service = SkillHubService::new(database.pool().clone());
        let repository = SkillHubRepository::new(database.pool().clone());
        let control = root.join("controls/control");
        let id = std::env::var(ID).unwrap();
        let point = std::env::var(POINT).unwrap();
        let stop = Box::new(|| exit(INTERRUPTED));
        if point == "index" {
            publish_import(&service, &repository, &control, &id)
                .await
                .unwrap();
            let result =
                commit_published_import_after_read(&service, &repository, &control, &id, stop)
                    .await;
            panic!("index commit returned before the process interruption: {result:?}");
        }
        let mut options = PublishOptions::default();
        match point.as_str() {
            "intent" => options.after_intent = Some(stop),
            "rename" => options.after_rename = Some(stop),
            "checkpoint" => options.after_checkpoint = Some(stop),
            point => panic!("unknown interruption point {point}"),
        }
        let result =
            publish_import_with_options(&service, &repository, &control, &id, options).await;
        panic!("publisher returned before the process interruption: {result:?}");
    }

    let (_, module) = module_path!().split_once("::").unwrap();
    let test_name = format!("{module}::process_exit_preserves_publish_evidence_for_restart");
    for (point, moved, verified) in [
        ("intent", false, false),
        ("rename", true, false),
        ("checkpoint", true, true),
        ("index", true, true),
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let id = &f.operation.id;
        let candidate = candidate_path(&f, &f.operation);
        let expected_identity = identity(&candidate);
        let expected_manifest = tree_manifest(&candidate);
        let target = f.library.join("new-skill");
        let historical_events = f.repository.list_import_operation_events(id).await.unwrap();
        assert_eq!(historical_events.len(), 4);
        let historical_files = || {
            ["journal.json", "staged.json", "switching.json"].map(|name| {
                let path = artifact(&f, name);
                (identity(&path), fs::read(path).unwrap())
            })
        };
        let history = historical_files();
        f.database.pool().close().await;

        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture"])
            .env(ROOT, temp.path())
            .env(ID, id)
            .env(POINT, point)
            .output()
            .unwrap();
        assert_eq!(
            child.status.code(),
            Some(INTERRUPTED),
            "{point}: {}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(artifact(&f, "publish-intent.json").is_file());
        assert_eq!(artifact(&f, "fs-verified.json").is_file(), verified);
        assert_eq!(candidate.is_dir(), !moved);
        assert_eq!(target.is_dir(), moved);
        let location = if moved { &target } else { &candidate };
        assert_eq!(identity(location), expected_identity);
        assert_eq!(tree_manifest(location), expected_manifest);
        assert_eq!(historical_files(), history);

        let db = Database::connect_path(temp.path().join("promptdock.sqlite3"))
            .await
            .unwrap();
        let service = SkillHubService::new(db.pool().clone());
        let repo = SkillHubRepository::new(db.pool().clone());
        let operation = repo.get_import_operation(id).await.unwrap().unwrap();
        let events = repo.list_import_operation_events(id).await.unwrap();
        if point == "index" {
            assert_eq!(operation.state, ImportOperationState::FsVerified);
            assert_eq!(events.len(), 5);
            assert_eq!(events[4].code, "IMPORT_FS_VERIFIED");
        } else {
            assert_eq!(operation, f.operation);
            assert_eq!(events.len(), 4);
        }
        assert_eq!(&events[..historical_events.len()], &historical_events);
        let read_index_counts = || {
            sqlx::query_as::<_, (i64, i64, i64)>(
                "SELECT (SELECT COUNT(*) FROM sh_skills), \
                        (SELECT COUNT(*) FROM sh_skill_revisions), \
                        (SELECT COUNT(*) FROM sh_skill_files)",
            )
            .fetch_one(db.pool())
        };
        assert_eq!(read_index_counts().await.unwrap(), (0, 0, 0));
        let report = recover_interrupted_imports(&service, &repo, &f.control_root)
            .await
            .unwrap();
        assert_eq!(report.len(), 1);
        if moved {
            assert_eq!(report[0].outcome, RecoveryOutcome::Completed);
            assert_eq!(identity(&target), expected_identity);
            assert_eq!(tree_manifest(&target), expected_manifest);
            let settled = repo.get_import_operation(id).await.unwrap().unwrap();
            assert_eq!(settled.state, ImportOperationState::CleanupDone);
            let recovered_events = repo.list_import_operation_events(id).await.unwrap();
            assert_eq!(recovered_events.len(), 7);
            assert_eq!(&recovered_events[..events.len()], &events);
            assert_eq!(recovered_events[5].code, "IMPORT_DB_COMMITTED");
            assert_eq!(recovered_events[6].code, "IMPORT_CLEANUP_DONE");
            assert_eq!(read_index_counts().await.unwrap(), (1, 1, 3));
        } else {
            assert_eq!(report[0].outcome, RecoveryOutcome::AwaitingConfirmation);
            assert!(!target.exists());
            assert_eq!(identity(&candidate), expected_identity);
            assert_eq!(repo.list_import_operation_events(id).await.unwrap(), events);
            assert_eq!(read_index_counts().await.unwrap(), (0, 0, 0));
        }
        assert_eq!(historical_files(), history);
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
    }
}

fn artifact(f: &BackedUpFixture, name: &str) -> PathBuf {
    staged_path(f).with_file_name(name)
}

#[tokio::test]
async fn interruptions_reopen_switching_and_event_failure_rolls_back_then_retries() {
    for fault in [
        PublishFault::AfterIntent,
        PublishFault::AfterRename,
        PublishFault::AfterParentSync,
        PublishFault::BeforeCheckpoint,
        PublishFault::BeforeDb,
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let candidate = candidate_path(&f, &f.operation);
        let physical = identity(&candidate);
        let source = tree_manifest(&f.source);
        assert!(
            with_options(
                &f,
                PublishOptions {
                    fault: Some(fault),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert_state(&f, ImportOperationState::Switching, 4).await;
        let intent = (
            fs::read(artifact(&f, "publish-intent.json")).unwrap(),
            identity(&artifact(&f, "publish-intent.json")),
        );
        f.database.pool().close().await;
        let db = Database::connect_path(temp.path().join("promptdock.sqlite3"))
            .await
            .unwrap();
        let s = SkillHubService::new(db.pool().clone());
        let r = SkillHubRepository::new(db.pool().clone());
        let op = publish_import(&s, &r, &f.control_root, &f.operation.id)
            .await
            .unwrap();
        assert_eq!(op.state, ImportOperationState::FsVerified);
        assert_eq!(identity(&f.library.join("new-skill")), physical);
        assert_eq!(tree_manifest(&f.source), source);
        assert_eq!(
            (
                fs::read(artifact(&f, "publish-intent.json")).unwrap(),
                identity(&artifact(&f, "publish-intent.json"))
            ),
            intent
        );
        assert_eq!(
            r.list_import_operation_events(&op.id).await.unwrap().len(),
            5
        );
        assert_eq!(
            sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
                .fetch_one(db.pool())
                .await
                .unwrap(),
            "ok"
        );
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(db.pool())
                .await
                .unwrap()
                .is_empty()
        );
        eprintln!(
            "REOPEN_SWITCHING fault={fault:?} target_identity={physical:?} event4=1 integrity=ok fk=0"
        );
    }
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    sqlx::query("CREATE TRIGGER fail_publish BEFORE INSERT ON sh_import_operation_events WHEN NEW.sequence=4 BEGIN SELECT RAISE(FAIL,'injected'); END").execute(f.database.pool()).await.unwrap();
    assert_eq!(publish(&f).await.unwrap_err().code(), "DATABASE_ERROR");
    assert_state(&f, ImportOperationState::Switching, 4).await;
    let p = artifact(&f, "fs-verified.json");
    let before = (fs::read(&p).unwrap(), identity(&p));
    sqlx::query("DROP TRIGGER fail_publish")
        .execute(f.database.pool())
        .await
        .unwrap();
    publish(&f).await.unwrap();
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
    assert_eq!((fs::read(&p).unwrap(), identity(&p)), before);
}

#[tokio::test]
async fn occupied_targets_before_and_at_rename_boundary_are_never_clobbered() {
    for after in [false, true] {
        for kind in ["empty", "same-content", "file", "dangling"] {
            let temp = tempdir().unwrap();
            let f = backed_up_fixture(temp.path()).await;
            let target = f.library.join("new-skill");
            let candidate = candidate_path(&f, &f.operation);
            let source = f.source.clone();
            let t = target.clone();
            let saved = Arc::new(Mutex::new(None));
            let output = saved.clone();
            let action = move || {
                match kind {
                    "file" => fs::write(&t, "external").unwrap(),
                    "dangling" => std::os::unix::fs::symlink("missing", &t).unwrap(),
                    _ => {
                        fs::create_dir(&t).unwrap();
                        if kind == "same-content" {
                            fs::create_dir(t.join("references")).unwrap();
                            for name in ["SKILL.md", "references/info.txt", "references/tool.sh"] {
                                fs::copy(source.join(name), t.join(name)).unwrap();
                            }
                        }
                    }
                }
                *output.lock().unwrap() = Some(identity(&t));
            };
            let options = if after {
                PublishOptions {
                    before_rename: Some(Box::new(action)),
                    ..Default::default()
                }
            } else {
                action();
                PublishOptions::default()
            };
            assert!(
                with_options(&f, options).await.is_err(),
                "{kind} after={after}"
            );
            assert_eq!(identity(&target), saved.lock().unwrap().unwrap());
            assert!(candidate.is_dir());
            if kind == "file" {
                assert_eq!(fs::read(&target).unwrap(), b"external");
            }
            if kind == "dangling" {
                assert_eq!(fs::read_link(&target).unwrap(), Path::new("missing"));
            }
            assert_state(&f, ImportOperationState::Switching, 4).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_same_operation_converges_on_one_directory_checkpoint_and_event() {
    for _ in 0..12 {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let physical = identity(&candidate_path(&f, &f.operation));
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
                publish_import_with_options(
                    &s,
                    &r,
                    &c,
                    &id,
                    PublishOptions {
                        intent_barrier: Some(b.clone()),
                        before_rename: Some(Box::new(move || {
                            b.wait();
                        })),
                        ..Default::default()
                    },
                )
                .await
            }));
        }
        let a = tasks.remove(0).await.unwrap().unwrap();
        let b = tasks.remove(0).await.unwrap().unwrap();
        assert_eq!(a, b);
        assert_eq!(identity(&f.library.join("new-skill")), physical);
        assert_state(&f, ImportOperationState::FsVerified, 5).await;
        assert_eq!(
            fs::read_dir(artifact(&f, "journal.json").parent().unwrap())
                .unwrap()
                .count(),
            5
        );
    }
}

#[tokio::test]
async fn corrupted_candidates_chains_and_parent_swaps_fail_closed() {
    for kind in [
        "missing",
        "extra",
        "content",
        "exec",
        "file-link",
        "dir-link",
        "parent-swap",
        "staged",
        "switching",
        "journal",
        "recovery",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let candidate = candidate_path(&f, &f.operation);
        let sentinel = temp.path().join("sentinel");
        fs::write(&sentinel, "outside").unwrap();
        let si = identity(&sentinel);
        match kind {
            "missing" => fs::remove_file(candidate.join("SKILL.md")).unwrap(),
            "extra" => fs::write(candidate.join("extra"), "x").unwrap(),
            "content" => fs::write(candidate.join("SKILL.md"), "x").unwrap(),
            "exec" => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    candidate.join("SKILL.md"),
                    fs::Permissions::from_mode(0o755),
                )
                .unwrap();
            }
            "file-link" => {
                fs::remove_file(candidate.join("SKILL.md")).unwrap();
                std::os::unix::fs::symlink(&sentinel, candidate.join("SKILL.md")).unwrap();
            }
            "dir-link" => {
                fs::remove_dir_all(candidate.join("references")).unwrap();
                std::os::unix::fs::symlink(temp.path(), candidate.join("references")).unwrap();
            }
            "parent-swap" => {
                let p = candidate.parent().unwrap();
                fs::rename(p, p.with_extension("old")).unwrap();
                std::os::unix::fs::symlink(temp.path(), p).unwrap();
            }
            "recovery" => {
                sqlx::query(
                    "UPDATE sh_import_operations SET recovery_metadata_json='{}' WHERE id=?",
                )
                .bind(&f.operation.id)
                .execute(f.database.pool())
                .await
                .unwrap();
            }
            _ => fs::write(artifact(&f, &format!("{kind}.json")), b"{}").unwrap(),
        }
        assert!(publish(&f).await.is_err(), "{kind}");
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
        assert_eq!(
            (fs::read(&sentinel).unwrap(), identity(&sentinel)),
            (b"outside".to_vec(), si)
        );
    }
}

#[tokio::test]
async fn immutable_intent_and_fs_checkpoint_reject_malformed_unknown_wrong_binding_and_symlinks() {
    for file in ["publish-intent.json", "fs-verified.json"] {
        for kind in [
            "malformed",
            "unknown",
            "different",
            "wrong-op",
            "wrong-chain",
            "wrong-hash",
            "symlink",
        ] {
            let temp = tempdir().unwrap();
            let f = backed_up_fixture(temp.path()).await;
            let fault = if file == "publish-intent.json" {
                PublishFault::AfterIntent
            } else {
                PublishFault::BeforeDb
            };
            assert!(
                with_options(
                    &f,
                    PublishOptions {
                        fault: Some(fault),
                        ..Default::default()
                    }
                )
                .await
                .is_err()
            );
            let path = artifact(&f, file);
            let bytes = fs::read(&path).unwrap();
            if kind == "symlink" {
                let outside = temp.path().join("outside");
                fs::write(&outside, &bytes).unwrap();
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(outside, &path).unwrap();
            } else {
                let bad = match kind {
                    "malformed" => b"{".to_vec(),
                    "different" => [bytes.as_slice(), b" "].concat(),
                    _ => {
                        let mut v: Value = serde_json::from_slice(&bytes).unwrap();
                        match kind {
                            "unknown" => v["unknown"] = json!(true),
                            "wrong-op" => {
                                v["operationId"] = json!(uuid::Uuid::new_v4().to_string())
                            }
                            "wrong-chain" => v["previous"]["path"] = json!("other"),
                            _ => v["previous"]["sha256"] = json!("0".repeat(64)),
                        };
                        serde_json::to_vec(&v).unwrap()
                    }
                };
                fs::write(&path, bad).unwrap();
            }
            let physical = identity(&path);
            let saved = fs::read(&path).unwrap();
            assert!(publish(&f).await.is_err(), "{file}/{kind}");
            assert_state(&f, ImportOperationState::Switching, 4).await;
            assert_eq!(
                (fs::read(&path).unwrap(), identity(&path)),
                (saved, physical)
            );
        }
    }
}

#[tokio::test]
async fn ownership_table_and_post_publish_mutation_never_adopt_unknown_targets() {
    for kind in [
        "both",
        "neither",
        "different-identity",
        "changed",
        "replaced-after-db",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let candidate = candidate_path(&f, &f.operation);
        let target = f.library.join("new-skill");
        if kind == "replaced-after-db" {
            publish(&f).await.unwrap();
        } else {
            assert!(
                with_options(
                    &f,
                    PublishOptions {
                        fault: Some(PublishFault::AfterRename),
                        ..Default::default()
                    }
                )
                .await
                .is_err()
            );
        }
        match kind {
            "both" => fs::create_dir(&candidate).unwrap(),
            "neither" => fs::remove_dir_all(&target).unwrap(),
            "changed" => fs::write(target.join("SKILL.md"), "changed").unwrap(),
            _ => {
                fs::rename(&target, temp.path().join("original-target")).unwrap();
                fs::create_dir(&target).unwrap();
                fs::create_dir(target.join("references")).unwrap();
                for n in ["SKILL.md", "references/info.txt", "references/tool.sh"] {
                    fs::copy(f.source.join(n), target.join(n)).unwrap();
                }
            }
        }
        assert!(publish(&f).await.is_err(), "{kind}");
        assert_state(
            &f,
            if kind == "replaced-after-db" {
                ImportOperationState::FsVerified
            } else {
                ImportOperationState::Switching
            },
            if kind == "replaced-after-db" { 5 } else { 4 },
        )
        .await;
    }
}

#[tokio::test]
async fn stale_source_baseline_library_ids_and_library_identity_prevent_first_move() {
    for kind in ["source", "baseline", "library-id", "library-identity"] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        match kind {
            "source" => fs::write(f.source.join("SKILL.md"), "changed").unwrap(),
            "baseline" => {
                fs::create_dir(f.library.join("unindexed")).unwrap();
            }
            "library-id" => {
                let other = temp.path().join("other");
                fs::create_dir(&other).unwrap();
                f.service
                    .configure_library(other.to_str().unwrap().into())
                    .await
                    .unwrap();
            }
            _ => {
                fs::rename(&f.library, temp.path().join("old-library")).unwrap();
                fs::create_dir(&f.library).unwrap();
            }
        }
        assert!(publish(&f).await.is_err(), "{kind}");
        assert!(candidate_path(&f, &f.operation).is_dir());
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn exdev_and_unsupported_rename_errors_have_no_copy_fallback() {
    for fault in [PublishFault::Exdev, PublishFault::Unsupported] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let candidate = candidate_path(&f, &f.operation);
        let before = (identity(&candidate), tree_manifest(&candidate));
        assert_eq!(
            with_options(
                &f,
                PublishOptions {
                    fault: Some(fault),
                    ..Default::default()
                }
            )
            .await
            .unwrap_err()
            .code(),
            "IMPORT_PUBLISH_UNSUPPORTED"
        );
        assert_eq!((identity(&candidate), tree_manifest(&candidate)), before);
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn invalid_ids_states_kind_and_recovery_do_not_mutate_files_or_append_events() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    for id in ["../escape".to_string(), f.operation.id.to_uppercase()] {
        assert!(
            publish_import(&f.service, &f.repository, &f.control_root, &id)
                .await
                .is_err()
        );
    }
    for state in [
        "prepared",
        "backed_up",
        "staged",
        "db_committed",
        "cleanup_done",
        "recovery_required",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        sqlx::query("UPDATE sh_import_operations SET state=?, recovery_from_state=?,finished_at=?,error_code=?,error_summary=? WHERE id=?")
            .bind(state).bind((state=="recovery_required").then_some("switching")).bind((state=="cleanup_done").then_some(1_i64)).bind((state=="recovery_required").then_some("INJECTED")).bind((state=="recovery_required").then_some("injected")).bind(&f.operation.id).execute(f.database.pool()).await.unwrap();
        let before = tree_manifest(&f.control_root);
        assert!(publish(&f).await.is_err());
        assert_eq!(tree_manifest(&f.control_root), before);
        assert_eq!(
            f.repository
                .list_import_operation_events(&f.operation.id)
                .await
                .unwrap()
                .len(),
            4
        );
    }
    for field in [
        "lastCompletedState",
        "journalSha256",
        "stagingPath",
        "switchingCheckpointSha256",
        "unknown",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        publish(&f).await.unwrap();
        let mut recovery = f
            .repository
            .get_import_operation(&f.operation.id)
            .await
            .unwrap()
            .unwrap()
            .recovery_metadata;
        recovery[field] = json!("wrong");
        sqlx::query("UPDATE sh_import_operations SET recovery_metadata_json=? WHERE id=?")
            .bind(recovery.to_string())
            .bind(&f.operation.id)
            .execute(f.database.pool())
            .await
            .unwrap();
        assert!(publish(&f).await.is_err());
        assert_state(&f, ImportOperationState::FsVerified, 5).await;
    }
}

#[tokio::test]
async fn source_chain_and_intent_changes_at_rename_boundary_stop_before_moving() {
    for kind in [
        "source",
        "journal.json",
        "staged.json",
        "switching.json",
        "publish-intent.json",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let path = if kind == "source" {
            f.source.join("SKILL.md")
        } else {
            artifact(&f, kind)
        };
        assert!(
            with_options(
                &f,
                PublishOptions {
                    before_rename: Some(Box::new(move || fs::write(path, b"tampered").unwrap())),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert!(
            candidate_path(&f, &f.operation).is_dir(),
            "{kind} must be checked before rename"
        );
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn unrelated_directory_added_at_rename_boundary_rejects_frozen_baseline() {
    assert_directory_addition_rejects_frozen_baseline(false).await;
}

#[tokio::test]
async fn existing_skill_changed_at_rename_boundary_rejects_frozen_baseline() {
    assert_existing_skill_change_rejects_frozen_baseline(false).await;
}

#[tokio::test]
async fn unrelated_directory_added_before_final_rechecks_rejects_frozen_baseline() {
    assert_directory_addition_rejects_frozen_baseline(true).await;
}

#[tokio::test]
async fn existing_skill_changed_before_final_rechecks_rejects_frozen_baseline() {
    assert_existing_skill_change_rejects_frozen_baseline(true).await;
}

fn baseline_change_options(
    before_final_rechecks: bool,
    change: impl FnOnce() + Send + 'static,
) -> PublishOptions {
    let mut options = PublishOptions::default();
    if before_final_rechecks {
        options.before_final_rechecks = Some(Box::new(change));
    } else {
        options.before_rename = Some(Box::new(change));
    }
    options
}

async fn assert_directory_addition_rejects_frozen_baseline(before_final_rechecks: bool) {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let unrelated = f.library.join("unindexed");
    let path = unrelated.clone();
    let options =
        baseline_change_options(before_final_rechecks, move || fs::create_dir(path).unwrap());
    assert_stale_baseline_at_rename(&f, options).await;
    assert!(unrelated.is_dir());
}

async fn assert_existing_skill_change_rejects_frozen_baseline(before_final_rechecks: bool) {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture_with_folder(temp.path(), "new-skill", "private-key", |library| {
        let existing = library.join("existing-skill");
        fs::create_dir(&existing).unwrap();
        fs::write(
            existing.join("SKILL.md"),
            "---\nname: Existing Skill\ndescription: Central content\n---\noriginal body",
        )
        .unwrap();
    })
    .await;
    let path = f.library.join("existing-skill/SKILL.md");
    let updated = "---\nname: Existing Skill\ndescription: Central content\n---\nupdated body";
    let changed = path.clone();
    let options = baseline_change_options(before_final_rechecks, move || {
        fs::write(changed, updated).unwrap()
    });
    assert_stale_baseline_at_rename(&f, options).await;
    assert_eq!(fs::read_to_string(path).unwrap(), updated);
}

async fn assert_stale_baseline_at_rename(f: &BackedUpFixture, options: PublishOptions) {
    assert!(
        with_options(
            f,
            PublishOptions {
                fault: Some(PublishFault::AfterIntent),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    let evidence = [
        "journal.json",
        "staged.json",
        "switching.json",
        "publish-intent.json",
    ]
    .map(|name| {
        let path = artifact(f, name);
        (fs::read(&path).unwrap(), identity(&path), path)
    });
    let candidate = candidate_path(f, &f.operation);
    let snapshot = (identity(&candidate), tree_manifest(&candidate));
    let events = f
        .repository
        .list_import_operation_events(&f.operation.id)
        .await
        .unwrap();
    let result = with_options(f, options).await;
    let actual = f
        .repository
        .get_import_operation(&f.operation.id)
        .await
        .unwrap()
        .unwrap();
    let actual_events = f
        .repository
        .list_import_operation_events(&f.operation.id)
        .await
        .unwrap();
    let target = f.library.join("new-skill");
    let checkpoint = artifact(f, "fs-verified.json");
    eprintln!(
        "BASELINE_RACE state={:?} events={} candidate={} target={} checkpoint={}",
        actual.state,
        actual_events.len(),
        candidate.exists(),
        target.exists(),
        checkpoint.exists(),
    );
    assert_eq!(
        result
            .as_ref()
            .map(|op| op.state)
            .map_err(|error| error.code()),
        Err("BASE_STALE")
    );
    assert_eq!((identity(&candidate), tree_manifest(&candidate)), snapshot);
    for (bytes, inode, path) in evidence {
        assert_eq!((fs::read(&path).unwrap(), identity(&path)), (bytes, inode));
    }
    assert_eq!(actual, f.operation);
    assert_eq!(actual_events, events);
    assert!(!target.exists());
    assert!(!checkpoint.exists());
    assert_state(f, ImportOperationState::Switching, 4).await;
}

#[tokio::test]
async fn intent_durability_is_followed_by_fresh_source_baseline_and_parent_checks() {
    for kind in [
        "source",
        "baseline",
        "candidate-parent",
        "library-root",
        "control-root",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let path = match kind {
            "source" => f.source.join("SKILL.md"),
            "baseline" => f.library.join("unexpected"),
            "candidate-parent" => candidate_path(&f, &f.operation)
                .parent()
                .unwrap()
                .to_path_buf(),
            "library-root" => f.library.clone(),
            _ => f.control_root.clone(),
        };
        let moved = path.with_extension("moved");
        assert!(
            with_options(
                &f,
                PublishOptions {
                    after_intent: Some(Box::new(move || {
                        match kind {
                            "source" => fs::write(path, b"stale").unwrap(),
                            "baseline" => fs::create_dir(path).unwrap(),
                            _ => {
                                fs::rename(&path, &moved).unwrap();
                                std::os::unix::fs::symlink(&moved, &path).unwrap();
                            }
                        }
                    })),
                    ..Default::default()
                }
            )
            .await
            .is_err(),
            "{kind}"
        );
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn immutable_publication_io_failures_retry_without_losing_evidence() {
    use crate::skill_hub::import_persistence::ImmutablePublishFault;
    for file in ["publish-intent.json", "fs-verified.json"] {
        for fault in [
            ImmutablePublishFault::Write,
            ImmutablePublishFault::Publish,
            ImmutablePublishFault::ReadBack,
        ] {
            let temp = tempdir().unwrap();
            let f = backed_up_fixture(temp.path()).await;
            assert!(
                with_options(
                    &f,
                    PublishOptions {
                        immutable_fault: Some((file, fault)),
                        ..Default::default()
                    }
                )
                .await
                .is_err()
            );
            assert_state(&f, ImportOperationState::Switching, 4).await;
            publish(&f).await.unwrap();
            assert_state(&f, ImportOperationState::FsVerified, 5).await;
        }
    }
}

#[tokio::test]
async fn immutable_symlink_race_winners_and_post_checkpoint_mutations_are_preserved() {
    for file in ["publish-intent.json", "fs-verified.json"] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let sentinel = temp.path().join("sentinel");
        fs::write(&sentinel, "outside").unwrap();
        let before = (identity(&sentinel), fs::read(&sentinel).unwrap());
        let target = artifact(&f, file);
        let outside = sentinel.clone();
        assert!(
            with_options(
                &f,
                PublishOptions {
                    before_immutable: Some((
                        file,
                        Box::new(move || std::os::unix::fs::symlink(outside, target).unwrap())
                    )),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert!(
            fs::symlink_metadata(artifact(&f, file))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!((identity(&sentinel), fs::read(&sentinel).unwrap()), before);
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
    for kind in [
        "fs-verified.json",
        "publish-intent.json",
        "target",
        "library",
    ] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let path = match kind {
            "target" => f.library.join("new-skill/SKILL.md"),
            "library" => f.library.clone(),
            _ => artifact(&f, kind),
        };
        assert!(
            with_options(
                &f,
                PublishOptions {
                    after_checkpoint: Some(Box::new(move || {
                        if kind == "library" {
                            fs::rename(&path, path.with_extension("old")).unwrap();
                            fs::create_dir(path).unwrap();
                        } else {
                            fs::write(path, "changed").unwrap();
                        }
                    })),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_loser_rechecks_ownership_when_candidate_moves_before_its_last_open() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let barrier = Arc::new(Barrier::new(2));
    let (tx, rx) = std::sync::mpsc::channel();
    let rx = Arc::new(Mutex::new(rx));
    let mut tasks = Vec::new();
    for loser in [false, true] {
        let (s, r, c, id, b) = (
            f.service.clone(),
            f.repository.clone(),
            f.control_root.clone(),
            f.operation.id.clone(),
            barrier.clone(),
        );
        let hook: Box<dyn FnOnce() + Send> = if loser {
            let rx = rx.clone();
            Box::new(move || {
                b.wait();
                rx.lock().unwrap().recv().unwrap();
            })
        } else {
            Box::new(move || {
                b.wait();
            })
        };
        let done = (!loser).then(|| tx.clone());
        tasks.push(tokio::spawn(async move {
            let result = publish_import_with_options(
                &s,
                &r,
                &c,
                &id,
                PublishOptions {
                    before_rename: Some(hook),
                    ..Default::default()
                },
            )
            .await;
            if let Some(tx) = done {
                tx.send(()).unwrap();
            }
            result
        }));
    }
    let a = tasks.remove(0).await.unwrap().unwrap();
    let b = tasks.remove(0).await.unwrap().unwrap();
    assert_eq!(a, b);
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
}

#[tokio::test]
async fn ancestor_symlink_swap_to_the_same_physical_root_is_rejected() {
    for kind in ["source", "library", "control"] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let parent = match kind {
            "source" => f.source.parent().unwrap(),
            "library" => f.library.parent().unwrap(),
            _ => f.control_root.parent().unwrap(),
        }
        .to_path_buf();
        let moved = parent.with_extension("moved");
        let original = parent.clone();
        let options = PublishOptions {
            after_intent: Some(Box::new(move || {
                fs::rename(&parent, &moved).unwrap();
                std::os::unix::fs::symlink(&moved, &parent).unwrap();
            })),
            ..Default::default()
        };
        assert!(
            with_options(&f, options).await.is_err(),
            "same-identity ancestor swap {kind}"
        );
        assert!(candidate_path(&f, &f.operation).is_dir());
        assert!(!f.library.join("new-skill").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
        // Restore the test fixture's namespace before TempDir cleanup; production never cleans it.
        fs::remove_file(&original).unwrap();
        fs::rename(original.with_extension("moved"), original).unwrap();
    }
}

#[tokio::test]
async fn staged_content_change_during_final_baseline_does_not_publish() {
    assert_changed_publish_input_stays_staged(|f| {
        candidate_path(f, &f.operation).join("references/info.txt")
    })
    .await;
}

#[tokio::test]
async fn journal_change_during_final_baseline_does_not_publish() {
    assert_changed_publish_input_stays_staged(|f| artifact(f, "journal.json")).await;
}

async fn assert_changed_publish_input_stays_staged(file: impl FnOnce(&BackedUpFixture) -> PathBuf) {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let candidate = candidate_path(&f, &f.operation);
    let candidate_identity = identity(&candidate);
    let original_events = f
        .repository
        .list_import_operation_events(&f.operation.id)
        .await
        .unwrap();
    let file = file(&f);
    let mut changed = fs::read(&file).unwrap();
    changed[0] ^= 1;
    let write_path = file.clone();
    let write_bytes = changed.clone();
    let result = with_options(
        &f,
        PublishOptions {
            after_staged_check: Some(Box::new(move || {
                fs::write(write_path, write_bytes).unwrap()
            })),
            ..Default::default()
        },
    )
    .await;
    let op = f
        .repository
        .get_import_operation(&f.operation.id)
        .await
        .unwrap()
        .unwrap();
    let events = f
        .repository
        .list_import_operation_events(&op.id)
        .await
        .unwrap();
    let target = f.library.join("new-skill");
    eprintln!(
        "result={:?} target={} candidate={} checkpoint={} state={:?} events={}",
        result.as_ref().map(|o| o.state).map_err(|e| e.code()),
        target.is_dir(),
        candidate.is_dir(),
        artifact(&f, "fs-verified.json").is_file(),
        op.state,
        events.len()
    );
    assert_eq!(
        result.as_ref().map(|o| o.state).map_err(|e| e.code()),
        Err("IMPORT_PUBLISH_INVALID")
    );
    assert!(
        !target.exists(),
        "changed input must be detected before publication"
    );
    assert!(!artifact(&f, "fs-verified.json").exists());
    assert_eq!(identity(&candidate), candidate_identity);
    assert_eq!(fs::read(file).unwrap(), changed);
    assert_eq!(op, f.operation);
    assert_eq!(events, original_events);
    assert_state(&f, ImportOperationState::Switching, 4).await;
}

#[tokio::test]
async fn verified_import_index_and_state_roll_back_if_commit_event_fails() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    assert_eq!(verified.state, ImportOperationState::FsVerified);
    let pool = f.database.pool();
    sqlx::query("CREATE TRIGGER reject_db_committed BEFORE INSERT ON sh_import_operation_events WHEN NEW.to_state = 'db_committed' BEGIN SELECT RAISE(FAIL, 'test failure'); END")
        .execute(pool).await.unwrap();
    let commit =
        || commit_published_import(&f.service, &f.repository, &f.control_root, &verified.id);
    assert!(commit().await.is_err());
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
    sqlx::query("DROP TRIGGER reject_db_committed")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER ignore_db_committed BEFORE INSERT ON sh_import_operation_events WHEN NEW.to_state = 'db_committed' BEGIN SELECT RAISE(IGNORE); END")
        .execute(pool).await.unwrap();
    assert!(commit().await.is_err());
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
    sqlx::query("DROP TRIGGER ignore_db_committed")
        .execute(pool)
        .await
        .unwrap();
    let (first, second) = tokio::join!(commit(), commit());
    let committed = first.unwrap();
    assert_eq!(committed, second.unwrap());
    assert_eq!(committed.state, ImportOperationState::DbCommitted);
    let events = f
        .repository
        .list_import_operation_events(&verified.id)
        .await
        .unwrap();
    assert_eq!(events.len(), 6);
    assert_eq!(events[5].sequence, 5);
    assert_eq!(events[5].code, "IMPORT_DB_COMMITTED");
    let facts: (String, String, String, i64) = sqlx::query_as(
        "SELECT s.folder, s.name, r.manifest_hash, COUNT(f.relative_path)
         FROM sh_skills s JOIN sh_skill_revisions r ON r.id = s.current_revision_id
         JOIN sh_skill_files f ON f.revision_id = r.id GROUP BY s.id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(
        facts,
        (
            "new-skill".into(),
            "Staged Checkpoint".into(),
            verified.binding.source_manifest_hash.clone(),
            3
        )
    );
    assert_eq!(commit().await.unwrap(), committed);
    pool.close().await;
    let database = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repository = SkillHubRepository::new(database.pool().clone());
    let service = SkillHubService::new(database.pool().clone());
    assert_eq!(
        commit_published_import(&service, &repository, &f.control_root, &verified.id)
            .await
            .unwrap(),
        committed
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

#[tokio::test]
async fn verified_import_index_rejects_changed_target_or_checkpoint() {
    for artifact_name in ["target", "fs-verified.json"] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
            .await
            .unwrap();
        let path = if artifact_name == "target" {
            f.library.join("new-skill/references/info.txt")
        } else {
            artifact(&f, artifact_name)
        };
        fs::write(&path, "changed after publication").unwrap();
        assert!(
            commit_published_import(&f.service, &f.repository, &f.control_root, &verified.id)
                .await
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "changed after publication"
        );
        assert_state(&f, ImportOperationState::FsVerified, 5).await;
    }
}

#[tokio::test]
async fn verified_import_index_preserves_an_existing_index_conflict() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    f.service.scan_library().await.unwrap();
    let db = f.database.pool();
    let rows = || {
        sqlx::query_as::<_, (String, String, i64)>(
            "SELECT id, current_revision_id, updated_at FROM sh_skills WHERE folder = 'new-skill'",
        )
        .fetch_all(db)
    };
    let before = rows().await.unwrap();
    assert_eq!(before.len(), 1);
    let result =
        commit_published_import(&f.service, &f.repository, &f.control_root, &verified.id).await;
    assert_eq!(
        result.as_ref().map(|op| op.state).map_err(|e| e.code()),
        Err("IMPORT_INDEX_CONFLICT")
    );
    assert_eq!(rows().await.unwrap(), before);
    assert_eq!(
        f.repository
            .get_import_operation(&verified.id)
            .await
            .unwrap(),
        Some(verified.clone())
    );
    assert_eq!(
        f.repository
            .list_import_operation_events(&verified.id)
            .await
            .unwrap()
            .len(),
        5
    );
}

#[tokio::test]
async fn verified_import_index_rechecks_target_after_read_before_commit() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    let target = f.library.join("new-skill/references/info.txt");
    let original = fs::read(&target).unwrap();
    let mut changed = original.clone();
    changed[0] ^= 1;
    let result = commit_published_import_after_read(
        &f.service,
        &f.repository,
        &f.control_root,
        &verified.id,
        || fs::write(&target, &changed).unwrap(),
    )
    .await;
    assert_eq!(
        result.as_ref().map(|op| op.state).map_err(|e| e.code()),
        Err("IMPORT_PUBLISH_INVALID")
    );
    assert_eq!(fs::read(&target).unwrap(), changed);
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
}

#[tokio::test]
async fn verified_import_index_rejects_same_name_in_another_indexed_folder() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    let db = f.database.pool();
    sqlx::query(
        "INSERT INTO sh_skills
        (id, library_id, folder, name, status, first_seen_at, last_seen_at, updated_at)
        VALUES ('other-indexed-id', ?, 'other-folder', 'STAGED CHECKPOINT', 'valid', 1, 1, 1)",
    )
    .bind(&verified.binding.library_id)
    .execute(db)
    .await
    .unwrap();
    let result =
        commit_published_import(&f.service, &f.repository, &f.control_root, &verified.id).await;
    assert_eq!(
        result.as_ref().map(|op| op.state).map_err(|e| e.code()),
        Err("IMPORT_INDEX_CONFLICT")
    );
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sh_skills")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(ids, ["other-indexed-id"]);
    assert_eq!(
        f.repository
            .get_import_operation(&verified.id)
            .await
            .unwrap(),
        Some(verified.clone())
    );
    assert_eq!(
        f.repository
            .list_import_operation_events(&verified.id)
            .await
            .unwrap()
            .len(),
        5
    );
}

#[tokio::test]
async fn verified_import_index_rejects_staging_entry_recreated_after_read() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let verified = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    let candidate = candidate_path(&f, &f.operation);
    let result = commit_published_import_after_read(
        &f.service,
        &f.repository,
        &f.control_root,
        &verified.id,
        || fs::create_dir(&candidate).unwrap(),
    )
    .await;
    assert_eq!(
        result.as_ref().map(|op| op.state).map_err(|e| e.code()),
        Err("IMPORT_TARGET_CONFLICT")
    );
    assert!(candidate.is_dir());
    assert!(f.library.join("new-skill").is_dir());
    assert_state(&f, ImportOperationState::FsVerified, 5).await;
}

#[tokio::test]
async fn finalized_import_preserves_unknown_staging_and_reuses_durable_checkpoint() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    let committed =
        commit_published_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
            .await
            .unwrap();
    let finalize =
        || finalize_published_import(&f.service, &f.repository, &f.control_root, &f.operation.id);
    let candidate = candidate_path(&f, &f.operation);
    let unknown = candidate.with_file_name("user-file");
    fs::write(&unknown, b"keep this").unwrap();
    assert!(finalize().await.is_err());
    assert_eq!(fs::read(&unknown).unwrap(), b"keep this");
    let checkpoint = artifact(&f, "cleanup-done.json");
    assert!(!checkpoint.exists());
    fs::remove_file(&unknown).unwrap();
    fs::write(&checkpoint, b"unknown checkpoint").unwrap();
    assert!(finalize().await.is_err());
    assert_eq!(fs::read(&checkpoint).unwrap(), b"unknown checkpoint");
    fs::remove_file(&checkpoint).unwrap();

    let pool = f.database.pool();
    sqlx::query("CREATE TRIGGER reject_cleanup BEFORE INSERT ON sh_import_operation_events WHEN NEW.to_state = 'cleanup_done' BEGIN SELECT RAISE(FAIL, 'test failure'); END")
        .execute(pool).await.unwrap();
    assert!(finalize().await.is_err());
    let evidence = (identity(&checkpoint), fs::read(&checkpoint).unwrap());
    assert_eq!(
        f.repository
            .get_import_operation(&committed.id)
            .await
            .unwrap(),
        Some(committed.clone())
    );
    assert_eq!(
        f.repository
            .list_import_operation_events(&committed.id)
            .await
            .unwrap()
            .len(),
        6
    );
    sqlx::query("DROP TRIGGER reject_cleanup")
        .execute(pool)
        .await
        .unwrap();
    pool.close().await;
    let database = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let repository = SkillHubRepository::new(database.pool().clone());
    let service = SkillHubService::new(database.pool().clone());
    let finalize =
        || finalize_published_import(&service, &repository, &f.control_root, &committed.id);
    let (a, b) = tokio::join!(finalize(), finalize());
    let done = a.unwrap();
    assert_eq!(done, b.unwrap());
    assert_eq!(done.state, ImportOperationState::CleanupDone);
    assert_eq!(finalize().await.unwrap(), done);
    assert_eq!(
        (identity(&checkpoint), fs::read(&checkpoint).unwrap()),
        evidence
    );
    assert!(f.library.join("new-skill/SKILL.md").is_file());
    assert!(!candidate.exists());
    let events = repository
        .list_import_operation_events(&done.id)
        .await
        .unwrap();
    assert_eq!(events.len(), 7);
    assert_eq!(events[6].code, "IMPORT_CLEANUP_DONE");
    let integrity: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(integrity, "ok");
}

#[tokio::test]
async fn finalized_import_rechecks_index_for_first_and_terminal_calls() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let id = &f.operation.id;
    publish_import(&f.service, &f.repository, &f.control_root, id)
        .await
        .unwrap();
    let committed = commit_published_import(&f.service, &f.repository, &f.control_root, id)
        .await
        .unwrap();
    let finalize = || finalize_published_import(&f.service, &f.repository, &f.control_root, id);
    let pool = f.database.pool();
    sqlx::query("UPDATE sh_skills SET description = 'changed index' WHERE folder = 'new-skill'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        finalize()
            .await
            .as_ref()
            .map(|op| op.state)
            .map_err(|e| e.code()),
        Err("IMPORT_INDEX_CONFLICT")
    );
    assert!(!artifact(&f, "cleanup-done.json").exists());
    assert_eq!(
        f.repository.get_import_operation(id).await.unwrap(),
        Some(committed)
    );
    assert_eq!(
        f.repository
            .list_import_operation_events(id)
            .await
            .unwrap()
            .len(),
        6
    );

    sqlx::query(
        "UPDATE sh_skills SET description = 'Private candidate' WHERE folder = 'new-skill'",
    )
    .execute(pool)
    .await
    .unwrap();
    let done = finalize().await.unwrap();
    assert_eq!(done.state, ImportOperationState::CleanupDone);
    sqlx::query("UPDATE sh_skills SET description = 'changed again' WHERE folder = 'new-skill'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        finalize()
            .await
            .as_ref()
            .map(|op| op.state)
            .map_err(|e| e.code()),
        Err("IMPORT_INDEX_CONFLICT")
    );
    assert_eq!(
        f.repository.get_import_operation(id).await.unwrap(),
        Some(done)
    );
    assert_eq!(
        f.repository
            .list_import_operation_events(id)
            .await
            .unwrap()
            .len(),
        7
    );
}

#[tokio::test]
async fn startup_recovery_resumes_owned_imports_and_isolates_conflicts_after_reopen() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let broken = publish_import(&f.service, &f.repository, &f.control_root, &f.operation.id)
        .await
        .unwrap();
    let marker = artifact(&f, "fs-verified.json");
    fs::write(&marker, b"unrecognized evidence").unwrap();

    let moved = add_switching_fixture(&f, "already-moved").await;
    let result = publish_import_with_options(
        &f.service,
        &f.repository,
        &f.control_root,
        &moved.id,
        PublishOptions {
            fault: Some(PublishFault::AfterRename),
            ..Default::default()
        },
    )
    .await;
    assert!(result.is_err());
    let target = f.library.join("already-moved");
    let physical = identity(&target);

    let verified = add_switching_fixture(&f, "already-verified").await;
    publish_import(&f.service, &f.repository, &f.control_root, &verified.id)
        .await
        .unwrap();

    let indexed = add_switching_fixture(&f, "already-indexed").await;
    publish_import(&f.service, &f.repository, &f.control_root, &indexed.id)
        .await
        .unwrap();
    commit_published_import(&f.service, &f.repository, &f.control_root, &indexed.id)
        .await
        .unwrap();
    let pool = f.database.pool();
    sqlx::query("CREATE TRIGGER recovery_cut BEFORE INSERT ON sh_import_operation_events WHEN NEW.to_state = 'cleanup_done' BEGIN SELECT RAISE(FAIL, 'test interruption'); END")
        .execute(pool).await.unwrap();
    assert!(
        finalize_published_import(&f.service, &f.repository, &f.control_root, &indexed.id)
            .await
            .is_err()
    );
    sqlx::query("DROP TRIGGER recovery_cut")
        .execute(pool)
        .await
        .unwrap();

    let pending = add_switching_fixture(&f, "not-moved").await;
    assert!(
        publish_import_with_options(
            &f.service,
            &f.repository,
            &f.control_root,
            &pending.id,
            PublishOptions {
                fault: Some(PublishFault::AfterIntent),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    let candidate = candidate_path(&f, &pending);
    let pending_tree = tree_manifest(&candidate);
    let pending_intent = f
        .control_root
        .join("skill_hub/journals")
        .join(&pending.id)
        .join("publish-intent.json");
    let intent_before = (
        identity(&pending_intent),
        fs::read(&pending_intent).unwrap(),
    );
    f.database.pool().close().await;
    let database = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    let repository = SkillHubRepository::new(database.pool().clone());
    let report = recover_interrupted_imports(&service, &repository, &f.control_root)
        .await
        .unwrap();
    let by_id = |id: &str| {
        report
            .iter()
            .find(|entry| entry.operation_id.as_deref() == Some(id))
            .map(|entry| (entry.outcome, entry.reason))
            .unwrap()
    };
    assert_eq!(
        by_id(&broken.id),
        (RecoveryOutcome::NeedsReview, Some("IMPORT_PUBLISH_INVALID"))
    );
    assert_eq!(by_id(&moved.id), (RecoveryOutcome::Completed, None));
    assert_eq!(by_id(&indexed.id), (RecoveryOutcome::Completed, None));
    assert_eq!(by_id(&verified.id), (RecoveryOutcome::Completed, None));
    assert_eq!(
        by_id(&pending.id),
        (
            RecoveryOutcome::AwaitingConfirmation,
            Some("IMPORT_AWAITING_MOVE")
        )
    );
    assert_eq!(identity(&target), physical);
    assert_eq!(fs::read(marker).unwrap(), b"unrecognized evidence");
    assert_eq!(tree_manifest(&candidate), pending_tree);
    assert_eq!(
        (
            identity(&pending_intent),
            fs::read(&pending_intent).unwrap()
        ),
        intent_before
    );
    assert!(!f.library.join("not-moved").exists());
    for (id, state, events) in [
        (&broken.id, ImportOperationState::RecoveryRequired, 6),
        (&moved.id, ImportOperationState::CleanupDone, 7),
        (&indexed.id, ImportOperationState::CleanupDone, 7),
        (&verified.id, ImportOperationState::CleanupDone, 7),
        (&pending.id, ImportOperationState::Switching, 4),
    ] {
        let op = repository.get_import_operation(id).await.unwrap().unwrap();
        assert_eq!(op.state, state);
        assert_eq!(
            repository
                .list_import_operation_events(id)
                .await
                .unwrap()
                .len(),
            events
        );
    }
    assert_eq!(
        repository.get_import_operation(&pending.id).await.unwrap(),
        Some(pending)
    );
    let repeat = recover_interrupted_imports(&service, &repository, &f.control_root)
        .await
        .unwrap();
    assert_eq!(repeat.len(), 1);
    assert_eq!(repeat[0].outcome, RecoveryOutcome::AwaitingConfirmation);
}

#[tokio::test]
async fn startup_recovery_never_repeats_a_first_move_or_recreates_a_missing_intent() {
    for lose_intent in [false, true] {
        let temp = tempdir().unwrap();
        let f = backed_up_fixture(temp.path()).await;
        assert!(
            with_options(
                &f,
                PublishOptions {
                    fault: Some(PublishFault::AfterRename),
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        let candidate = candidate_path(&f, &f.operation);
        let target = f.library.join("new-skill");
        let original = identity(&target);
        let intent = artifact(&f, "publish-intent.json");
        if lose_intent {
            fs::remove_file(&intent).unwrap();
        }
        let from = target.clone();
        let to = candidate.clone();
        let result = with_options(
            &f,
            PublishOptions {
                resume_only: true,
                after_intent: (!lose_intent).then(|| {
                    Box::new(move || fs::rename(from, to).unwrap()) as Box<dyn FnOnce() + Send>
                }),
                ..Default::default()
            },
        )
        .await;
        if lose_intent {
            assert!(result.is_err());
            assert!(!intent.exists());
            assert_eq!(identity(&target), original);
            assert!(!candidate.exists());
        } else {
            assert_eq!(
                result
                    .as_ref()
                    .map(|op| op.state)
                    .map_err(|error| error.code()),
                Err("IMPORT_AWAITING_MOVE")
            );
            assert_eq!(identity(&candidate), original);
            assert!(!target.exists());
        }
        assert!(!artifact(&f, "fs-verified.json").exists());
        assert_state(&f, ImportOperationState::Switching, 4).await;
    }
}

#[tokio::test]
async fn startup_recovery_continues_past_an_undecodable_operation_row() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let healthy = add_switching_fixture(&f, "healthy").await;
    publish_import(&f.service, &f.repository, &f.control_root, &healthy.id)
        .await
        .unwrap();
    sqlx::query("UPDATE sh_import_operations SET updated_at = 'invalid timestamp' WHERE id = ?")
        .bind(&f.operation.id)
        .execute(f.database.pool())
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO sh_import_operations
         (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash,
          source_manifest_json, library_id, library_identity, baseline_identity,
          baseline_hash, baseline_manifest_json, recovery_metadata_json, state,
          created_at, updated_at)
         SELECT x'6162', kind, 'bad-id-test', plan_hash, source_identity, source_manifest_hash,
          source_manifest_json, library_id, library_identity, baseline_identity,
          baseline_hash, baseline_manifest_json, recovery_metadata_json, state, 0, 0
         FROM sh_import_operations WHERE id = ?",
    )
    .bind(&f.operation.id)
    .execute(f.database.pool())
    .await
    .unwrap();
    let report = recover_interrupted_imports(&f.service, &f.repository, &f.control_root)
        .await
        .unwrap();
    assert!(report[0].operation_id.is_none());
    assert_eq!(report[0].outcome, RecoveryOutcome::RetryLater);
    assert_eq!(report[0].reason, Some("DATABASE_ERROR"));
    assert_eq!(
        report[1].operation_id.as_deref(),
        Some(f.operation.id.as_str())
    );
    assert_eq!(report[1].outcome, RecoveryOutcome::RetryLater);
    assert_eq!(report[1].reason, Some("DATABASE_ERROR"));
    assert_eq!(report[2].operation_id.as_deref(), Some(healthy.id.as_str()));
    assert_eq!(report[2].outcome, RecoveryOutcome::Completed);
}

#[tokio::test]
async fn confirm_new_import_requires_live_preview_and_is_idempotent() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let source_root = f.source.parent().unwrap();
    write_skill_named(source_root, "confirmed-skill");
    let source = source_root.join("confirmed-skill");
    let path = source.join("SKILL.md");
    let body = fs::read_to_string(&path)
        .unwrap()
        .replace("Staged Checkpoint", "Confirmed Skill");
    fs::write(path, body).unwrap();
    let plan = f
        .service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .unwrap();
    let store = Mutex::new(ImportPlanStore::default());
    let cancelled = store.lock().unwrap().insert(plan.clone()).token;
    assert!(store.lock().unwrap().cancel(&cancelled));
    let confirm = |token: &str, key: &str| {
        let token = token.to_owned();
        let key = key.to_owned();
        let f = &f;
        let store = &store;
        async move {
            confirm_new_import(
                store,
                &f.service,
                &f.repository,
                &f.control_root,
                &token,
                &key,
            )
            .await
        }
    };
    assert_eq!(
        confirm(&cancelled, "cancelled").await.unwrap_err().code(),
        "PLAN_EXPIRED"
    );
    let target = f.library.join("confirmed-skill");
    let pool = f.database.pool();
    let operation_count = || {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operations").fetch_one(pool)
    };
    assert!(!target.exists());
    assert_eq!(operation_count().await.unwrap(), 1);

    let stale = store.lock().unwrap().insert(plan.clone()).token;
    let changed = f.library.join("added-after-preview");
    fs::create_dir(&changed).unwrap();
    assert_eq!(
        confirm(&stale, "stale").await.unwrap_err().code(),
        "BASE_STALE"
    );
    assert!(!target.exists());
    assert_eq!(operation_count().await.unwrap(), 1);
    fs::remove_dir(changed).unwrap();

    let ready = f
        .service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .unwrap();
    let token = store.lock().unwrap().insert(ready.clone()).token;
    sqlx::query("CREATE TRIGGER interrupt_confirm BEFORE INSERT ON sh_import_operation_events WHEN NEW.to_state = 'backed_up' BEGIN SELECT RAISE(FAIL, 'test interruption'); END")
        .execute(pool).await.unwrap();
    assert!(confirm(&token, "confirmed").await.is_err());
    assert_eq!(operation_count().await.unwrap(), 2);
    sqlx::query("DROP TRIGGER interrupt_confirm")
        .execute(pool)
        .await
        .unwrap();
    let wrong = store.lock().unwrap().insert(ready).token;
    assert!(store.lock().unwrap().cancel(&wrong));
    assert_eq!(
        confirm(&wrong, "confirmed").await.unwrap_err().code(),
        "PLAN_EXPIRED"
    );
    assert!(!target.exists());
    let prepared: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sh_import_operations WHERE state = 'prepared'")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(prepared, 1);
    let done = confirm(&token, "confirmed").await.unwrap();
    assert_eq!(done.state, ImportOperationState::CleanupDone);
    assert_eq!(confirm(&token, "confirmed").await.unwrap(), done);
    assert_eq!(
        fs::read(target.join("SKILL.md")).unwrap(),
        fs::read(source.join("SKILL.md")).unwrap()
    );
    let events = f
        .repository
        .list_import_operation_events(&done.id)
        .await
        .unwrap();
    assert_eq!(events.len(), 7);
    assert_eq!(events[6].code, "IMPORT_CLEANUP_DONE");
    let rows: Vec<String> = sqlx::query_scalar("SELECT folder FROM sh_skills")
        .fetch_all(f.database.pool())
        .await
        .unwrap();
    assert_eq!(rows, ["confirmed-skill"]);
}

#[tokio::test]
async fn identical_candidate_replacement_cannot_be_adopted_for_publish() {
    let temp = tempdir().unwrap();
    let fixture = backed_up_fixture(temp.path()).await;
    let candidate = candidate_path(&fixture, &fixture.operation);
    let original = temp.path().join("original-payload");
    fs::rename(&candidate, &original).unwrap();
    let folder = candidate.file_name().unwrap().to_str().unwrap();
    write_skill_named(candidate.parent().unwrap(), folder);
    assert_ne!(identity(&original), identity(&candidate));

    assert_eq!(
        publish(&fixture).await.unwrap_err().code(),
        "IMPORT_TARGET_CONFLICT"
    );
    assert_state(&fixture, ImportOperationState::Switching, 4).await;
    assert!(!artifact(&fixture, "publish-intent.json").exists());
    assert!(!fixture.library.join(folder).exists());
    assert!(candidate.is_dir());
    assert!(original.is_dir());
}

#[tokio::test]
async fn legacy_v1_checkpoints_resume_a_genuine_move_after_database_reopen() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let original_stage = fs::read_to_string(staged_path(&f)).unwrap();
    let old_stage_hash = format!("{:x}", Sha256::digest(original_stage.as_bytes()));
    let parsed: Value = serde_json::from_str(&original_stage).unwrap();
    let identity_field = format!(
        "\"directoryIdentity\":{},",
        parsed["candidate"]["directoryIdentity"]
    );
    let legacy = |contents: String| {
        contents
            .replace("\"checkpointVersion\":2", "\"checkpointVersion\":1")
            .replace(&identity_field, "")
    };
    let staged = legacy(original_stage);
    let staged_hash = format!("{:x}", Sha256::digest(staged.as_bytes()));
    fs::write(staged_path(&f), staged.as_bytes()).unwrap();
    let switching_path = artifact(&f, "switching.json");
    let switching =
        legacy(fs::read_to_string(&switching_path).unwrap()).replace(&old_stage_hash, &staged_hash);
    fs::write(switching_path, switching.as_bytes()).unwrap();
    let mut metadata = f.operation.recovery_metadata.clone();
    metadata["stagedCheckpointVersion"] = 1.into();
    metadata["switchingCheckpointVersion"] = 1.into();
    metadata["stagedCheckpointSha256"] = staged_hash.into();
    metadata["switchingCheckpointSha256"] =
        format!("{:x}", Sha256::digest(switching.as_bytes())).into();
    sqlx::query("UPDATE sh_import_operations SET recovery_metadata_json = ? WHERE id = ?")
        .bind(metadata.to_string())
        .bind(&f.operation.id)
        .execute(f.database.pool())
        .await
        .unwrap();

    let staged_identity = identity(&candidate_path(&f, &f.operation));
    let interrupted = with_options(
        &f,
        PublishOptions {
            fault: Some(PublishFault::AfterRename),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(interrupted.code(), "IMPORT_PUBLISH_IO");
    assert_state(&f, ImportOperationState::Switching, 4).await;
    f.database.pool().close().await;

    let reopened = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(reopened.pool().clone());
    let repo = SkillHubRepository::new(reopened.pool().clone());
    let report = recover_interrupted_imports(&service, &repo, &f.control_root)
        .await
        .unwrap();
    assert_eq!(report[0].outcome, RecoveryOutcome::Completed);
    let settled = repo
        .get_import_operation(&f.operation.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.state, ImportOperationState::CleanupDone);
    assert_eq!(settled.recovery_metadata["stagedCheckpointVersion"], 1);
    assert_eq!(identity(&f.library.join("new-skill")), staged_identity);
    assert_eq!(
        repo.list_import_operation_events(&f.operation.id)
            .await
            .unwrap()
            .len(),
        7
    );
}

#[tokio::test]
async fn recovery_rejects_a_same_content_target_replacing_the_moved_candidate() {
    let temp = tempdir().unwrap();
    let f = backed_up_fixture(temp.path()).await;
    let candidate = candidate_path(&f, &f.operation);
    let expected = identity(&candidate);
    let interrupted = with_options(
        &f,
        PublishOptions {
            fault: Some(PublishFault::AfterRename),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(interrupted.code(), "IMPORT_PUBLISH_IO");
    let target = f.library.join("new-skill");
    let detached = temp.path().join("moved-directory");
    assert_eq!(identity(&target), expected);
    fs::rename(&target, &detached).unwrap();
    write_skill_named(&f.library, "new-skill");
    let unrelated = identity(&target);
    assert_ne!(unrelated, expected);

    f.database.pool().close().await;
    let reopened = Database::connect_path(temp.path().join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(reopened.pool().clone());
    let repo = SkillHubRepository::new(reopened.pool().clone());
    let report = recover_interrupted_imports(&service, &repo, &f.control_root)
        .await
        .unwrap();
    assert_eq!(report[0].outcome, RecoveryOutcome::NeedsReview);
    assert_eq!(report[0].reason, Some("IMPORT_TARGET_CONFLICT"));
    let settled = repo
        .get_import_operation(&f.operation.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.state, ImportOperationState::RecoveryRequired);
    assert_eq!(
        settled.recovery_from_state,
        Some(ImportOperationState::Switching)
    );
    let indexed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sh_skills")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!(indexed, 0);
    assert!(!artifact(&f, "fs-verified.json").exists());
    assert_eq!(identity(&detached), expected);
    assert_eq!(identity(&target), unrelated);
}
