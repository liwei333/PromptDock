use std::{
    fs,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use sha2::{Digest, Sha256};
use sqlx::{
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::tempdir;

use crate::{
    db::Database,
    domain::errors::{AppError, ErrorPayload},
    services::backup_service::{ImportMode, commit_import, export_document},
    skill_hub::{
        commands::skill_hub_change_event,
        domain::{
            ImportClassification, ImportDiff, ImportDiffEntry, ImportOwnership,
            ImportPreviewPlanCore, ImportSourceSummary, ImportTargetSummary, LibraryStatus,
            SkillFile, SkillListQuery, SkillStatus,
        },
        import_plans::ImportPlanStore,
        repositories::SkillHubRepository,
        services::{FsRacePoint, ScanConfig, SkillHubService},
    },
};

async fn create_v3_database(path: &std::path::Path) -> sqlx::SqlitePool {
    let migration_directory = tempdir().expect("temporary migration directory");
    fs::write(
        migration_directory.path().join("0001_init.sql"),
        include_str!("../../migrations/0001_init.sql"),
    )
    .expect("copy migration 1");
    fs::write(
        migration_directory.path().join("0002_sticky_mode.sql"),
        include_str!("../../migrations/0002_sticky_mode.sql"),
    )
    .expect("copy migration 2");
    fs::write(
        migration_directory.path().join("0003_daily_copy_stats.sql"),
        include_str!("../../migrations/0003_daily_copy_stats.sql"),
    )
    .expect("copy migration 3");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .expect("connect v3 database");
    Migrator::new(migration_directory.path())
        .await
        .expect("load v3 migrations")
        .run(&pool)
        .await
        .expect("apply v3 migrations");
    pool
}

fn write_skill(root: &std::path::Path, folder: &str, frontmatter: &str, body: &str) {
    let directory = root.join(folder);
    fs::create_dir_all(&directory).expect("create skill directory");
    fs::write(
        directory.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n{body}"),
    )
    .expect("write SKILL.md");
}

fn import_plan_for_test(suffix: &str) -> ImportPreviewPlanCore {
    ImportPreviewPlanCore {
        plan_hash: format!("plan-hash-{suffix}"),
        source: ImportSourceSummary {
            display_path: format!("/display/source/{suffix}/Skill {suffix}"),
            canonical_path: format!("/canonical/source/{suffix}/skill-{suffix}"),
            identity: format!("source-identity-{suffix}"),
            folder: format!("skill-{suffix}"),
            name: Some(format!("Skill {suffix}")),
            description: Some(format!("Description {suffix}")),
            manifest_hash: format!("manifest-hash-{suffix}"),
            file_count: 2,
            total_bytes: 33,
            files: vec![
                SkillFile {
                    relative_path: "SKILL.md".to_string(),
                    sha256: format!("skill-md-hash-{suffix}"),
                    size_bytes: 21,
                    executable: false,
                    kind: "markdown".to_string(),
                    previewable: true,
                },
                SkillFile {
                    relative_path: "scripts/run.sh".to_string(),
                    sha256: format!("script-hash-{suffix}"),
                    size_bytes: 12,
                    executable: true,
                    kind: "script".to_string(),
                    previewable: true,
                },
            ],
            metadata: serde_json::json!({"category": "workflow", "suffix": suffix}),
        },
        classification: ImportClassification::NameConflict,
        target: ImportTargetSummary {
            proposed_folder: format!("target-{suffix}"),
            existing_skill_id: Some(format!("existing-skill-{suffix}")),
            existing_folder: Some(format!("existing-folder-{suffix}")),
            existing_manifest_hash: Some(format!("existing-manifest-{suffix}")),
        },
        ownership: ImportOwnership {
            source: "external".to_string(),
            target: "managed".to_string(),
            reason: format!("ownership-reason-{suffix}"),
        },
        diff: ImportDiff {
            added: vec![ImportDiffEntry {
                relative_path: "scripts/run.sh".to_string(),
                source_sha256: Some(format!("script-hash-{suffix}")),
                target_sha256: None,
                source_size_bytes: Some(12),
                target_size_bytes: None,
                source_executable: Some(true),
                target_executable: None,
                source_kind: Some("script".to_string()),
                target_kind: None,
                source_previewable: Some(true),
                target_previewable: None,
            }],
            modified: vec![ImportDiffEntry {
                relative_path: "SKILL.md".to_string(),
                source_sha256: Some(format!("skill-md-hash-{suffix}")),
                target_sha256: Some(format!("old-skill-md-hash-{suffix}")),
                source_size_bytes: Some(21),
                target_size_bytes: Some(19),
                source_executable: Some(false),
                target_executable: Some(false),
                source_kind: Some("markdown".to_string()),
                target_kind: Some("markdown".to_string()),
                source_previewable: Some(true),
                target_previewable: Some(true),
            }],
            removed: Vec::new(),
        },
        warnings: vec![format!("warning-{suffix}")],
        library_id: format!("library-{suffix}"),
        library_identity: format!("library-identity-{suffix}"),
        baseline_hash: format!("baseline-hash-{suffix}"),
    }
}

fn manifest_for_test(root: &std::path::Path) -> Vec<(String, String, u64)> {
    fn walk(
        root: &std::path::Path,
        current: &std::path::Path,
        output: &mut Vec<(String, String, u64)>,
    ) {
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
                output.push((
                    path.strip_prefix(root)
                        .expect("relative fixture path")
                        .to_string_lossy()
                        .replace('\\', "/"),
                    format!("{:x}", Sha256::digest(&bytes)),
                    bytes.len() as u64,
                ));
            }
        }
    }
    let mut output = Vec::new();
    walk(root, root, &mut output);
    output
}

async fn sqlite_fact_counts(pool: &sqlx::SqlitePool) -> Vec<(String, i64)> {
    let mut counts = Vec::new();
    for table in [
        "categories",
        "prompts",
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
        "sh_import_operations",
        "sh_import_operation_events",
    ] {
        let count = sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .expect("fact count");
        counts.push((table.to_string(), count));
    }
    counts
}

#[tokio::test]
async fn local_import_preview_classifies_a_stable_external_skill_as_new_without_mutation() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let source_parent = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&source_parent).expect("create source parent");
    write_skill(
        &source_parent,
        "中文技能",
        "name: 中文技能\ndescription: 安全导入预览\nunknown:\n  keep: true",
        "访问 https://example.invalid 只作为文本。",
    );
    fs::create_dir_all(source_parent.join("中文技能/references")).expect("references");
    fs::write(
        source_parent.join("中文技能/references/说明.txt"),
        "配套文件",
    )
    .expect("reference file");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure library");
    service.scan_library().await.expect("scan empty library");

    let source = source_parent.join("中文技能");
    let source_before = manifest_for_test(&source);
    let library_before = manifest_for_test(&library);
    let sqlite_before = sqlite_fact_counts(database.pool()).await;

    let preview = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .expect("preview external Skill");

    assert_eq!(preview.classification, ImportClassification::New);
    assert_eq!(preview.source.name.as_deref(), Some("中文技能"));
    assert_eq!(preview.source.file_count, 2);
    assert_eq!(preview.source.files.len(), 2);
    assert!(preview.source.files.iter().all(|file| {
        !file.relative_path.is_empty() && file.sha256.len() == 64 && !file.kind.is_empty()
    }));
    assert_eq!(preview.diff.added.len(), 2);
    assert!(preview.diff.modified.is_empty());
    assert!(preview.diff.removed.is_empty());
    assert_eq!(preview.plan_hash.len(), 64);
    assert_eq!(manifest_for_test(&source), source_before);
    assert_eq!(manifest_for_test(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, sqlite_before);
}

#[tokio::test]
async fn local_import_preview_classifies_duplicate_name_folder_and_managed_deterministically() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(
        &library,
        "duplicate-central",
        "name: Duplicate\ndescription: Same",
        "same body",
    );
    write_skill(
        &library,
        "name-existing",
        "name: Shared Name\ndescription: Existing",
        "old body",
    );
    write_skill(
        &library,
        "occupied",
        "name: Occupied Existing\ndescription: Existing",
        "old occupied body",
    );
    write_skill(
        &incoming,
        "duplicate-copy",
        "name: Duplicate\ndescription: Same",
        "same body",
    );
    write_skill(
        &incoming,
        "name-new",
        "name: Shared Name\ndescription: Incoming",
        "new body",
    );
    write_skill(
        &incoming,
        "occupied",
        "name: Different Name\ndescription: Incoming",
        "new occupied body",
    );
    write_skill(
        &incoming,
        "new-one",
        "name: New One\ndescription: New",
        "new body",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let duplicate = service
        .preview_local_import(
            incoming
                .join("duplicate-copy")
                .to_string_lossy()
                .into_owned(),
        )
        .await
        .expect("duplicate preview");
    assert_eq!(
        duplicate.classification,
        ImportClassification::DuplicateContent
    );
    assert_eq!(
        duplicate.target.existing_folder.as_deref(),
        Some("duplicate-central")
    );
    assert!(duplicate.diff.added.is_empty());
    assert!(duplicate.diff.modified.is_empty());
    assert!(duplicate.diff.removed.is_empty());

    let name_conflict = service
        .preview_local_import(incoming.join("name-new").to_string_lossy().into_owned())
        .await
        .expect("name conflict preview");
    assert_eq!(
        name_conflict.classification,
        ImportClassification::NameConflict
    );
    assert_eq!(
        name_conflict.target.existing_folder.as_deref(),
        Some("name-existing")
    );
    assert_eq!(name_conflict.diff.modified.len(), 1);

    let folder_conflict = service
        .preview_local_import(incoming.join("occupied").to_string_lossy().into_owned())
        .await
        .expect("folder conflict preview");
    assert_eq!(
        folder_conflict.classification,
        ImportClassification::FolderConflict
    );
    assert_eq!(
        folder_conflict.target.existing_folder.as_deref(),
        Some("occupied")
    );
    assert_eq!(folder_conflict.diff.modified.len(), 1);

    let managed = service
        .preview_local_import(library.join("name-existing").to_string_lossy().into_owned())
        .await
        .expect("managed preview");
    assert_eq!(managed.classification, ImportClassification::AlreadyManaged);
    assert_eq!(managed.source.name.as_deref(), Some("Shared Name"));
    assert!(managed.diff.added.is_empty());

    let first_new = service
        .preview_local_import(incoming.join("new-one").to_string_lossy().into_owned())
        .await
        .expect("first new preview");
    let second_new = service
        .preview_local_import(incoming.join("new-one").to_string_lossy().into_owned())
        .await
        .expect("second new preview");
    assert_eq!(first_new.plan_hash, second_new.plan_hash);
    assert_eq!(first_new.baseline_hash, second_new.baseline_hash);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_uses_a_live_read_only_central_baseline_not_stale_index_content() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(
        &library,
        "indexed",
        "name: Original\ndescription: Original",
        "original body",
    );
    write_skill(
        &incoming,
        "external",
        "name: Original\ndescription: Original",
        "original body",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service
        .scan_library()
        .await
        .expect("index original content");
    write_skill(
        &library,
        "indexed",
        "name: Changed\ndescription: Changed",
        "changed body",
    );
    let central_before = manifest_for_test(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let preview = service
        .preview_local_import(incoming.join("external").to_string_lossy().into_owned())
        .await
        .expect("preview against live central contents");

    assert_eq!(preview.classification, ImportClassification::New);
    assert_eq!(manifest_for_test(&library), central_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_reads_a_fresh_snapshot_for_an_indexed_managed_skill() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "managed",
        "name: Managed\ndescription: Indexed description",
        "indexed body",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("initial scan");
    let indexed_summary = service
        .list_skills()
        .await
        .expect("indexed skills")
        .into_iter()
        .find(|skill| skill.folder == "managed")
        .expect("managed skill indexed");
    let indexed_detail = service
        .get_skill(&indexed_summary.id)
        .await
        .expect("indexed detail");

    write_skill(
        &library,
        "managed",
        "name: Managed Current\ndescription: Current description",
        "current body",
    );
    fs::create_dir_all(library.join("managed/references")).expect("references");
    fs::write(library.join("managed/references/current.txt"), "current")
        .expect("current reference");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let preview = service
        .preview_local_import(library.join("managed").to_string_lossy().into_owned())
        .await
        .expect("managed preview");

    assert_eq!(preview.classification, ImportClassification::AlreadyManaged);
    assert_eq!(preview.source.name.as_deref(), Some("Managed Current"));
    assert_eq!(
        preview.source.description.as_deref(),
        Some("Current description")
    );
    assert_eq!(preview.source.file_count, 2);
    assert_eq!(preview.source.files.len(), 2);
    assert!(
        preview
            .source
            .files
            .iter()
            .any(|file| file.relative_path == "references/current.txt")
    );
    assert_ne!(
        Some(preview.source.manifest_hash.as_str()),
        indexed_detail.current_manifest_hash.as_deref(),
    );
    let detail_after = service
        .get_skill(&indexed_summary.id)
        .await
        .expect("detail after preview");
    assert_eq!(
        detail_after.current_manifest_hash,
        indexed_detail.current_manifest_hash
    );
    assert_eq!(detail_after.revisions.len(), indexed_detail.revisions.len());
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_reads_an_unindexed_first_level_central_skill_without_writes() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan empty library");

    write_skill(
        &library,
        "unindexed",
        "name: Unindexed\ndescription: Not scanned yet",
        "body",
    );
    fs::create_dir_all(library.join("unindexed/assets")).expect("assets");
    fs::write(library.join("unindexed/assets/data.txt"), "asset").expect("asset");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let preview = service
        .preview_local_import(library.join("unindexed").to_string_lossy().into_owned())
        .await
        .expect("unindexed managed preview");

    assert_eq!(preview.classification, ImportClassification::AlreadyManaged);
    assert_eq!(preview.source.folder, "unindexed");
    assert_eq!(preview.source.name.as_deref(), Some("Unindexed"));
    assert_eq!(preview.source.file_count, 2);
    assert_eq!(preview.source.files.len(), 2);
    assert_eq!(preview.source.manifest_hash.len(), 64);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_rejects_the_central_root_and_managed_skill_subdirectories() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "managed",
        "name: Managed\ndescription: Managed",
        "body",
    );
    fs::create_dir_all(library.join("managed/references")).expect("references");
    fs::write(library.join("managed/references/nested.txt"), "nested").expect("nested");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let root_error = service
        .preview_local_import(library.to_string_lossy().into_owned())
        .await
        .expect_err("central root rejected");
    assert_eq!(root_error.code(), "SKILL_INVALID");
    let nested_error = service
        .preview_local_import(
            library
                .join("managed/references")
                .to_string_lossy()
                .into_owned(),
        )
        .await
        .expect_err("managed subdirectory rejected");
    assert_eq!(nested_error.code(), "SKILL_INVALID");
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_rejects_a_continuously_changing_managed_skill_without_writes() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "moving",
        "name: Moving Managed\ndescription: Moving",
        "body",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("initial scan");
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let hook = Arc::new(|attempt: usize, skill_root: &std::path::Path| {
        if skill_root.ends_with("moving") {
            fs::write(skill_root.join("moving.txt"), format!("version-{attempt}"))
                .expect("mutate managed source");
        }
    });
    let service = SkillHubService::with_config_and_hook(
        database.pool().clone(),
        ScanConfig {
            stability_attempts: 3,
            ..ScanConfig::default()
        },
        hook,
    );

    let error = service
        .preview_local_import(library.join("moving").to_string_lossy().into_owned())
        .await
        .expect_err("changing managed source rejected");

    assert_eq!(error.code(), "CONTENT_UPDATING");
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[cfg(unix)]
#[tokio::test]
async fn local_import_preview_diff_detects_executable_only_manifest_changes() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    for root in [&library, &incoming] {
        write_skill(
            root,
            "exec-skill",
            "name: Exec Skill\ndescription: Executable diff",
            "body",
        );
        fs::create_dir_all(root.join("exec-skill/scripts")).expect("scripts");
        fs::write(
            root.join("exec-skill/scripts/run.sh"),
            "#!/bin/sh\necho safe\n",
        )
        .expect("script");
    }
    fs::set_permissions(
        library.join("exec-skill/scripts/run.sh"),
        fs::Permissions::from_mode(0o644),
    )
    .expect("central mode");
    fs::set_permissions(
        incoming.join("exec-skill/scripts/run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .expect("source mode");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");

    let preview = service
        .preview_local_import(incoming.join("exec-skill").to_string_lossy().into_owned())
        .await
        .expect("executable diff preview");

    assert_eq!(preview.classification, ImportClassification::FolderConflict);
    assert_ne!(
        Some(preview.source.manifest_hash.as_str()),
        preview.target.existing_manifest_hash.as_deref(),
    );
    assert_eq!(preview.diff.modified.len(), 1);
    assert_eq!(preview.diff.modified[0].relative_path, "scripts/run.sh");
    assert_eq!(preview.diff.modified[0].source_executable, Some(true));
    assert_eq!(preview.diff.modified[0].target_executable, Some(false));
    assert_eq!(
        preview.diff.modified[0].source_kind.as_deref(),
        Some("script")
    );
    assert_eq!(
        preview.diff.modified[0].target_kind.as_deref(),
        Some("script")
    );
    assert_eq!(preview.diff.modified[0].source_previewable, Some(true));
    assert_eq!(preview.diff.modified[0].target_previewable, Some(true));
}

#[tokio::test]
async fn local_import_preview_rejects_continuously_changing_source_without_plan_or_db_writes() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(
        &incoming,
        "moving",
        "name: Moving\ndescription: Moving",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("scan empty library");
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let hook = Arc::new(|attempt: usize, source_root: &std::path::Path| {
        fs::write(source_root.join("moving.txt"), format!("version-{attempt}"))
            .expect("mutate import source");
    });
    let service = SkillHubService::with_config_and_hook(
        database.pool().clone(),
        ScanConfig {
            stability_attempts: 3,
            ..ScanConfig::default()
        },
        hook,
    );

    let error = service
        .preview_local_import(incoming.join("moving").to_string_lossy().into_owned())
        .await
        .expect_err("changing source rejected");

    assert_eq!(error.code(), "CONTENT_UPDATING");
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn local_import_preview_rejects_invalid_sources_and_enforces_scan_limits() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    fs::create_dir(incoming.join("missing-skill-file")).expect("missing fixture");
    write_skill(
        &incoming,
        "bad-yaml",
        "name: [\ndescription: malformed",
        "body",
    );
    write_skill(
        &incoming,
        "empty-name",
        "name: '   '\ndescription: present",
        "body",
    );
    write_skill(
        &incoming,
        "empty-description",
        "name: Present\ndescription: '   '",
        "body",
    );
    write_skill(
        &incoming,
        "large-file",
        "name: Large\ndescription: Large",
        "body",
    );
    fs::write(incoming.join("large-file/payload.bin"), vec![0_u8; 256]).expect("large payload");
    write_skill(
        &incoming,
        "too-many",
        "name: Count\ndescription: Count",
        "body",
    );
    fs::write(incoming.join("too-many/extra.txt"), "extra").expect("extra file");
    write_skill(
        &incoming,
        "too-much-total",
        "name: Total\ndescription: Total",
        &"x".repeat(160),
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan empty library");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    for folder in [
        "missing-skill-file",
        "bad-yaml",
        "empty-name",
        "empty-description",
    ] {
        let error = service
            .preview_local_import(incoming.join(folder).to_string_lossy().into_owned())
            .await
            .expect_err("invalid source rejected");
        assert_eq!(error.code(), "SKILL_INVALID", "fixture {folder}");
    }

    let file_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 128,
            ..ScanConfig::default()
        },
    );
    let error = file_limited
        .preview_local_import(incoming.join("large-file").to_string_lossy().into_owned())
        .await
        .expect_err("large file rejected");
    assert_eq!(error.code(), "FILE_TOO_LARGE");

    let count_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_files: 1,
            ..ScanConfig::default()
        },
    );
    let error = count_limited
        .preview_local_import(incoming.join("too-many").to_string_lossy().into_owned())
        .await
        .expect_err("file count rejected");
    assert_eq!(error.code(), "FILE_LIMIT_EXCEEDED");

    let total_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_total_bytes: 128,
            ..ScanConfig::default()
        },
    );
    let error = total_limited
        .preview_local_import(
            incoming
                .join("too-much-total")
                .to_string_lossy()
                .into_owned(),
        )
        .await
        .expect_err("total size rejected");
    assert_eq!(error.code(), "FILE_LIMIT_EXCEEDED");
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[cfg(unix)]
#[tokio::test]
async fn local_import_preview_rejects_links_and_treats_scripts_and_urls_as_inert_data() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    let outside = directory.path().join("outside.txt");
    let sentinel = directory.path().join("must-not-exist");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    fs::write(&outside, "secret").expect("outside file");
    write_skill(
        &incoming,
        "linked",
        "name: Linked\ndescription: Linked",
        "body",
    );
    symlink(&outside, incoming.join("linked/outside-link")).expect("create escaping symlink");
    write_skill(
        &incoming,
        "inert",
        "name: Inert\ndescription: https://example.invalid/never-fetch",
        "URL and HTML <script> remain plain text.",
    );
    fs::create_dir(incoming.join("inert/scripts")).expect("scripts directory");
    let script_path = incoming.join("inert/scripts/run.sh");
    fs::write(
        &script_path,
        format!("#!/bin/sh\ntouch '{}'\n", sentinel.display()),
    )
    .expect("script fixture");
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).expect("executable mode");
    symlink(incoming.join("inert"), incoming.join("root-link")).expect("source root symlink");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan empty library");
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let link_error = service
        .preview_local_import(incoming.join("linked").to_string_lossy().into_owned())
        .await
        .expect_err("escaping link rejected");
    assert_eq!(link_error.code(), "PATH_ESCAPE");
    let root_link_error = service
        .preview_local_import(incoming.join("root-link").to_string_lossy().into_owned())
        .await
        .expect_err("root link rejected");
    assert_eq!(root_link_error.code(), "SYMLINK_UNSUPPORTED");

    let preview = service
        .preview_local_import(incoming.join("inert").to_string_lossy().into_owned())
        .await
        .expect("inert data preview");
    let script = preview
        .source
        .files
        .iter()
        .find(|file| file.relative_path == "scripts/run.sh")
        .expect("script included in manifest");
    assert_eq!(script.kind, "script");
    assert!(script.executable);
    assert!(script.previewable);
    assert!(!sentinel.exists(), "preview must never execute scripts");
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[test]
fn import_preview_plan_round_trips_every_authoritative_field_and_lifecycle() {
    let ttl = std::time::Duration::from_secs(300);
    let now = std::time::Instant::now();
    let plan = import_plan_for_test("round-trip");
    let mut store = ImportPlanStore::new(ttl, 32);

    let issued = store.insert_at(plan.clone(), now);
    let consumed = store
        .take_at(&issued.token, now)
        .expect("valid token returns its authoritative plan");

    assert_eq!(consumed.plan, plan);
    assert_eq!(consumed.created_at, now);
    assert_eq!(consumed.expires_at, now + ttl);
    assert_eq!(issued.expires_at, consumed.expires_at);
}

#[test]
fn import_preview_store_is_not_changed_by_mutating_a_caller_copy() {
    let now = std::time::Instant::now();
    let plan = import_plan_for_test("immutable");
    let expected = plan.clone();
    let mut caller_response = plan.clone();
    let mut store = ImportPlanStore::default();

    let issued = store.insert_at(plan, now);
    caller_response.source.canonical_path = "/tampered/path".to_string();
    caller_response.source.files.clear();
    caller_response.classification = ImportClassification::New;
    caller_response.target.proposed_folder = "tampered-target".to_string();
    caller_response.plan_hash = "tampered-plan-hash".to_string();

    let consumed = store
        .take_at(&issued.token, now)
        .expect("stored plan remains available");
    assert_eq!(consumed.plan, expected);
    assert_ne!(consumed.plan, caller_response);
}

#[test]
fn import_preview_take_is_atomic_for_two_concurrent_consumers() {
    let now = std::time::Instant::now();
    let mut initial_store = ImportPlanStore::default();
    let issued = initial_store.insert_at(import_plan_for_test("concurrent"), now);
    let token = issued.token;
    let store = Arc::new(Mutex::new(initial_store));
    let barrier = Arc::new(Barrier::new(3));
    let mut workers = Vec::new();

    for _ in 0..2 {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let token = token.clone();
        workers.push(std::thread::spawn(move || {
            barrier.wait();
            store
                .lock()
                .expect("store lock")
                .take_at(&token, now)
                .is_some()
        }));
    }

    barrier.wait();
    let success_count = workers
        .into_iter()
        .map(|worker| worker.join().expect("consumer thread"))
        .filter(|success| *success)
        .count();

    assert_eq!(success_count, 1);
}

#[test]
fn import_preview_tokens_are_single_use_and_cancellation_is_single_use() {
    let now = std::time::Instant::now();
    let mut store = ImportPlanStore::default();
    let consumed = store.insert_at(import_plan_for_test("consumed"), now);
    let cancelled = store.insert_at(import_plan_for_test("cancelled"), now);

    assert!(store.take_at(&consumed.token, now).is_some());
    assert!(store.take_at(&consumed.token, now).is_none());
    assert!(!store.cancel_at(&consumed.token, now));

    assert!(store.cancel_at(&cancelled.token, now));
    assert!(!store.cancel_at(&cancelled.token, now));
    assert!(store.take_at(&cancelled.token, now).is_none());
}

#[test]
fn import_preview_tokens_enforce_ttl_boundary_and_prune_before_capacity() {
    let ttl = std::time::Duration::from_secs(5);
    let now = std::time::Instant::now();
    let just_before_expiry = now + ttl - std::time::Duration::from_nanos(1);
    let mut boundary_store = ImportPlanStore::new(ttl, 2);
    let before = boundary_store.insert_at(import_plan_for_test("before-expiry"), now);
    assert!(
        boundary_store
            .take_at(&before.token, just_before_expiry)
            .is_some()
    );

    let at_boundary = boundary_store.insert_at(import_plan_for_test("at-boundary"), now);
    assert!(
        boundary_store
            .take_at(&at_boundary.token, now + ttl)
            .is_none()
    );
    let expired_cancel = boundary_store.insert_at(import_plan_for_test("expired-cancel"), now);
    assert!(!boundary_store.cancel_at(&expired_cancel.token, now + ttl));
    assert!(boundary_store.is_empty());

    let mut capacity_store = ImportPlanStore::new(ttl, 2);
    let expired = capacity_store.insert_at(import_plan_for_test("expired"), now);
    let live = capacity_store.insert_at(
        import_plan_for_test("live"),
        now + std::time::Duration::from_secs(4),
    );
    let newest = capacity_store.insert_at(
        import_plan_for_test("newest"),
        now + std::time::Duration::from_secs(6),
    );

    assert_eq!(capacity_store.len(), 2);
    assert!(!capacity_store.contains_at(&expired.token, now + std::time::Duration::from_secs(6)));
    assert!(capacity_store.contains_at(&live.token, now + std::time::Duration::from_secs(6)));
    assert!(capacity_store.contains_at(&newest.token, now + std::time::Duration::from_secs(6)));
}

#[test]
fn import_preview_store_keeps_the_latest_32_complete_plans_and_loses_them_on_restart() {
    let now = std::time::Instant::now();
    let mut store = ImportPlanStore::default();
    let mut issued = Vec::new();

    assert_eq!(store.ttl(), std::time::Duration::from_secs(5 * 60));
    for index in 0..33 {
        let at = now + std::time::Duration::from_secs(index);
        let plan = import_plan_for_test(&format!("capacity-{index}"));
        issued.push((store.insert_at(plan.clone(), at), plan));
    }

    let consume_at = now + std::time::Duration::from_secs(33);
    assert_eq!(store.len(), 32);
    assert!(!store.contains_at(&issued[0].0.token, consume_at));
    for (token, expected) in issued.iter().skip(1) {
        let consumed = store
            .take_at(&token.token, consume_at)
            .expect("latest 32 plans remain available");
        assert_eq!(&consumed.plan, expected);
    }
    assert!(store.is_empty());

    let mut original = ImportPlanStore::default();
    let old = original.insert_at(import_plan_for_test("restart"), now);
    let mut restarted = ImportPlanStore::default();
    assert!(restarted.take_at(&old.token, now).is_none());
}

#[test]
fn import_preview_tokens_are_opaque_uuid_values() {
    let now = std::time::Instant::now();
    let plan = import_plan_for_test("SuperSecretSkill");
    let source_path = plan.source.canonical_path.clone();
    let skill_name = plan.source.name.clone().expect("fixture name");
    let plan_hash = plan.plan_hash.clone();
    let mut store = ImportPlanStore::default();

    let issued = store.insert_at(plan, now);

    uuid::Uuid::parse_str(&issued.token).expect("token is a valid UUID");
    assert!(!issued.token.contains(&source_path));
    assert!(!issued.token.contains(&skill_name));
    assert!(!issued.token.contains(&plan_hash));
}

#[tokio::test]
async fn fresh_database_has_skill_hub_schema_without_demo_rows() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database initializes");

    for table in [
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
        "sh_import_operations",
        "sh_import_operation_events",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(database.pool())
            .await
            .expect("query Skill Hub table");
        assert_eq!(count, 0, "{table} must not contain demo data");
    }

    let categories: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
        .fetch_one(database.pool())
        .await
        .expect("count categories");
    assert_eq!(categories, 6);
}

#[tokio::test]
async fn migrates_real_v3_history_without_losing_existing_records() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v3_database(&path).await;
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-v3', 'V3 分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert v3 category");
    sqlx::query("INSERT INTO prompts (id, title, description, body, category_id, tags_json, is_favorite, is_pinned, copy_count, last_copied_at, created_at, updated_at, pin_order) VALUES ('prompt-v3', 'V3', '', '正文', 'category-v3', '[]', 0, 1, 4, 2, 1, 2, 1)")
        .execute(&pool)
        .await
        .expect("insert v3 prompt");
    sqlx::query(
        "INSERT INTO app_settings (key, value_json, updated_at) VALUES ('v3-key', 'true', 1)",
    )
    .execute(&pool)
    .await
    .expect("insert v3 setting");
    sqlx::query("INSERT INTO daily_copy_stats (copy_date, copy_count) VALUES ('2026-10-16', 4)")
        .execute(&pool)
        .await
        .expect("insert v3 daily stats");
    let v3_migrations: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&pool)
            .await
            .expect("v3 migration history and checksums");
    assert_eq!(
        v3_migrations
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    pool.close().await;

    let database = Database::connect_path(&path).await.expect("migrate to v6");
    let prompt: (i64, Option<i64>) =
        sqlx::query_as("SELECT copy_count, pin_order FROM prompts WHERE id = 'prompt-v3'")
            .fetch_one(database.pool())
            .await
            .expect("existing prompt");
    assert_eq!(prompt, (4, Some(1)));
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM categories WHERE id = 'category-v3'")
            .fetch_one(database.pool())
            .await
            .expect("existing category"),
        "V3 分类"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT value_json FROM app_settings WHERE key = 'v3-key'")
            .fetch_one(database.pool())
            .await
            .expect("existing setting"),
        "true"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT copy_count FROM daily_copy_stats WHERE copy_date = '2026-10-16'",
        )
        .fetch_one(database.pool())
        .await
        .expect("daily stats"),
        4
    );
    let v7_migrations: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT version, checksum FROM _sqlx_migrations ORDER BY version")
            .fetch_all(database.pool())
            .await
            .expect("v7 migration history and checksums");
    assert_eq!(
        v7_migrations
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        (1..=17).chain(std::iter::once(19)).collect::<Vec<_>>()
    );
    assert_eq!(&v7_migrations[..3], v3_migrations.as_slice());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skills")
            .fetch_one(database.pool())
            .await
            .expect("Skill rows"),
        0
    );
    database.close().await;

    let reopened = Database::connect_path(&path)
        .await
        .expect("reopen migrated database");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM _sqlx_migrations")
            .fetch_one(reopened.pool())
            .await
            .expect("no duplicate migrations"),
        18
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM categories")
            .fetch_one(reopened.pool())
            .await
            .expect("no duplicate categories"),
        1
    );
    for table in [
        "sh_libraries",
        "sh_skills",
        "sh_skill_revisions",
        "sh_skill_files",
        "sh_operation_jobs",
        "sh_operation_logs",
        "sh_import_operations",
        "sh_import_operation_events",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(reopened.pool())
            .await
            .expect("no implicit Skill Hub rows");
        assert_eq!(count, 0, "{table} remains empty after reopen");
    }
}

#[tokio::test]
async fn migration_failure_keeps_existing_database_and_records() {
    let directory = tempdir().expect("temporary directory");
    let path = directory.path().join("promptdock.sqlite3");
    let pool = create_v3_database(&path).await;
    sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES ('category-safe', '保留分类', 'folder', '#000000', 0, 1, 1)")
        .execute(&pool)
        .await
        .expect("insert category");
    sqlx::query("CREATE TABLE sh_libraries (sentinel TEXT NOT NULL)")
        .execute(&pool)
        .await
        .expect("create incompatible table");
    pool.close().await;

    assert!(Database::connect_path(&path).await.is_err());
    assert!(path.exists());
    let reopened = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&path)
                .foreign_keys(true),
        )
        .await
        .expect("reopen original database");
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT name FROM categories WHERE id = 'category-safe'")
            .fetch_one(&reopened)
            .await
            .expect("preserved category"),
        "保留分类"
    );
}

#[tokio::test]
async fn scans_real_skills_and_preserves_unknown_metadata_and_revisions() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("技能库");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "中文技能",
        "name: 中文技能\ndescription: |\n  第一行描述\n  第二行描述\ncustom_field:\n  enabled: true",
        "访问 https://example.invalid 只是文本。",
    );
    fs::create_dir_all(library.join("中文技能/references")).expect("reference directory");
    fs::write(library.join("中文技能/references/说明.txt"), "多文件内容").expect("reference file");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    let configured = service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure library");
    assert_eq!(configured.status, LibraryStatus::Ready);

    let first = service.scan_library().await.expect("first scan");
    assert_eq!(first.valid_count, 1);
    assert_eq!(first.changed_count, 1);
    let summaries = service.list_skills().await.expect("list skills");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].name.as_deref(), Some("中文技能"));

    let detail = service
        .get_skill(&summaries[0].id)
        .await
        .expect("skill detail");
    assert_eq!(detail.status, SkillStatus::Valid);
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 2);
    assert_eq!(detail.metadata["custom_field"]["enabled"], true);

    let second = service.scan_library().await.expect("unchanged scan");
    assert_eq!(second.unchanged_count, 1);
    assert_eq!(second.changed_count, 0);
    let unchanged = service
        .get_skill(&summaries[0].id)
        .await
        .expect("unchanged detail");
    assert_eq!(unchanged.revisions.len(), 1);

    fs::write(library.join("中文技能/references/说明.txt"), "变更后的内容")
        .expect("change reference file");
    let changed = service.scan_library().await.expect("changed scan");
    assert_eq!(changed.changed_count, 1);
    let changed_detail = service
        .get_skill(&summaries[0].id)
        .await
        .expect("changed detail");
    assert_eq!(changed_detail.revisions.len(), 2);
    assert_ne!(
        changed_detail.revisions[0].manifest_hash,
        changed_detail.revisions[1].manifest_hash
    );

    database.close().await;
    let reopened = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("restart database");
    let restarted = SkillHubService::new(reopened.pool().clone());
    assert_eq!(
        restarted
            .get_library()
            .await
            .expect("persisted library")
            .expect("configured library")
            .canonical_path,
        library
            .canonicalize()
            .expect("canonical library")
            .to_string_lossy()
    );
    assert_eq!(
        restarted
            .get_skill(&summaries[0].id)
            .await
            .expect("persisted detail")
            .revisions
            .len(),
        2
    );
}

#[tokio::test]
async fn partial_invalid_and_duplicate_names_do_not_hide_valid_skills() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "valid", "name: 正常\ndescription: 有效", "正文");
    write_skill(&library, "dup-a", "name: Duplicate\ndescription: A", "A");
    write_skill(&library, "dup-b", "name: duplicate\ndescription: B", "B");
    write_skill(&library, "bad-yaml", "name: [\ndescription: bad", "bad");
    write_skill(
        &library,
        "empty-name",
        "name: '  '\ndescription: bad",
        "bad",
    );
    write_skill(
        &library,
        "empty-description",
        "name: Empty description\ndescription: '  '",
        "bad",
    );
    fs::create_dir(library.join("missing-entry")).expect("missing entry folder");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan");
    assert_eq!(report.valid_count, 1);
    assert_eq!(report.conflict_count, 2);
    assert_eq!(report.invalid_count, 4);

    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 7);
    assert_eq!(
        skills
            .iter()
            .filter(|skill| skill.status == SkillStatus::Valid)
            .count(),
        1
    );
    assert!(
        skills
            .iter()
            .filter(|skill| skill.error_code.as_deref() == Some("SKILL_NAME_CONFLICT"))
            .count()
            == 2
    );
    assert!(
        skills
            .iter()
            .filter(|skill| skill.error_code.as_deref() == Some("SKILL_INVALID"))
            .count()
            == 4
    );
}

#[tokio::test]
async fn deletion_marks_missing_and_retains_last_good_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "stable",
        "name: Stable\ndescription: Stable",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();

    fs::remove_dir_all(library.join("stable")).expect("delete skill folder");
    let report = service.scan_library().await.expect("rescan");
    assert_eq!(report.missing_count, 1);
    let detail = service.get_skill(&id).await.expect("retained detail");
    assert_eq!(detail.status, SkillStatus::Missing);
    assert_eq!(detail.error_code.as_deref(), Some("ENTRY_MISSING"));
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 1);
}

#[tokio::test]
async fn preview_only_reads_indexed_safe_current_text() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "preview",
        "name: Preview\ndescription: Preview",
        "正文",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skill = service.list_skills().await.expect("list").remove(0);

    let preview = service
        .preview_file(&skill.id, "SKILL.md")
        .await
        .expect("preview");
    assert!(preview.content.contains("正文"));
    assert_eq!(
        service
            .preview_file(&skill.id, "../secret")
            .await
            .expect_err("reject traversal")
            .code(),
        "PATH_ESCAPE"
    );
    assert_eq!(
        service
            .preview_file(&skill.id, "folder\\secret")
            .await
            .expect_err("reject non-normalized path")
            .code(),
        "PATH_ESCAPE"
    );
    assert_eq!(
        service
            .preview_file("unknown", "SKILL.md")
            .await
            .expect_err("unknown skill")
            .code(),
        "NOT_FOUND"
    );

    fs::write(library.join("preview/SKILL.md"), "changed after scan").expect("drift file");
    assert_eq!(
        service
            .preview_file(&skill.id, "SKILL.md")
            .await
            .expect_err("hash drift")
            .code(),
        "CONTENT_UPDATING"
    );
}

#[tokio::test]
async fn limits_are_enforced_without_committing_partial_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "limited",
        "name: Limited\ndescription: Limited",
        "body",
    );
    fs::write(library.join("limited/extra.txt"), "123456789").expect("large file");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let config = ScanConfig {
        max_file_bytes: 8,
        max_total_bytes: 64,
        max_files: 10,
        max_preview_bytes: 8,
        stability_attempts: 2,
    };
    let service = SkillHubService::with_config(database.pool().clone(), config);
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan");
    assert_eq!(report.invalid_count, 1);
    let detail = service
        .get_skill(&service.list_skills().await.expect("list")[0].id)
        .await
        .expect("detail");
    assert_eq!(detail.error_code.as_deref(), Some("FILE_TOO_LARGE"));
    assert!(detail.revisions.is_empty());
}

#[tokio::test]
async fn total_size_and_preview_limits_are_enforced_without_guessing_zero() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "total", "name: Total\ndescription: Total", "body");
    let entry_size = fs::metadata(library.join("total/SKILL.md"))
        .expect("entry metadata")
        .len();
    fs::write(library.join("total/payload.txt"), "1234567890").expect("payload");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let total_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: entry_size + 5,
            max_files: 10,
            max_preview_bytes: 1024,
            stability_attempts: 2,
        },
    );
    total_limited
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    total_limited
        .scan_library()
        .await
        .expect("total-limited scan");
    let total_skill = total_limited.list_skills().await.expect("list").remove(0);
    assert_eq!(
        total_skill.error_code.as_deref(),
        Some("FILE_LIMIT_EXCEEDED")
    );
    assert!(
        total_limited
            .get_skill(&total_skill.id)
            .await
            .expect("detail")
            .revisions
            .is_empty()
    );

    fs::remove_file(library.join("total/payload.txt")).expect("remove oversized total payload");
    fs::write(library.join("total/binary.bin"), [0xff, 0xfe, 0xfd]).expect("binary file");
    fs::write(library.join("total/large.txt"), "x".repeat(256)).expect("large preview file");
    let preview_limited = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: 4096,
            max_files: 10,
            max_preview_bytes: 128,
            stability_attempts: 2,
        },
    );
    preview_limited
        .scan_library()
        .await
        .expect("preview-limited scan");
    let skill = preview_limited.list_skills().await.expect("list").remove(0);
    assert_eq!(
        preview_limited
            .preview_file(&skill.id, "binary.bin")
            .await
            .expect_err("binary preview rejected")
            .code(),
        "PREVIEW_UNAVAILABLE"
    );
    assert_eq!(
        preview_limited
            .preview_file(&skill.id, "large.txt")
            .await
            .expect_err("large preview rejected")
            .code(),
        "FILE_TOO_LARGE"
    );
}

#[tokio::test]
async fn missing_root_fails_job_and_preserves_index_as_missing() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "gone", "name: Gone\ndescription: Gone", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("baseline scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();
    fs::remove_dir_all(&library).expect("remove root");

    let error = service
        .scan_library()
        .await
        .expect_err("missing root rejected");
    assert_eq!(error.code(), "ENTRY_MISSING");
    let configured = service
        .get_library()
        .await
        .expect("library")
        .expect("configured");
    assert_eq!(configured.status, LibraryStatus::Missing);
    assert_eq!(configured.error_code.as_deref(), Some("ENTRY_MISSING"));
    let detail = service.get_skill(&id).await.expect("retained skill");
    assert_eq!(detail.status, SkillStatus::Missing);
    assert_eq!(detail.revisions.len(), 1);
    let failed_jobs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sh_operation_jobs WHERE kind = 'scan' AND state = 'failed'",
    )
    .fetch_one(database.pool())
    .await
    .expect("failed job count");
    assert_eq!(failed_jobs, 1);
}

#[cfg(unix)]
#[tokio::test]
async fn unreadable_root_reports_permission_denied_when_platform_enforces_mode_bits() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    fs::set_permissions(&library, fs::Permissions::from_mode(0o000)).expect("remove permissions");
    let platform_denies = matches!(
        fs::read_dir(&library),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    let result = service
        .configure_library(library.to_string_lossy().into_owned())
        .await;
    fs::set_permissions(&library, fs::Permissions::from_mode(0o700)).expect("restore permissions");
    if platform_denies {
        assert_eq!(
            result.expect_err("permission denied").code(),
            "PERMISSION_DENIED"
        );
    }
}

#[tokio::test]
async fn file_count_and_total_size_limits_use_distinct_stable_code() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "count", "name: Count\ndescription: Count", "body");
    fs::write(library.join("count/second.txt"), "x").expect("second file");
    write_skill(&library, "total", "name: Total\ndescription: Total", "body");
    fs::write(library.join("total/payload.txt"), "1234567890").expect("payload");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::with_config(
        database.pool().clone(),
        ScanConfig {
            max_file_bytes: 1024,
            max_total_bytes: 45,
            max_files: 1,
            max_preview_bytes: 1024,
            stability_attempts: 2,
        },
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 2);
    assert!(
        skills
            .iter()
            .all(|skill| skill.error_code.as_deref() == Some("FILE_LIMIT_EXCEEDED"))
    );
}

#[tokio::test]
async fn repeated_mutation_is_updating_and_keeps_last_good_revision() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "moving",
        "name: Moving\ndescription: Moving",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();
    let hook = Arc::new(|attempt: usize, skill_root: &std::path::Path| {
        fs::write(skill_root.join("moving.txt"), format!("version-{attempt}"))
            .expect("mutate during stability check");
    });
    let mutating = SkillHubService::with_config_and_hook(
        database.pool().clone(),
        ScanConfig {
            stability_attempts: 3,
            ..ScanConfig::default()
        },
        hook,
    );
    let report = mutating.scan_library().await.expect("bounded scan");
    assert_eq!(report.updating_count, 1);
    let detail = mutating.get_skill(&id).await.expect("retained detail");
    assert_eq!(detail.status, SkillStatus::Updating);
    assert_eq!(detail.error_code.as_deref(), Some("CONTENT_UPDATING"));
    assert_eq!(detail.revisions.len(), 1);
    assert_eq!(detail.current_files.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_escape_broken_loop_and_in_root_links_are_never_followed() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let outside = directory.path().join("outside.txt");
    fs::write(&outside, "secret").expect("outside file");
    for (folder, name) in [
        ("escape", "Escape"),
        ("broken", "Broken"),
        ("loop", "Loop"),
        ("inside", "Inside"),
    ] {
        write_skill(
            &library,
            folder,
            &format!("name: {name}\ndescription: test"),
            "body",
        );
    }
    fs::write(library.join("inside/real.txt"), "inside").expect("inside file");
    symlink(&outside, library.join("escape/link.txt")).expect("escape link");
    symlink("missing-target", library.join("broken/link.txt")).expect("broken link");
    symlink("loop-link", library.join("loop/loop-link")).expect("loop link");
    symlink("real.txt", library.join("inside/link.txt")).expect("in-root link");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skills = service.list_skills().await.expect("list");
    let code = |folder: &str| {
        skills
            .iter()
            .find(|skill| skill.folder == folder)
            .and_then(|skill| skill.error_code.as_deref())
    };
    assert_eq!(code("escape"), Some("PATH_ESCAPE"));
    assert_eq!(code("broken"), Some("ENTRY_MISSING"));
    assert_eq!(code("loop"), Some("SYMLINK_UNSUPPORTED"));
    assert_eq!(code("inside"), Some("SYMLINK_UNSUPPORTED"));
}

#[cfg(unix)]
#[tokio::test]
async fn preview_rejects_an_intermediate_symlink_added_after_indexing() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "preview-link",
        "name: Preview Link\ndescription: Preview Link",
        "body",
    );
    fs::create_dir(library.join("preview-link/references")).expect("references directory");
    fs::write(
        library.join("preview-link/references/data.txt"),
        "same bytes",
    )
    .expect("indexed data");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let id = service.list_skills().await.expect("list")[0].id.clone();

    fs::remove_dir_all(library.join("preview-link/references")).expect("remove indexed directory");
    fs::create_dir(library.join("replacement")).expect("replacement directory");
    fs::write(library.join("replacement/data.txt"), "same bytes").expect("same replacement bytes");
    symlink("../replacement", library.join("preview-link/references"))
        .expect("intermediate symlink");

    assert_eq!(
        service
            .preview_file(&id, "references/data.txt")
            .await
            .expect_err("intermediate link rejected")
            .code(),
        "SYMLINK_UNSUPPORTED"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn executable_script_and_remote_url_are_inert_data() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "inert",
        "name: Inert\ndescription: https://example.invalid/never-fetch",
        "URL is inert",
    );
    let side_effect = directory.path().join("must-not-exist");
    let script = library.join("inert/run.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", side_effect.display()),
    )
    .expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("executable mode");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    assert!(!side_effect.exists());
    let id = service.list_skills().await.expect("list")[0].id.clone();
    let detail = service.get_skill(&id).await.expect("detail");
    let script_file = detail
        .current_files
        .iter()
        .find(|file| file.relative_path == "run.sh")
        .expect("indexed script");
    assert!(script_file.executable);
    assert_eq!(script_file.kind, "script");
}

#[tokio::test]
async fn prompt_backup_replace_and_skill_scan_remain_isolated() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "isolated",
        "name: Isolated\ndescription: Isolated",
        "body",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let before = export_document(database.pool())
        .await
        .expect("export prompt data");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    let skill_id = service.list_skills().await.expect("list")[0].id.clone();
    commit_import(database.pool(), &before, ImportMode::Replace)
        .await
        .expect("replace prompt backup");
    assert_eq!(
        service
            .get_skill(&skill_id)
            .await
            .expect("skill survives")
            .revisions
            .len(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, Option<i64>>("SELECT SUM(copy_count) FROM prompts")
            .fetch_one(database.pool())
            .await
            .expect("prompt counts")
            .unwrap_or(0),
        0
    );
}

#[tokio::test]
async fn manual_scan_records_completed_job_and_logs() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("scan empty root");
    assert_eq!(report.valid_count, 0);

    let repository = SkillHubRepository::new(database.pool().clone());
    let (state, log_count): (String, i64) = sqlx::query_as(
        "SELECT j.state, COUNT(l.id) FROM sh_operation_jobs j JOIN sh_operation_logs l ON l.job_id = j.id WHERE j.id = ? GROUP BY j.id",
    )
    .bind(&report.job_id)
    .fetch_one(repository.pool())
    .await
    .expect("job and logs");
    assert_eq!(state, "completed");
    assert!(log_count >= 2);
}

#[tokio::test]
async fn list_query_filters_keyword_and_status_with_stable_dto() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "alpha",
        "name: Alpha Tool\ndescription: Finds Needles",
        "body",
    );
    fs::create_dir(library.join("invalid")).expect("invalid folder");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");

    assert_eq!(
        service
            .query_skills(SkillListQuery::default())
            .await
            .expect("all")
            .len(),
        2
    );
    let keyword = service
        .query_skills(SkillListQuery {
            keyword: Some("NEEDLES".to_string()),
            statuses: None,
        })
        .await
        .expect("description search");
    assert_eq!(keyword.len(), 1);
    assert_eq!(keyword[0].name.as_deref(), Some("Alpha Tool"));
    let invalid = service
        .query_skills(SkillListQuery {
            keyword: None,
            statuses: Some(vec![SkillStatus::Invalid]),
        })
        .await
        .expect("status search");
    assert_eq!(invalid.len(), 1);
    assert_eq!(invalid[0].folder, "invalid");

    let json = serde_json::to_value(SkillListQuery {
        keyword: Some("alpha".into()),
        statuses: Some(vec![SkillStatus::Valid]),
    })
    .expect("serialize query");
    assert_eq!(json["keyword"], "alpha");
    assert_eq!(json["statuses"][0], "valid");
}

#[tokio::test]
async fn configure_and_scan_operations_are_audited_without_raw_paths() {
    let directory = tempdir().expect("temporary directory");
    let first = directory.path().join("first-library");
    let second = directory.path().join("second-library");
    fs::create_dir(&first).expect("first library");
    fs::create_dir(&second).expect("second library");
    let missing = directory.path().join("private-missing-library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());

    service
        .configure_library(first.to_string_lossy().into_owned())
        .await
        .expect("first configure");
    assert_eq!(
        service
            .configure_library(missing.to_string_lossy().into_owned())
            .await
            .expect_err("invalid configure")
            .code(),
        "ENTRY_MISSING"
    );
    service
        .configure_library(second.to_string_lossy().into_owned())
        .await
        .expect("reselect");
    service.scan_library().await.expect("scan");

    let jobs: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT kind, state, input_hash, safe_summary FROM sh_operation_jobs ORDER BY started_at, rowid",
    )
    .fetch_all(database.pool())
    .await
    .expect("operation jobs");
    assert_eq!(
        jobs.iter()
            .map(|(kind, state, _, _)| (kind.as_str(), state.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("configure", "completed"),
            ("configure", "failed"),
            ("configure", "completed"),
            ("scan", "completed"),
        ]
    );
    assert!(jobs.iter().all(|(_, _, hash, _)| hash.len() == 64));
    let unsafe_path = directory.path().to_string_lossy();
    assert!(
        jobs.iter()
            .all(|(_, _, _, summary)| !summary.contains(unsafe_path.as_ref()))
    );
    let logs: Vec<String> = sqlx::query_scalar(
        "SELECT safe_detail FROM sh_operation_logs ORDER BY occurred_at, sequence",
    )
    .fetch_all(database.pool())
    .await
    .expect("operation logs");
    assert!(logs.len() >= 8);
    assert!(
        logs.iter()
            .all(|detail| !detail.contains(unsafe_path.as_ref()))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn backslash_root_child_is_opaque_and_bad_neighbor_does_not_abort_scan() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(
        &library,
        "valid\\folder",
        "name: Backslash Folder\ndescription: platform-valid child",
        "body",
    );
    fs::create_dir(library.join("bad-neighbor")).expect("bad neighbor");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service.scan_library().await.expect("partial scan succeeds");
    assert_eq!(report.valid_count, 1);
    assert_eq!(report.invalid_count, 1);
    let skills = service.list_skills().await.expect("list");
    assert_eq!(skills.len(), 2);
    assert!(
        skills
            .iter()
            .any(|item| { item.folder == "valid\\folder" && item.status == SkillStatus::Valid })
    );
}

#[tokio::test]
async fn unknown_database_enum_values_fail_closed() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    write_skill(&library, "one", "name: One\ndescription: One", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    service.scan_library().await.expect("scan");
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(database.pool())
        .await
        .expect("enable corruption fixture");
    sqlx::query("UPDATE sh_skills SET status = 'future_status'")
        .execute(database.pool())
        .await
        .expect("corrupt status");
    assert_eq!(
        service
            .list_skills()
            .await
            .expect_err("unknown skill status rejected")
            .code(),
        "DATABASE_ERROR"
    );
    sqlx::query("UPDATE sh_skills SET status = 'valid', error_code = NULL, error_message = NULL")
        .execute(database.pool())
        .await
        .expect("restore skill status");
    sqlx::query("UPDATE sh_libraries SET status = 'future_status'")
        .execute(database.pool())
        .await
        .expect("corrupt library status");
    assert_eq!(
        service
            .get_library()
            .await
            .expect_err("unknown library status rejected")
            .code(),
        "DATABASE_ERROR"
    );
}

#[test]
fn command_boundary_types_and_registered_command_names_are_stable() {
    let query = SkillListQuery {
        keyword: Some("needle".into()),
        statuses: Some(vec![SkillStatus::Valid]),
    };
    let query_json = serde_json::to_value(query).expect("query json");
    assert!(query_json.get("keyword").is_some());
    assert!(query_json.get("statuses").is_some());
    assert!(query_json.get("status_list").is_none());

    let payload: ErrorPayload = AppError::skill_hub("PATH_ESCAPE", "安全消息").into();
    assert_eq!(payload.code, "PATH_ESCAPE");
    assert_eq!(payload.message, "安全消息");
    assert_eq!(
        serde_json::to_value(&payload).expect("error json"),
        serde_json::json!({"code": "PATH_ESCAPE", "message": "安全消息"})
    );

    assert_eq!(
        serde_json::to_value(skill_hub_change_event("configured", "library", None))
            .expect("configured event"),
        serde_json::json!({"action":"configured", "libraryId":"library", "jobId":null})
    );
    assert_eq!(
        serde_json::to_value(skill_hub_change_event(
            "scanned",
            "library",
            Some("job".to_string())
        ))
        .expect("scanned event"),
        serde_json::json!({"action":"scanned", "libraryId":"library", "jobId":"job"})
    );

    let lib_source = include_str!("../lib.rs");
    for command in [
        "skill_hub_get_library",
        "skill_hub_list_codex_roots",
        "skill_hub_register_codex_root",
        "skill_hub_register_codex_workspace",
        "skill_hub_associate_codex_root",
        "skill_hub_configure_library",
        "skill_hub_scan_library",
        "skill_hub_list_skills",
        "skill_hub_get_skill",
        "skill_hub_preview_file",
        "skill_hub_preview_restore",
        "skill_hub_confirm_restore",
        "skill_hub_settle_restore",
        "skill_hub_preview_local_import",
        "skill_hub_preview_local_migration",
        "skill_hub_list_migrations",
        "skill_hub_confirm_migration",
        "skill_hub_manage_migration",
        "skill_hub_cancel_import_preview",
    ] {
        assert_eq!(
            lib_source
                .matches(&format!("skill_hub_commands::{command}"))
                .count(),
            1,
            "{command} must be registered exactly once"
        );
    }
}

#[tokio::test]
async fn blocking_task_panic_marks_scan_job_and_library_failed() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("create library");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(|point, _| {
            if point == FsRacePoint::BeforeOpenRoot {
                panic!("deterministic join failure");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    assert_eq!(
        service
            .scan_library()
            .await
            .expect_err("join failure")
            .code(),
        "ROOT_UNVERIFIED"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM sh_operation_jobs WHERE kind = 'scan' ORDER BY started_at DESC LIMIT 1",
        )
        .fetch_one(database.pool())
        .await
        .expect("job state"),
        "failed"
    );
    assert_eq!(
        service
            .get_library()
            .await
            .expect("library")
            .expect("configured")
            .status,
        LibraryStatus::Error
    );
}

#[cfg(unix)]
#[tokio::test]
async fn root_swap_before_capability_open_never_reads_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let saved = directory.path().join("saved-library");
    let external = directory.path().join("external");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&external).expect("external");
    write_skill(
        &library,
        "inside",
        "name: Inside\ndescription: Safe",
        "safe",
    );
    write_skill(
        &external,
        "outside",
        "name: Outside\ndescription: Secret",
        "EXTERNAL_SECRET_BYTES",
    );
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let library_for_hook = library.clone();
    let saved_for_hook = saved.clone();
    let external_for_hook = external.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, _| {
            if point == FsRacePoint::BeforeOpenRoot && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::rename(&library_for_hook, &saved_for_hook).expect("move authorized root");
                symlink(&external_for_hook, &library_for_hook).expect("swap root to symlink");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    assert_eq!(
        service
            .scan_library()
            .await
            .expect_err("swapped root rejected")
            .code(),
        "ROOT_UNVERIFIED"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_revisions")
            .fetch_one(database.pool())
            .await
            .expect("revision count"),
        0
    );
    let manifests: Vec<String> = sqlx::query_scalar("SELECT manifest_json FROM sh_skill_revisions")
        .fetch_all(database.pool())
        .await
        .expect("manifests");
    assert!(
        manifests
            .iter()
            .all(|value| !value.contains("EXTERNAL_SECRET_BYTES"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_swap_before_nofollow_open_never_hashes_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::write(library.join("race/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("outside-secret.txt");
    fs::write(&outside, "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/data.txt");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenScanFile
                && logical == std::path::Path::new("race/data.txt")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_file(&target).expect("remove safe file");
                symlink(&outside_for_hook, &target).expect("swap to outside symlink");
            }
        }),
    );
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    let report = service
        .scan_library()
        .await
        .expect("scan records invalid skill");
    assert_eq!(report.invalid_count, 1);
    let detail = service
        .get_skill(&service.list_skills().await.expect("list")[0].id)
        .await
        .expect("detail");
    assert!(matches!(
        detail.error_code.as_deref(),
        Some("PATH_ESCAPE" | "SYMLINK_UNSUPPORTED")
    ));
    assert!(detail.revisions.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn preview_swap_before_nofollow_open_never_returns_external_bytes() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::write(library.join("race/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("outside-secret.txt");
    fs::write(&outside, "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/data.txt");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenPreviewFile
                && logical == std::path::Path::new("race/data.txt")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_file(&target).expect("remove safe file");
                symlink(&outside_for_hook, &target).expect("swap to outside symlink");
            }
        }),
    );
    let error = service
        .preview_file(&id, "data.txt")
        .await
        .expect_err("swapped preview rejected");
    assert!(matches!(
        error.code(),
        "PATH_ESCAPE" | "SYMLINK_UNSUPPORTED"
    ));
    assert!(!error.to_string().contains("EXTERNAL_SECRET_BYTES"));
}

#[cfg(unix)]
#[tokio::test]
async fn intermediate_swap_after_metadata_never_opens_external_directory() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    fs::create_dir(&library).expect("library");
    write_skill(&library, "race", "name: Race\ndescription: Race", "body");
    fs::create_dir(library.join("race/references")).expect("references");
    fs::write(library.join("race/references/data.txt"), "safe bytes").expect("safe data");
    let outside = directory.path().join("external-directory");
    fs::create_dir(&outside).expect("external directory");
    fs::write(outside.join("data.txt"), "EXTERNAL_SECRET_BYTES").expect("secret");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = SkillHubService::new(database.pool().clone());
    baseline
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure");
    baseline.scan_library().await.expect("baseline scan");
    let id = baseline.list_skills().await.expect("list")[0].id.clone();

    let fired = Arc::new(AtomicBool::new(false));
    let fired_for_hook = fired.clone();
    let target = library.join("race/references");
    let outside_for_hook = outside.clone();
    let service = SkillHubService::with_race_hook(
        database.pool().clone(),
        Arc::new(move |point, logical| {
            if point == FsRacePoint::BeforeOpenPreviewDirectory
                && logical == std::path::Path::new("race/references")
                && !fired_for_hook.swap(true, Ordering::SeqCst)
            {
                fs::remove_dir_all(&target).expect("remove authorized directory");
                symlink(&outside_for_hook, &target).expect("swap intermediate to symlink");
            }
        }),
    );
    let error = service
        .preview_file(&id, "references/data.txt")
        .await
        .expect_err("swapped intermediate rejected");
    assert!(matches!(
        error.code(),
        "PATH_ESCAPE" | "SYMLINK_UNSUPPORTED"
    ));
    assert!(!error.to_string().contains("EXTERNAL_SECRET_BYTES"));
}

#[tokio::test]
async fn migration_preview_binds_a_new_source_and_changes_when_the_parent_is_replaced() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let parent = root.join("external");
    let control = root.join("control");
    fs::create_dir(&library).unwrap();
    fs::create_dir(&control).unwrap();
    write_skill(
        &parent,
        "local",
        "name: Local\ndescription: Migrate safely",
        "body",
    );
    let path = parent.join("local").display().to_string();
    let database = Database::connect_path(control.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    let before = sqlite_fact_counts(database.pool()).await;
    let first = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    assert_eq!(
        first.action,
        crate::skill_hub::migration_preview::MigrationAction::PublishNew
    );
    assert_eq!(
        first,
        service
            .preview_local_migration(path.clone(), &control)
            .await
            .unwrap()
    );
    assert_eq!(first.import.classification, ImportClassification::New);
    assert!(first.source_parent_identity.is_some());

    let moved_parent = root.join("old-external");
    fs::rename(&parent, &moved_parent).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::rename(moved_parent.join("local"), parent.join("local")).unwrap();
    let reparented = service
        .preview_local_migration(path, &control)
        .await
        .unwrap();
    assert_eq!(
        first.import.source.identity,
        reparented.import.source.identity
    );
    assert_eq!(first.import.plan_hash, reparented.import.plan_hash);
    assert_ne!(
        first.source_parent_identity,
        reparented.source_parent_identity
    );
    assert_ne!(first.migration_hash, reparented.migration_hash);
    assert_eq!(before, sqlite_fact_counts(database.pool()).await);
    assert!(!control.join("skill_hub").exists());
    assert!(!library.join("local").exists());
    write_skill(
        &control,
        "app-owned",
        "name: App owned
description: Outside migration scope",
        "private",
    );
    let overlap = service
        .preview_local_migration(control.join("app-owned").display().to_string(), &control)
        .await
        .unwrap();
    assert_eq!(overlap.block_reason.as_deref(), Some("OVERLAPPING_ROOTS"));
    let private_library = control.join("skill_hub/private-library");
    fs::create_dir_all(&private_library).unwrap();
    service
        .configure_library(private_library.display().to_string())
        .await
        .unwrap();
    let overlap = service
        .preview_local_migration(parent.join("local").display().to_string(), &control)
        .await
        .unwrap();
    assert_eq!(overlap.block_reason.as_deref(), Some("OVERLAPPING_ROOTS"));
}

#[tokio::test]
async fn migration_preview_reuses_only_one_verified_index_and_blocks_conflicts_and_extra_entries() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let source = root.join("external");
    let control = root.join("control");
    fs::create_dir(&control).unwrap();
    let contents = "name: Same\ndescription: Verified duplicate";
    write_skill(&library, "managed", contents, "body");
    write_skill(&source, "local", contents, "body");
    let path = source.join("local").display().to_string();
    let database = Database::connect_path(control.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    let preview = || service.preview_local_migration(path.clone(), &control);
    let unindexed = preview().await.unwrap();
    assert_eq!(
        unindexed.block_reason.as_deref(),
        Some("DUPLICATE_UNVERIFIED")
    );
    service.scan_library().await.unwrap();
    let reuse = preview().await.unwrap();
    assert_eq!(
        reuse.action,
        crate::skill_hub::migration_preview::MigrationAction::ReuseExisting
    );
    assert!(reuse.target_identity.is_some());
    assert!(reuse.import.target.existing_skill_id.is_some());
    assert!(reuse.requires_ownership_confirmation);

    write_skill(&library, "second", contents, "body");
    assert_eq!(
        preview().await.unwrap().block_reason.as_deref(),
        Some("DUPLICATE_AMBIGUOUS")
    );
    fs::remove_file(library.join("second/SKILL.md")).unwrap();
    fs::remove_dir(library.join("second")).unwrap();
    write_skill(&library, "second", contents, "other content");
    assert_eq!(
        preview().await.unwrap().block_reason.as_deref(),
        Some("NAME_CONFLICT")
    );
    fs::remove_file(library.join("second/SKILL.md")).unwrap();
    fs::remove_dir(library.join("second")).unwrap();

    fs::create_dir(source.join("local/empty-untracked")).unwrap();
    let untracked = preview().await.unwrap();
    assert_eq!(untracked.block_reason.as_deref(), Some("SOURCE_UNVERIFIED"));
    assert!(source.join("local/empty-untracked").is_dir());
    assert!(!control.join("skill_hub").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn migration_confirmation_reopens_after_central_checkpoint_failure() {
    use crate::skill_hub::{
        migration_confirm::confirm_central_migration, repositories::SkillHubRepository,
    };
    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let parent = root.join("external");
    let control = root.join("control");
    fs::create_dir(&library).unwrap();
    fs::create_dir(&control).unwrap();
    write_skill(
        &parent,
        "local",
        "name: Local\ndescription: Migrate safely",
        "body",
    );
    let source = parent.join("local/SKILL.md");
    let original = fs::read(&source).unwrap();
    let path = parent.join("local").display().to_string();
    let db_path = control.join("promptdock.sqlite3");
    let db = Database::connect_path(&db_path).await.unwrap();
    let service = SkillHubService::new(db.pool().clone());
    let repo = SkillHubRepository::new(db.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    let preview = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        confirm_central_migration(
            &service,
            &repo,
            &control,
            &id,
            &path,
            &preview.migration_hash,
            false
        )
        .await
        .unwrap_err()
        .code(),
        "APPROVAL_REQUIRED"
    );
    fs::write(&source, [original.as_slice(), b"\nchanged"].concat()).unwrap();
    assert_eq!(
        confirm_central_migration(
            &service,
            &repo,
            &control,
            &id,
            &path,
            &preview.migration_hash,
            true
        )
        .await
        .unwrap_err()
        .code(),
        "BASE_STALE"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_migrations")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        0
    );
    assert!(!library.join("local").exists());
    fs::write(&source, &original).unwrap();

    sqlx::query("CREATE TRIGGER stop_central_migration BEFORE UPDATE ON sh_skill_migrations BEGIN SELECT RAISE(ABORT, 'interrupted'); END").execute(db.pool()).await.unwrap();
    assert_eq!(
        confirm_central_migration(
            &service,
            &repo,
            &control,
            &id,
            &path,
            &preview.migration_hash,
            true
        )
        .await
        .unwrap_err()
        .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM sh_skill_migrations WHERE id = ?")
            .bind(&id)
            .fetch_one(db.pool())
            .await
            .unwrap(),
        "approved"
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    assert_eq!(fs::read(library.join("local/SKILL.md")).unwrap(), original);
    drop(repo);
    drop(service);
    db.close().await;

    let db = Database::connect_path(&db_path).await.unwrap();
    let service = SkillHubService::new(db.pool().clone());
    let repo = SkillHubRepository::new(db.pool().clone());
    sqlx::query("DROP TRIGGER stop_central_migration")
        .execute(db.pool())
        .await
        .unwrap();
    let first = confirm_central_migration(
        &service,
        &repo,
        &control,
        &id,
        &path,
        &preview.migration_hash,
        true,
    )
    .await
    .unwrap();
    let retry = confirm_central_migration(
        &service,
        &repo,
        &control,
        &id,
        &path,
        &preview.migration_hash,
        true,
    )
    .await
    .unwrap();
    assert_eq!(first, retry);
    assert_eq!(
        confirm_central_migration(&service, &repo, &control, &id, &path, &"0".repeat(64), true)
            .await
            .unwrap_err()
            .code(),
        "MIGRATION_CONFLICT"
    );

    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT state FROM sh_skill_migrations WHERE id = ?")
            .bind(&id)
            .fetch_one(db.pool())
            .await
            .unwrap(),
        "central_verified"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operations")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operation_events")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        7
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    crate::skill_hub::migration_confirm::archive::archive_migration_source(&repo, &id)
        .await
        .unwrap();
    assert!(!source.exists());
    crate::skill_hub::migration_confirm::confirm_and_archive(
        &service,
        &repo,
        &control,
        &id,
        &path,
        &preview.migration_hash,
        true,
    )
    .await
    .unwrap();
    crate::skill_hub::migration_confirm::resume_migration(&service, &repo, &control, &id)
        .await
        .unwrap();

    assert_eq!(
        fs::read(parent.join(format!(".promptdock-migrated-{id}/SKILL.md"))).unwrap(),
        original
    );
    assert_eq!(fs::read(library.join("local/SKILL.md")).unwrap(), original);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn migration_confirmation_reuses_existing_central_skill_without_import() {
    use crate::skill_hub::{
        migration_confirm::confirm_central_migration, repositories::SkillHubRepository,
    };
    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let parent = root.join("external");
    let control = root.join("control");
    fs::create_dir(&control).unwrap();
    let fm = "name: Same\ndescription: Reuse verified copy";
    write_skill(&library, "central", fm, "same body");
    write_skill(&parent, "incoming", fm, "same body");
    let path = parent.join("incoming").display().to_string();
    let db = Database::connect_path(control.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(db.pool().clone());
    let repo = SkillHubRepository::new(db.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    service.scan_library().await.unwrap();
    let preview = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let confirmed = confirm_central_migration(
        &service,
        &repo,
        &control,
        &id,
        &path,
        &preview.migration_hash,
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        Some(confirmed.skill_id),
        preview.import.target.existing_skill_id
    );
    assert_eq!(Some(confirmed.target_identity), preview.target_identity);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_import_operations")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sh_skill_revisions")
            .fetch_one(db.pool())
            .await
            .unwrap(),
        1
    );
    assert!(parent.join("incoming/SKILL.md").is_file());
    assert!(!library.join("incoming").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn migration_archive_recovers_both_directions_and_preserves_occupied_names() {
    use crate::skill_hub::{
        import_recovery::RecoveryOutcome,
        migration_confirm::{
            archive::{
                archive_migration_source, archive_migration_source_with_hook,
                recover_migration_archives, restore_migration_source,
            },
            confirm_central_migration,
            end::end_migration,
        },
        repositories::SkillHubRepository,
    };
    use std::os::unix::fs::MetadataExt;

    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let parent = root.join("external");
    let control = root.join("control");
    fs::create_dir(&control).unwrap();
    let fm = "name: Same\ndescription: Reuse verified copy";
    write_skill(&library, "central", fm, "same body");
    write_skill(&parent, "incoming", fm, "same body");
    let original = parent.join("incoming");
    let bytes = fs::read(original.join("SKILL.md")).unwrap();
    let inode = fs::metadata(&original).unwrap().ino();
    let path = original.display().to_string();
    let db_path = control.join("promptdock.sqlite3");
    let db = Database::connect_path(&db_path).await.unwrap();
    let service = SkillHubService::new(db.pool().clone());
    let repo = SkillHubRepository::new(db.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    service.scan_library().await.unwrap();
    let preview = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let archive = parent.join(format!(".promptdock-migrated-{id}"));
    assert!(archive_migration_source(&repo, &id).await.is_err());
    confirm_central_migration(
        &service,
        &repo,
        &control,
        &id,
        &path,
        &preview.migration_hash,
        true,
    )
    .await
    .unwrap();
    fs::create_dir(&archive).unwrap();
    fs::write(archive.join("unknown"), b"unowned").unwrap();
    assert!(archive_migration_source(&repo, &id).await.is_err());
    assert_eq!(fs::read(archive.join("unknown")).unwrap(), b"unowned");
    assert_eq!(fs::metadata(&original).unwrap().ino(), inode);
    fs::rename(&archive, parent.join("retained-unknown")).unwrap();
    let pending = recover_migration_archives(&repo).await.unwrap();
    assert_eq!(pending[0].outcome, RecoveryOutcome::AwaitingConfirmation);
    assert!(original.exists() && !archive.exists());

    let central = library.join("central/SKILL.md");
    fs::write(&central, b"external central edit").unwrap();
    assert!(archive_migration_source(&repo, &id).await.is_err());
    assert!(original.exists() && !archive.exists());
    fs::write(&central, &bytes).unwrap();
    let late = b"late source edit";
    assert_eq!(
        archive_migration_source_with_hook(&repo, &id, || fs::write(
            original.join("SKILL.md"),
            late
        )
        .unwrap())
        .await
        .unwrap_err()
        .code(),
        "BASE_STALE"
    );
    assert_eq!(fs::metadata(&original).unwrap().ino(), inode);
    assert_eq!(fs::read(original.join("SKILL.md")).unwrap(), late);
    assert!(!archive.exists());
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM sh_skill_migration_archives WHERE migration_id = ?"
        )
        .bind(&id)
        .fetch_one(db.pool())
        .await
        .unwrap(),
        "prepared"
    );
    fs::write(original.join("SKILL.md"), &bytes).unwrap();

    sqlx::query("CREATE TRIGGER stop_archive BEFORE UPDATE ON sh_skill_migration_archives WHEN NEW.state = 'archived' BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(db.pool()).await.unwrap();
    assert_eq!(
        archive_migration_source(&repo, &id)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert!(!original.exists());
    assert_eq!(fs::metadata(&archive).unwrap().ino(), inode);
    assert_eq!(
        end_migration(&service, &repo, &control, &id)
            .await
            .unwrap_err()
            .code(),
        "MIGRATION_RECOVERY_REQUIRED"
    );

    drop(repo);
    drop(service);
    db.close().await;

    let db = Database::connect_path(&db_path).await.unwrap();
    let repo = SkillHubRepository::new(db.pool().clone());
    sqlx::query("DROP TRIGGER stop_archive")
        .execute(db.pool())
        .await
        .unwrap();
    let recovered = recover_migration_archives(&repo).await.unwrap();
    assert_eq!(recovered[0].outcome, RecoveryOutcome::Completed);
    archive_migration_source(&repo, &id).await.unwrap();
    assert_eq!(fs::read(archive.join("SKILL.md")).unwrap(), bytes);
    fs::create_dir(&original).unwrap();
    fs::write(original.join("unknown"), b"replacement").unwrap();
    assert!(restore_migration_source(&repo, &id).await.is_err());
    assert_eq!(fs::read(original.join("unknown")).unwrap(), b"replacement");
    assert_eq!(fs::metadata(&archive).unwrap().ino(), inode);
    fs::rename(&original, parent.join("retained-replacement")).unwrap();

    fs::write(&central, b"external edit after archival").unwrap();
    sqlx::query("CREATE TRIGGER stop_restore_archive BEFORE UPDATE ON sh_skill_migration_archives WHEN NEW.state = 'restored' BEGIN SELECT RAISE(ABORT, 'interrupted'); END")
        .execute(db.pool()).await.unwrap();
    assert_eq!(
        restore_migration_source(&repo, &id)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(fs::metadata(&original).unwrap().ino(), inode);
    assert!(!archive.exists());
    drop(repo);
    db.close().await;

    let db = Database::connect_path(&db_path).await.unwrap();
    let repo = SkillHubRepository::new(db.pool().clone());
    sqlx::query("DROP TRIGGER stop_restore_archive")
        .execute(db.pool())
        .await
        .unwrap();
    let recovered = recover_migration_archives(&repo).await.unwrap();
    assert_eq!(recovered[0].outcome, RecoveryOutcome::Completed);
    restore_migration_source(&repo, &id).await.unwrap();
    assert!(archive_migration_source(&repo, &id).await.is_err());
    assert_eq!(fs::read(original.join("SKILL.md")).unwrap(), bytes);
    assert_eq!(fs::read(central).unwrap(), b"external edit after archival");
    assert_eq!(
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM sh_skill_migration_archives WHERE migration_id = ?"
        )
        .bind(&id)
        .fetch_one(db.pool())
        .await
        .unwrap(),
        "restored"
    );
    let service = SkillHubService::new(db.pool().clone());
    end_migration(&service, &repo, &control, &id).await.unwrap();
    assert_eq!(
        archive_migration_source(&repo, &id)
            .await
            .unwrap_err()
            .code(),
        "MIGRATION_ENDED"
    );
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(db.pool())
            .await
            .unwrap()
            .is_empty()
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn migration_end_preserves_external_edits_and_releases_source_atomically() {
    use crate::skill_hub::{
        migration_confirm::{confirm_central_migration, end::end_migration},
        repositories::SkillHubRepository,
    };
    use std::os::unix::fs::MetadataExt;
    let temp = tempdir().unwrap();
    let root = temp.path();
    let library = root.join("library");
    let parent = root.join("external");
    let control = root.join("control");
    fs::create_dir(&library).unwrap();
    fs::create_dir(&control).unwrap();
    write_skill(
        &parent,
        "local",
        "name: Local\ndescription: Migration",
        "body",
    );
    let source = parent.join("local");
    let inode = fs::metadata(&source).unwrap().ino();
    let path = source.display().to_string();
    let db = Database::connect_path(control.join("promptdock.sqlite3"))
        .await
        .unwrap();
    let service = SkillHubService::new(db.pool().clone());
    let repo = SkillHubRepository::new(db.pool().clone());
    service
        .configure_library(library.display().to_string())
        .await
        .unwrap();
    let preview = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "CREATE TRIGGER stop_child BEFORE INSERT ON sh_import_operation_events
        WHEN NEW.code = 'IMPORT_BACKED_UP' BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert!(
        confirm_central_migration(
            &service,
            &repo,
            &control,
            &id,
            &path,
            &preview.migration_hash,
            true
        )
        .await
        .is_err()
    );
    assert_eq!(
        repo.get_import_operation(&id)
            .await
            .unwrap()
            .unwrap()
            .state
            .as_str(),
        "prepared"
    );
    sqlx::query("DROP TRIGGER stop_child")
        .execute(db.pool())
        .await
        .unwrap();
    write_skill(
        &parent,
        "local",
        "name: Local\ndescription: Migration",
        "external edit",
    );
    let edited = fs::read(source.join("SKILL.md")).unwrap();
    sqlx::query(
        "CREATE TRIGGER stop_end BEFORE UPDATE OF ended_at ON sh_skill_migrations
        BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert_eq!(
        end_migration(&service, &repo, &control, &id)
            .await
            .unwrap_err()
            .code(),
        "DATABASE_ERROR"
    );
    assert_eq!(
        repo.get_import_operation(&id)
            .await
            .unwrap()
            .unwrap()
            .state
            .as_str(),
        "prepared"
    );
    sqlx::query("DROP TRIGGER stop_end")
        .execute(db.pool())
        .await
        .unwrap();
    end_migration(&service, &repo, &control, &id).await.unwrap();
    end_migration(&service, &repo, &control, &id).await.unwrap();
    assert_eq!(
        repo.get_import_operation(&id)
            .await
            .unwrap()
            .unwrap()
            .state
            .as_str(),
        "cancelled"
    );
    assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), edited);
    assert_eq!(fs::metadata(&source).unwrap().ino(), inode);
    assert!(!library.join("local").exists());
    let new_plan = service
        .preview_local_migration(path.clone(), &control)
        .await
        .unwrap();
    let new_id = uuid::Uuid::new_v4().to_string();
    assert_eq!(
        confirm_central_migration(
            &service,
            &repo,
            &control,
            &id,
            &path,
            &preview.migration_hash,
            true
        )
        .await
        .unwrap_err()
        .code(),
        "MIGRATION_ENDED"
    );
    confirm_central_migration(
        &service,
        &repo,
        &control,
        &new_id,
        &path,
        &new_plan.migration_hash,
        true,
    )
    .await
    .unwrap();
    assert_eq!(fs::read(library.join("local/SKILL.md")).unwrap(), edited);
    assert_eq!(fs::metadata(&source).unwrap().ino(), inode);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn migration_end_distinguishes_staged_from_published_switching() {
    use crate::skill_hub::{
        import_publish::{PublishFault, PublishOptions, publish_import_with_options},
        import_switch::checkpoint_import_switching,
        migration_confirm::{confirm_central_migration, end::end_migration},
        repositories::SkillHubRepository,
    };
    for moved in [false, true] {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let library = root.join("library");
        let parent = root.join("external");
        let control = root.join("control");
        fs::create_dir(&library).unwrap();
        fs::create_dir(&control).unwrap();
        write_skill(
            &parent,
            "local",
            "name: Local\ndescription: Migration",
            "body",
        );
        let path = parent.join("local").display().to_string();
        let db = Database::connect_path(control.join("promptdock.sqlite3"))
            .await
            .unwrap();
        let service = SkillHubService::new(db.pool().clone());
        let repo = SkillHubRepository::new(db.pool().clone());
        service
            .configure_library(library.display().to_string())
            .await
            .unwrap();
        let preview = service
            .preview_local_migration(path.clone(), &control)
            .await
            .unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "CREATE TRIGGER stop_switch BEFORE INSERT ON sh_import_operation_events
            WHEN NEW.code = 'IMPORT_SWITCHING' BEGIN SELECT RAISE(ABORT, 'interrupted'); END",
        )
        .execute(db.pool())
        .await
        .unwrap();
        assert!(
            confirm_central_migration(
                &service,
                &repo,
                &control,
                &id,
                &path,
                &preview.migration_hash,
                true
            )
            .await
            .is_err()
        );
        sqlx::query("DROP TRIGGER stop_switch")
            .execute(db.pool())
            .await
            .unwrap();
        checkpoint_import_switching(&service, &repo, &control, &id)
            .await
            .unwrap();
        if moved {
            assert!(
                publish_import_with_options(
                    &service,
                    &repo,
                    &control,
                    &id,
                    PublishOptions {
                        fault: Some(PublishFault::AfterRename),
                        ..PublishOptions::default()
                    },
                )
                .await
                .is_err()
            );
            assert!(end_migration(&service, &repo, &control, &id).await.is_err());
            assert_eq!(
                repo.get_import_operation(&id)
                    .await
                    .unwrap()
                    .unwrap()
                    .state
                    .as_str(),
                "switching"
            );
            assert!(library.join("local/SKILL.md").is_file());
        } else {
            let (reached, reached_rx) = tokio::sync::oneshot::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let publish = publish_import_with_options(
                &service,
                &repo,
                &control,
                &id,
                PublishOptions {
                    after_staged_check: Some(Box::new(move || {
                        reached.send(()).unwrap();
                        release_rx
                            .recv_timeout(std::time::Duration::from_secs(10))
                            .unwrap();
                    })),
                    ..PublishOptions::default()
                },
            );
            let cancel = async {
                reached_rx.await.unwrap();
                let result = end_migration(&service, &repo, &control, &id).await;
                release.send(()).unwrap();
                result
            };
            let (published, ended) = tokio::join!(publish, cancel);
            ended.unwrap();
            assert!(published.is_err());
            assert_eq!(
                repo.get_import_operation(&id)
                    .await
                    .unwrap()
                    .unwrap()
                    .state
                    .as_str(),
                "cancelled"
            );
            assert!(!library.join("local").exists());
        }
        assert!(parent.join("local/SKILL.md").is_file());
    }
}
