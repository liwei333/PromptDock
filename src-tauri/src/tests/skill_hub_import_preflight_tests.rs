use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio::sync::Barrier;

use crate::{
    db::Database,
    skill_hub::{
        domain::{ImportClassification, ImportPreviewPlanCore},
        import_plans::ImportPlanStore,
        import_preflight::{ValidatedImportPlan, consume_and_revalidate},
        services::{ScanConfig, SkillHubService},
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct FixtureFile {
    relative_path: String,
    sha256: String,
    size_bytes: u64,
    executable: bool,
}

fn write_skill(root: &Path, folder: &str, name: &str, description: &str, body: &str) {
    let directory = root.join(folder);
    fs::create_dir_all(&directory).expect("create Skill directory");
    fs::write(
        directory.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}"),
    )
    .expect("write SKILL.md");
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

async fn sqlite_fact_counts(pool: &sqlx::SqlitePool) -> Vec<(String, i64)> {
    let mut counts = Vec::new();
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
        let count = sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .expect("fact count");
        counts.push((table.to_string(), count));
    }
    counts
}

async fn configured_service(database: &Database, library: &Path) -> SkillHubService {
    let service = SkillHubService::new(database.pool().clone());
    service
        .configure_library(library.to_string_lossy().into_owned())
        .await
        .expect("configure temporary library");
    service
        .scan_library()
        .await
        .expect("scan temporary library");
    service
}

async fn issue_plan(
    service: &SkillHubService,
    store: &Mutex<ImportPlanStore>,
    source: &Path,
) -> (String, ImportPreviewPlanCore) {
    let canonical_source = fs::canonicalize(source).expect("canonical test source");
    let plan = service
        .preview_local_import(canonical_source.to_string_lossy().into_owned())
        .await
        .expect("create authoritative preview plan");
    let token = store.lock().expect("plan store").insert(plan.clone()).token;
    (token, plan)
}

fn refresh_plan_hash(plan: &mut ImportPreviewPlanCore) {
    let plan_bytes = serde_json::to_vec(&(
        &plan.source,
        plan.classification,
        &plan.target,
        &plan.ownership,
        &plan.diff,
        &plan.warnings,
        &plan.library_id,
        &plan.library_identity,
        &plan.baseline_hash,
    ))
    .expect("serialize preview plan");
    plan.plan_hash = format!("{:x}", Sha256::digest(&plan_bytes));
}

fn assert_plan_expired(error: &crate::domain::errors::AppError, secrets: &[&str]) {
    assert_eq!(error.code(), "PLAN_EXPIRED");
    let message = error.to_string();
    for secret in secrets {
        assert!(!message.contains(secret), "error leaked sensitive input");
    }
}

fn require_validated_type(plan: ValidatedImportPlan) -> ImportPreviewPlanCore {
    plan.into_plan()
}

#[tokio::test]
async fn preflight_consumes_and_revalidates_an_unchanged_new_plan_without_side_effects() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(
        &incoming,
        "new-skill",
        "New Skill",
        "Read-only preflight",
        "body",
    );
    fs::create_dir_all(incoming.join("new-skill/references")).expect("references");
    fs::write(incoming.join("new-skill/references/info.txt"), "reference").expect("reference file");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new-skill");
    let (token, original) = issue_plan(&service, &store, &source).await;
    assert_eq!(original.classification, ImportClassification::New);
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let validated = consume_and_revalidate(&store, &service, &token)
        .await
        .expect("unchanged new plan validates");
    assert_eq!(validated.plan(), &original);
    let validated_core = require_validated_type(validated);
    assert_eq!(validated_core, original);
    assert!(
        !store
            .lock()
            .expect("plan store")
            .contains_at(&token, std::time::Instant::now())
    );
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    let facts_after = sqlite_fact_counts(database.pool()).await;
    eprintln!(
        "preflight_evidence unchanged source_files={} central_files={} facts_before={facts_before:?} facts_after={facts_after:?}",
        source_before.len(),
        library_before.len(),
    );
    assert_eq!(facts_after, facts_before);
}

#[tokio::test]
async fn preflight_accepts_a_real_noncanonical_display_path_and_preserves_the_stored_plan() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    let display_parent = incoming.join("display-parent");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    fs::create_dir(&display_parent).expect("create display parent");
    write_skill(
        &incoming,
        "new-skill",
        "New Skill",
        "Noncanonical display path",
        "private body must not leak",
    );
    fs::write(incoming.join("new-skill/asset.txt"), "private asset").expect("asset");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new-skill");
    let display_source = display_parent.join("..").join("new-skill");
    assert!(display_source.is_absolute());
    let display_path = display_source.to_string_lossy().into_owned();
    let original = service
        .preview_local_import(display_path.clone())
        .await
        .expect("create production-equivalent preview plan");
    assert_eq!(original.classification, ImportClassification::New);
    assert_eq!(original.source.display_path, display_path);
    assert_ne!(
        original.source.display_path, original.source.canonical_path,
        "fixture must exercise a noncanonical display spelling"
    );
    assert_eq!(
        original.source.canonical_path,
        fs::canonicalize(&source)
            .expect("canonical source")
            .to_string_lossy()
    );
    let canonical_preview = service
        .preview_local_import(original.source.canonical_path.clone())
        .await
        .expect("preview canonical spelling");
    assert_ne!(
        original.plan_hash, canonical_preview.plan_hash,
        "display path spelling must be the only reason these valid hashes differ"
    );
    let issued = store.lock().expect("plan store").insert(original.clone());
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    assert_eq!(
        facts_before
            .iter()
            .find(|(table, _)| table == "sh_import_operations")
            .map(|(_, count)| *count),
        Some(0)
    );
    assert_eq!(
        facts_before
            .iter()
            .find(|(table, _)| table == "sh_import_operation_events")
            .map(|(_, count)| *count),
        Some(0)
    );

    let validated = consume_and_revalidate(&store, &service, &issued.token)
        .await
        .expect("display-only path normalization must remain valid");
    assert_eq!(validated.plan(), &original);
    assert_eq!(validated.into_plan(), original);
    assert!(
        !store
            .lock()
            .expect("plan store")
            .contains_at(&issued.token, std::time::Instant::now())
    );
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    let facts_after = sqlite_fact_counts(database.pool()).await;
    eprintln!(
        "preflight_evidence noncanonical_display source_files={} central_files={} facts_before={facts_before:?} facts_after={facts_after:?}",
        source_before.len(),
        library_before.len(),
    );
    assert_eq!(facts_after, facts_before);
}

#[tokio::test]
async fn preflight_rejects_a_material_warning_change_even_with_a_matching_plan_hash() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(
        &incoming,
        "new-skill",
        "New Skill",
        "Material warning comparison",
        "private body must not leak",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new-skill");
    let source_secret = source.to_string_lossy().into_owned();
    let mut stored_plan = service
        .preview_local_import(source_secret.clone())
        .await
        .expect("create authoritative preview plan");
    stored_plan
        .warnings
        .push("material server-side warning changed".to_string());
    refresh_plan_hash(&mut stored_plan);
    let issued = store.lock().expect("plan store").insert(stored_plan);

    let error = consume_and_revalidate(&store, &service, &issued.token)
        .await
        .expect_err("material warning mismatch must invalidate the plan");
    assert_eq!(error.code(), "BASE_STALE");
    assert!(!error.to_string().contains(&issued.token));
    assert!(!error.to_string().contains(&source_secret));
    let retry = consume_and_revalidate(&store, &service, &issued.token)
        .await
        .expect_err("failed material comparison must still consume the token");
    assert_plan_expired(&retry, &[&issued.token, &source_secret]);
}

#[tokio::test]
async fn preflight_fails_closed_when_source_content_or_identity_changes_and_never_restores_token() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    for folder in ["manifest-change", "asset-change", "identity-change"] {
        write_skill(&incoming, folder, folder, "stale source", "before");
        fs::write(incoming.join(folder).join("asset.txt"), "before").expect("asset");
    }

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());

    let manifest_source = incoming.join("manifest-change");
    let (manifest_token, _) = issue_plan(&service, &store, &manifest_source).await;
    fs::write(
        manifest_source.join("SKILL.md"),
        "---\nname: manifest-change\ndescription: stale source\n---\nafter",
    )
    .expect("mutate manifest");

    let asset_source = incoming.join("asset-change");
    let (asset_token, _) = issue_plan(&service, &store, &asset_source).await;
    fs::write(asset_source.join("asset.txt"), "after").expect("mutate asset");

    let identity_source = incoming.join("identity-change");
    let (identity_token, _) = issue_plan(&service, &store, &identity_source).await;
    fs::rename(&identity_source, incoming.join("identity-change-old")).expect("move old source");
    write_skill(
        &incoming,
        "identity-change",
        "identity-change",
        "stale source",
        "before",
    );
    fs::write(identity_source.join("asset.txt"), "before").expect("recreate asset");

    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    for (token, source) in [
        (&manifest_token, &manifest_source),
        (&asset_token, &asset_source),
        (&identity_token, &identity_source),
    ] {
        let source_before = fixture_manifest(source);
        let error = consume_and_revalidate(&store, &service, token)
            .await
            .expect_err("changed source must invalidate plan");
        assert_eq!(error.code(), "BASE_STALE");
        assert!(!error.to_string().contains(&source.to_string_lossy()[..]));
        let retry = consume_and_revalidate(&store, &service, token)
            .await
            .expect_err("failed preflight still consumes token");
        assert_plan_expired(&retry, &[token]);
        assert_eq!(fixture_manifest(source), source_before);
    }
    assert_eq!(fixture_manifest(&library), library_before);
    let facts_after = sqlite_fact_counts(database.pool()).await;
    eprintln!(
        "preflight_evidence stale_source central_files={} facts_before={facts_before:?} facts_after={facts_after:?}",
        library_before.len(),
    );
    assert_eq!(facts_after, facts_before);
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_detects_executable_bit_change_as_base_stale() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("create library");
    fs::create_dir(&incoming).expect("create incoming");
    write_skill(&incoming, "mode-change", "Mode Change", "mode", "body");
    let script = incoming.join("mode-change/run.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n").expect("script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).expect("initial mode");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let (token, _) = issue_plan(&service, &store, &incoming.join("mode-change")).await;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("changed mode");
    let source_before = fixture_manifest(&incoming.join("mode-change"));
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let error = consume_and_revalidate(&store, &service, &token)
        .await
        .expect_err("executable change must invalidate plan");
    assert_eq!(error.code(), "BASE_STALE");
    assert_eq!(
        fixture_manifest(&incoming.join("mode-change")),
        source_before
    );
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn preflight_fails_closed_when_target_occupancy_or_active_library_changes() {
    let directory = tempdir().expect("temporary directory");
    let first_library = directory.path().join("library-one");
    let second_library = directory.path().join("library-two");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&first_library).expect("first library");
    fs::create_dir(&second_library).expect("second library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(
        &incoming,
        "occupied-later",
        "Occupied Later",
        "target",
        "source",
    );
    write_skill(
        &incoming,
        "library-change",
        "Library Change",
        "library",
        "source",
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &first_library).await;
    let store = Mutex::new(ImportPlanStore::default());

    let (occupied_token, _) = issue_plan(&service, &store, &incoming.join("occupied-later")).await;
    write_skill(
        &first_library,
        "occupied-later",
        "Different Central Skill",
        "occupies target",
        "different",
    );
    let source_before = fixture_manifest(&incoming.join("occupied-later"));
    let library_before = fixture_manifest(&first_library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let error = consume_and_revalidate(&store, &service, &occupied_token)
        .await
        .expect_err("new target occupation must invalidate plan");
    assert_eq!(error.code(), "BASE_STALE");
    assert_eq!(
        fixture_manifest(&incoming.join("occupied-later")),
        source_before
    );
    assert_eq!(fixture_manifest(&first_library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);

    fs::remove_dir_all(first_library.join("occupied-later")).expect("restore empty first library");
    let (library_token, _) = issue_plan(&service, &store, &incoming.join("library-change")).await;
    service
        .configure_library(second_library.to_string_lossy().into_owned())
        .await
        .expect("change active library");
    service.scan_library().await.expect("scan second library");
    let source_before = fixture_manifest(&incoming.join("library-change"));
    let library_before = fixture_manifest(&second_library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let error = consume_and_revalidate(&store, &service, &library_token)
        .await
        .expect_err("active library change must invalidate plan");
    assert_eq!(error.code(), "BASE_STALE");
    assert_eq!(
        fixture_manifest(&incoming.join("library-change")),
        source_before
    );
    assert_eq!(fixture_manifest(&second_library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn preflight_rejects_every_non_new_classification_before_rereading_source() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&library, "duplicate-central", "Duplicate", "same", "same");
    write_skill(&library, "same-name", "Shared Name", "old", "old");
    write_skill(&library, "occupied", "Central Occupied", "old", "old");
    write_skill(&incoming, "duplicate-copy", "Duplicate", "same", "same");
    write_skill(&incoming, "new-name", "Shared Name", "new", "new");
    write_skill(&incoming, "occupied", "Incoming Occupied", "new", "new");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let cases = [
        (
            incoming.join("duplicate-copy"),
            ImportClassification::DuplicateContent,
        ),
        (
            incoming.join("new-name"),
            ImportClassification::NameConflict,
        ),
        (
            incoming.join("occupied"),
            ImportClassification::FolderConflict,
        ),
        (
            library.join("same-name"),
            ImportClassification::AlreadyManaged,
        ),
    ];
    let mut issued = Vec::new();
    for (source, expected) in cases {
        let (token, plan) = issue_plan(&service, &store, &source).await;
        assert_eq!(plan.classification, expected);
        issued.push((source, token));
    }
    for (source, _) in &issued {
        fs::remove_dir_all(source).expect("remove source after authoritative preview");
    }
    let incoming_before = fixture_manifest(&incoming);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    for (source, token) in issued {
        let error = consume_and_revalidate(&store, &service, &token)
            .await
            .expect_err("non-new plan requires explicit approval workflow");
        assert_eq!(error.code(), "APPROVAL_REQUIRED");
        let message = error.to_string();
        assert!(!message.contains(&source.to_string_lossy()[..]));
        assert!(!message.contains(&token));
    }
    assert_eq!(fixture_manifest(&incoming), incoming_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn preflight_returns_plan_expired_for_missing_cancelled_expired_consumed_or_restarted_tokens()
{
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "token lifecycle", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let source = incoming.join("new");
    let source_secret = source.to_string_lossy().into_owned();
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let missing_store = Mutex::new(ImportPlanStore::default());
    let missing_token = "missing-secret-token";
    let error = consume_and_revalidate(&missing_store, &service, missing_token)
        .await
        .expect_err("missing token");
    assert_plan_expired(&error, &[missing_token, &source_secret]);

    let cancelled_store = Mutex::new(ImportPlanStore::default());
    let (cancelled_token, _) = issue_plan(&service, &cancelled_store, &source).await;
    assert!(
        cancelled_store
            .lock()
            .expect("store")
            .cancel(&cancelled_token)
    );
    let error = consume_and_revalidate(&cancelled_store, &service, &cancelled_token)
        .await
        .expect_err("cancelled token");
    assert_plan_expired(&error, &[&cancelled_token, &source_secret]);

    let expired_store = Mutex::new(ImportPlanStore::new(Duration::ZERO, 2));
    let (expired_token, _) = issue_plan(&service, &expired_store, &source).await;
    let error = consume_and_revalidate(&expired_store, &service, &expired_token)
        .await
        .expect_err("expired token");
    assert_plan_expired(&error, &[&expired_token, &source_secret]);

    let consumed_store = Mutex::new(ImportPlanStore::default());
    let (consumed_token, _) = issue_plan(&service, &consumed_store, &source).await;
    assert!(
        consumed_store
            .lock()
            .expect("store")
            .take(&consumed_token)
            .is_some()
    );
    let error = consume_and_revalidate(&consumed_store, &service, &consumed_token)
        .await
        .expect_err("consumed token");
    assert_plan_expired(&error, &[&consumed_token, &source_secret]);

    let original_store = Mutex::new(ImportPlanStore::default());
    let (restart_token, _) = issue_plan(&service, &original_store, &source).await;
    let restarted_store = Mutex::new(ImportPlanStore::default());
    let error = consume_and_revalidate(&restarted_store, &service, &restart_token)
        .await
        .expect_err("restart loses in-memory token");
    assert_plan_expired(&error, &[&restart_token, &source_secret]);

    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_preflights_allow_exactly_one_consumer() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "concurrency", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Arc::new(Mutex::new(ImportPlanStore::default()));
    let source = incoming.join("new");
    let (token, original) = issue_plan(&service, &store, &source).await;
    let barrier = Arc::new(Barrier::new(3));
    let mut workers = Vec::new();
    for _ in 0..2 {
        let worker_store = Arc::clone(&store);
        let worker_service = service.clone();
        let worker_token = token.clone();
        let worker_barrier = Arc::clone(&barrier);
        workers.push(tokio::spawn(async move {
            worker_barrier.wait().await;
            consume_and_revalidate(worker_store.as_ref(), &worker_service, &worker_token).await
        }));
    }
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    barrier.wait().await;
    let first = workers.remove(0).await.expect("first worker");
    let second = workers.remove(0).await.expect("second worker");
    let results = [first, second];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| result
                .as_ref()
                .is_err_and(|error| error.code() == "PLAN_EXPIRED"))
            .count(),
        1
    );
    assert_eq!(
        results
            .into_iter()
            .find_map(Result::ok)
            .expect("one validated plan")
            .plan(),
        &original
    );
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_preserves_security_errors_and_consumes_the_plan() {
    use std::os::unix::fs::symlink;

    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(
        &incoming,
        "linked-later",
        "Linked Later",
        "security",
        "body",
    );
    write_skill(
        &incoming,
        "removed-later",
        "Removed Later",
        "security",
        "body",
    );
    fs::write(directory.path().join("outside.txt"), "secret").expect("outside");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("linked-later");
    let (token, _) = issue_plan(&service, &store, &source).await;
    let removed_source = incoming.join("removed-later");
    let (removed_token, _) = issue_plan(&service, &store, &removed_source).await;
    symlink(
        directory.path().join("outside.txt"),
        source.join("outside-link"),
    )
    .expect("add escaping symlink");
    fs::remove_dir_all(&removed_source).expect("remove source after preview");
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;

    let error = consume_and_revalidate(&store, &service, &token)
        .await
        .expect_err("unsafe source must be rejected");
    assert_eq!(error.code(), "PATH_ESCAPE");
    let retry = consume_and_revalidate(&store, &service, &token)
        .await
        .expect_err("security failure consumes token");
    assert_plan_expired(&retry, &[&token]);
    let removed_error = consume_and_revalidate(&store, &service, &removed_token)
        .await
        .expect_err("removed source must be rejected");
    assert_eq!(removed_error.code(), "ENTRY_MISSING");
    let removed_retry = consume_and_revalidate(&store, &service, &removed_token)
        .await
        .expect_err("missing source failure consumes token");
    assert_plan_expired(&removed_retry, &[&removed_token]);
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn preflight_preserves_content_updating_and_never_holds_store_lock_across_await() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "moving", "Moving", "updating", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let baseline = configured_service(&database, &library).await;
    let store = Arc::new(Mutex::new(ImportPlanStore::default()));
    let source = incoming.join("moving");
    let (token, _) = issue_plan(&baseline, &store, &source).await;
    let hook = Arc::new(|attempt: usize, source_root: &Path| {
        fs::write(source_root.join("moving.txt"), format!("version-{attempt}"))
            .expect("mutate during revalidation");
    });
    let updating = SkillHubService::with_config_and_hook(
        database.pool().clone(),
        ScanConfig {
            stability_attempts: 3,
            ..ScanConfig::default()
        },
        hook,
    );
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let observer_store = Arc::clone(&store);
    let observer = tokio::spawn(async move {
        tokio::task::yield_now().await;
        observer_store
            .try_lock()
            .map(|guard| guard.len())
            .map_err(|_| "store lock held across async revalidation")
    });

    let (result, observed) = tokio::join!(
        consume_and_revalidate(store.as_ref(), &updating, &token),
        observer
    );
    let error = result.expect_err("continuously changing source rejected");
    assert_eq!(error.code(), "CONTENT_UPDATING");
    assert_eq!(observed.expect("observer task"), Ok(0));
    assert_ne!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}

#[tokio::test]
async fn poisoned_plan_store_fails_as_plan_expired_without_leaking_inputs() {
    let directory = tempdir().expect("temporary directory");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = SkillHubService::new(database.pool().clone());
    let source = directory.path().join("source");
    let library = directory.path().join("library");
    fs::create_dir(&source).expect("source");
    fs::create_dir(&library).expect("library");
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let facts_before = sqlite_fact_counts(database.pool()).await;
    let store = Arc::new(Mutex::new(ImportPlanStore::default()));
    let poison_target = Arc::clone(&store);
    let _ = std::thread::spawn(move || {
        let _guard = poison_target.lock().expect("lock before poison");
        panic!("poison fixture");
    })
    .join();
    let secret_token = "secret-token-must-not-leak";

    let error = consume_and_revalidate(store.as_ref(), &service, secret_token)
        .await
        .expect_err("poisoned store rejected");
    assert_plan_expired(
        &error,
        &[secret_token, directory.path().to_string_lossy().as_ref()],
    );
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    assert_eq!(sqlite_fact_counts(database.pool()).await, facts_before);
}
