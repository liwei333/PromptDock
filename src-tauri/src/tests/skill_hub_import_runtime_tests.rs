use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use cap_std::{ambient_authority, fs::Dir};
use tempfile::tempdir;

use crate::{
    db::Database,
    skill_hub::{
        domain::{ImportOperation, ImportOperationState},
        import_backup::checkpoint_import_backed_up,
        import_plans::ImportPlanStore,
        import_prepare::prepare_import_operation,
        import_publish::{
            PublishOptions, commit_published_import_after_read, publish_import,
            publish_import_with_options,
        },
        import_recovery::{RecoveryOutcome, recover_interrupted_imports},
        import_stage::checkpoint_import_staged,
        import_switch::checkpoint_import_switching,
        repositories::SkillHubRepository,
        security::cap_identity,
        services::SkillHubService,
    },
};

struct SwitchingFixture {
    database: Database,
    repository: SkillHubRepository,
    operation: ImportOperation,
    source: PathBuf,
    library: PathBuf,
    control_root: PathBuf,
}

async fn switching_fixture(root: &Path) -> SwitchingFixture {
    let library = root.join("libraries/library");
    let source = root.join("incoming/new-skill");
    let control_root = root.join("controls/control");
    fs::create_dir_all(&library).expect("central library");
    fs::create_dir_all(source.join("references")).expect("source directory");
    fs::create_dir_all(&control_root).expect("control directory");
    fs::write(
        source.join("SKILL.md"),
        "---\nname: Runtime checkpoint\ndescription: Process recovery fixture\n---\nsource body\n",
    )
    .unwrap();
    fs::write(source.join("references/info.txt"), b"reference bytes").unwrap();
    fs::write(source.join("references/tool.sh"), b"#!/bin/sh\nexit 93\n").unwrap();
    #[cfg(windows)]
    super::skill_hub_directory_move_tests::assert_local_ntfs_volume(
        &fs::File::open(source.join("SKILL.md")).unwrap(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            source.join("references/tool.sh"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }

    let database = Database::connect_path(root.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    let repository = SkillHubRepository::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure central library");
    service.scan_library().await.expect("scan central library");
    let mut store = ImportPlanStore::default();
    let plan = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .expect("preview source");
    let token = store.insert(plan).token;
    let prepared = prepare_import_operation(
        &Mutex::new(store),
        &service,
        &repository,
        &token,
        "publish-process-restart",
    )
    .await
    .expect("prepare operation")
    .operation;
    let id = &prepared.id;
    checkpoint_import_backed_up(&service, &repository, &control_root, id)
        .await
        .expect("persist backup checkpoint");
    checkpoint_import_staged(&service, &repository, &control_root, id)
        .await
        .expect("copy candidate and persist staged checkpoint");
    let operation = checkpoint_import_switching(&service, &repository, &control_root, id)
        .await
        .expect("persist switching checkpoint");
    SwitchingFixture {
        database,
        repository,
        operation,
        source,
        library,
        control_root,
    }
}

fn identity(path: &Path) -> String {
    let parent = Dir::open_ambient_dir(path.parent().unwrap(), ambient_authority()).unwrap();
    cap_identity(&parent.symlink_metadata(path.file_name().unwrap()).unwrap())
}

type TreeEntry = (PathBuf, Vec<u8>, String, u32);

fn file_mode(metadata: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
    }
}

fn tree_manifest(root: &Path) -> Vec<TreeEntry> {
    fn walk(root: &Path, current: &Path, entries: &mut Vec<TreeEntry>) {
        let mut children = fs::read_dir(current)
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>();
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let path = child.path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                entries.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    Vec::new(),
                    identity(&path),
                    file_mode(&metadata),
                ));
                walk(root, &path, entries);
            } else {
                assert!(metadata.is_file());
                entries.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                    identity(&path),
                    file_mode(&metadata),
                ));
            }
        }
    }
    let mut entries = Vec::new();
    walk(root, root, &mut entries);
    entries
}

fn artifact(fixture: &SwitchingFixture, name: &str) -> PathBuf {
    fixture
        .control_root
        .join("skill_hub/journals")
        .join(&fixture.operation.id)
        .join(name)
}

#[cfg_attr(
    windows,
    ignore = "requires native Windows and a local NTFS TEMP directory"
)]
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
        eprintln!("interruption at {point}: {}", temp.path().display());
        let f = switching_fixture(temp.path()).await;
        let id = &f.operation.id;
        let candidate = f.control_root.join(
            f.operation.recovery_metadata["stagingPath"]
                .as_str()
                .unwrap(),
        );
        let expected_identity = identity(&candidate);
        let expected_manifest = tree_manifest(&candidate);
        let target = f.library.join("new-skill");
        let source_before = tree_manifest(&f.source);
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
            .args(["--exact", &test_name, "--include-ignored", "--nocapture"])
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
        assert_eq!(tree_manifest(&f.source), source_before);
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
        db.pool().close().await;
    }
}
