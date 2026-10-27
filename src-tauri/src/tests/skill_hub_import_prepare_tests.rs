use std::{
    fs,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use uuid::Uuid;

use crate::{
    db::Database,
    skill_hub::{
        domain::{ImportClassification, ImportOperationState, ImportPreviewPlanCore},
        import_plans::ImportPlanStore,
        import_prepare::prepare_import_operation,
        repositories::SkillHubRepository,
        services::SkillHubService,
    },
};

const RUST_TRIM_WHITESPACE: [char; 25] = [
    '\u{0009}', '\u{000a}', '\u{000b}', '\u{000c}', '\u{000d}', '\u{0020}', '\u{0085}', '\u{00a0}',
    '\u{1680}', '\u{2000}', '\u{2001}', '\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}',
    '\u{2007}', '\u{2008}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}',
    '\u{3000}',
];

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
    let plan = service
        .preview_local_import(source.to_string_lossy().into_owned())
        .await
        .expect("create authoritative preview plan");
    let token = store.lock().expect("plan store").insert(plan.clone()).token;
    (token, plan)
}

fn expected_baseline_identity(plan: &ImportPreviewPlanCore) -> String {
    let bytes = serde_json::to_vec(&(
        "target-absent-v1",
        &plan.library_id,
        &plan.library_identity,
        &plan.target,
    ))
    .expect("serialize baseline identity tuple");
    format!("target-absent:{:x}", Sha256::digest(bytes))
}

async fn import_fact_counts(repository: &SkillHubRepository) -> (i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_import_operations), (SELECT COUNT(*) FROM sh_import_operation_events)",
    )
    .fetch_one(repository.pool())
    .await
    .expect("import fact counts")
}

async fn skill_fact_counts(repository: &SkillHubRepository) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM sh_skills), (SELECT COUNT(*) FROM sh_skill_revisions), (SELECT COUNT(*) FROM sh_skill_files)",
    )
    .fetch_one(repository.pool())
    .await
    .expect("Skill fact counts")
}

#[tokio::test]
async fn prepare_creates_exact_frozen_binding_and_only_one_prepared_fact() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(
        &incoming,
        "new-skill",
        "New Skill",
        "Prepared import",
        "private body must stay in the source tree",
    );
    fs::create_dir_all(incoming.join("new-skill/references")).expect("references");
    fs::write(
        incoming.join("new-skill/references/info.txt"),
        "reference bytes",
    )
    .expect("reference file");

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new-skill");
    let (token, plan) = issue_plan(&service, &store, &source).await;
    assert_eq!(plan.classification, ImportClassification::New);
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);

    let idempotency_key = "  prepare-exact-binding  ";
    let result = prepare_import_operation(&store, &service, &repository, &token, idempotency_key)
        .await
        .expect("prepare import operation");

    assert!(result.created);
    assert!(Uuid::parse_str(&result.operation.id).is_ok());
    assert_eq!(result.operation.idempotency_key, idempotency_key);
    assert_eq!(result.operation.state, ImportOperationState::Prepared);
    assert_eq!(result.operation.binding.plan_hash, plan.plan_hash);
    assert_eq!(
        result.operation.binding.source_identity,
        plan.source.identity
    );
    assert_eq!(
        result.operation.binding.source_manifest_hash,
        plan.source.manifest_hash
    );
    assert_eq!(
        result.operation.binding.source_manifest,
        json!({
            "schemaVersion": 1,
            "canonicalPath": plan.source.canonical_path,
            "identity": plan.source.identity,
            "folder": plan.source.folder,
            "manifestHash": plan.source.manifest_hash,
            "fileCount": plan.source.file_count,
            "totalBytes": plan.source.total_bytes,
            "files": plan.source.files,
        })
    );
    assert_eq!(result.operation.binding.library_id, plan.library_id);
    assert_eq!(
        result.operation.binding.library_identity,
        plan.library_identity
    );
    assert_eq!(
        result.operation.binding.baseline_identity,
        expected_baseline_identity(&plan)
    );
    assert_eq!(result.operation.binding.baseline_hash, plan.baseline_hash);
    assert_eq!(
        result.operation.binding.baseline_manifest,
        json!({
            "schemaVersion": 1,
            "classification": "new",
            "target": plan.target,
            "ownership": plan.ownership,
        })
    );
    assert_eq!(
        result.operation.recovery_metadata,
        json!({"schemaVersion": 1, "lastCompletedState": "prepared"})
    );
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
    assert_eq!(skill_fact_counts(&repository).await, (0, 0, 0));
    let events = repository
        .list_import_operation_events(&result.operation.id)
        .await
        .expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[0].code, "IMPORT_PREPARED");
    assert_eq!(events[0].to_state, ImportOperationState::Prepared);
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    println!(
        "prepare_sqlite_evidence operation_id={} operations=1 prepared_events=1 skills=0 revisions=0 files=0 source_files={} central_files={}",
        result.operation.id,
        source_before.len(),
        library_before.len()
    );
}

#[tokio::test]
async fn prepare_preserves_noncanonical_plan_hash_and_omits_display_path_and_body() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    let display_parent = incoming.join("display-parent");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    fs::create_dir(&display_parent).expect("display parent");
    let body = "private source body must never be persisted";
    write_skill(
        &incoming,
        "new-skill",
        "New Skill",
        "Noncanonical display",
        body,
    );

    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new-skill");
    let display_source = display_parent.join("..").join("new-skill");
    let display_path = display_source.to_string_lossy().into_owned();
    let plan = service
        .preview_local_import(display_path.clone())
        .await
        .expect("noncanonical preview");
    assert_ne!(plan.source.display_path, plan.source.canonical_path);
    let token = store.lock().expect("plan store").insert(plan.clone()).token;
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);

    let result = prepare_import_operation(
        &store,
        &service,
        &repository,
        &token,
        "prepare-noncanonical",
    )
    .await
    .expect("prepare noncanonical plan");

    assert_eq!(result.operation.binding.plan_hash, plan.plan_hash);
    assert_eq!(
        result.operation.binding.source_manifest["canonicalPath"],
        plan.source.canonical_path
    );
    assert!(
        result
            .operation
            .binding
            .source_manifest
            .get("displayPath")
            .is_none(),
        "display path must not be persisted"
    );
    let persisted = serde_json::to_string(&result.operation.binding.source_manifest)
        .expect("serialize persisted manifest");
    assert!(!persisted.contains(&display_path));
    assert!(!persisted.contains(body));
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
}

#[tokio::test]
async fn prepare_retries_a_consumed_token_by_returning_the_existing_operation() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Retry", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let (token, _) = issue_plan(&service, &store, &incoming.join("new")).await;

    let first =
        prepare_import_operation(&store, &service, &repository, &token, "lost-response-retry")
            .await
            .expect("first prepare");
    let retry =
        prepare_import_operation(&store, &service, &repository, &token, "lost-response-retry")
            .await
            .expect("retry consumed token");

    assert!(first.created);
    assert!(!retry.created);
    assert_eq!(retry.operation, first.operation);
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
}

#[tokio::test]
async fn prepare_is_idempotent_for_two_fresh_tokens_with_the_same_plan() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Fresh retry", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new");
    let (first_token, first_plan) = issue_plan(&service, &store, &source).await;
    let (second_token, second_plan) = issue_plan(&service, &store, &source).await;
    assert_eq!(first_plan, second_plan);

    let first = prepare_import_operation(
        &store,
        &service,
        &repository,
        &first_token,
        "fresh-plan-idempotency",
    )
    .await
    .expect("first fresh token");
    let second = prepare_import_operation(
        &store,
        &service,
        &repository,
        &second_token,
        "fresh-plan-idempotency",
    )
    .await
    .expect("second fresh token");

    assert!(first.created);
    assert!(!second.created);
    assert_eq!(second.operation.id, first.operation.id);
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
}

#[tokio::test]
async fn prepare_rejects_the_same_key_for_a_different_fresh_binding() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "first", "First", "Conflict", "first body");
    write_skill(&incoming, "second", "Second", "Conflict", "second body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let (first_token, _) = issue_plan(&service, &store, &incoming.join("first")).await;
    let (second_token, _) = issue_plan(&service, &store, &incoming.join("second")).await;
    let created = prepare_import_operation(
        &store,
        &service,
        &repository,
        &first_token,
        "binding-conflict",
    )
    .await
    .expect("create first binding");
    let before = created.operation.clone();

    let error = prepare_import_operation(
        &store,
        &service,
        &repository,
        &second_token,
        "binding-conflict",
    )
    .await
    .expect_err("different binding must conflict");

    assert_eq!(error.code(), "IMPORT_OPERATION_CONFLICT");
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
    assert_eq!(
        repository
            .get_import_operation(&before.id)
            .await
            .expect("read operation")
            .expect("existing operation"),
        before
    );
}

#[tokio::test]
async fn prepare_rejects_invalid_keys_before_consuming_the_token_or_writing_facts() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Key validation", "body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let (token, _) = issue_plan(&service, &store, &incoming.join("new")).await;

    let mut invalid_keys = vec![
        "\0a".to_string(),
        "a\0".to_string(),
        format!("a\0{}", "界".repeat(300)),
        String::new(),
        " ".to_string(),
        "\t\n".to_string(),
        "界".repeat(257),
    ];
    invalid_keys.extend(
        RUST_TRIM_WHITESPACE
            .iter()
            .map(|character| character.to_string()),
    );
    for invalid in invalid_keys {
        let error = prepare_import_operation(&store, &service, &repository, &token, &invalid)
            .await
            .expect_err("invalid idempotency key");
        assert_eq!(error.code(), "IMPORT_OPERATION_INVALID");
        assert_eq!(error.to_string(), "导入操作幂等键无效");
        assert!(!error.to_string().contains(&token));
        if !invalid.is_empty() {
            assert!(!error.to_string().contains(&invalid));
        }
        assert!(
            store
                .lock()
                .expect("plan store")
                .contains_at(&token, Instant::now()),
            "invalid key must not consume token"
        );
        assert_eq!(import_fact_counts(&repository).await, (0, 0));
    }

    let result = prepare_import_operation(&store, &service, &repository, &token, "corrected-key")
        .await
        .expect("corrected key can consume original token");
    assert!(result.created);
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
}

#[test]
fn locked_rust_trim_whitespace_set_matches_the_migration_contract() {
    let actual = (0..=0x10ffff)
        .filter_map(char::from_u32)
        .filter(|character| {
            let mut encoded = [0_u8; 4];
            character.encode_utf8(&mut encoded).trim().is_empty()
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, RUST_TRIM_WHITESPACE);
}

#[tokio::test]
async fn prepare_accepts_unicode_whitespace_around_exact_256_scalar_key_and_preserves_raw_value() {
    let directory = tempdir().expect("temporary directory");
    let database_path = directory.path().join("promptdock.sqlite3");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Unicode key", "body");
    let database = Database::connect_path(&database_path)
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new");
    let (token, _) = issue_plan(&service, &store, &source).await;
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let idempotency_key = format!("\u{3000}{}\u{3000}", "界".repeat(256));
    assert_eq!(idempotency_key.trim().chars().count(), 256);

    let outcome =
        prepare_import_operation(&store, &service, &repository, &token, &idempotency_key).await;
    let fact_counts = import_fact_counts(&repository).await;
    println!(
        "unicode_key_red_green_evidence path={} rust_trim_count=256 operations={} events={} outcome={}",
        database_path.display(),
        fact_counts.0,
        fact_counts.1,
        outcome
            .as_ref()
            .map(|_| "ok")
            .unwrap_or_else(|error| error.code())
    );
    assert!(
        outcome.is_ok(),
        "Rust-valid Unicode-whitespace key was rejected: {:?}",
        outcome.as_ref().err().map(|error| error.code())
    );
    let created = outcome.expect("contract-valid idempotency key");
    assert!(created.created);
    assert_eq!(created.operation.idempotency_key, idempotency_key);
    assert_eq!(fact_counts, (1, 1));
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
}

#[tokio::test]
async fn prepare_accepts_the_full_valid_unicode_key_boundary_matrix_without_rewriting_keys() {
    let directory = tempdir().expect("temporary directory");
    let database_path = directory.path().join("promptdock.sqlite3");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Unicode key matrix", "body");
    let database = Database::connect_path(&database_path)
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let source = incoming.join("new");
    let source_before = fixture_manifest(&source);
    let library_before = fixture_manifest(&library);
    let core = "界".repeat(256);
    let all_rust_whitespace = RUST_TRIM_WHITESPACE.iter().collect::<String>();
    let cases = [
        ("exact-core", core.clone()),
        ("ascii-padding", format!(" \t\n{core}\n\t ")),
        ("nbsp-padding", format!("\u{00a0}{core}\u{00a0}")),
        ("nnbsp-padding", format!("\u{202f}{core}\u{202f}")),
        ("ideographic-padding", format!("\u{3000}{core}\u{3000}")),
        (
            "mixed-padding",
            format!("\t\u{00a0}\u{3000}{core}\u{202f}\n "),
        ),
        (
            "full-rust-whitespace-padding",
            format!("{all_rust_whitespace}{core}{all_rust_whitespace}"),
        ),
    ];

    for (label, idempotency_key) in &cases {
        assert_eq!(idempotency_key.trim().chars().count(), 256, "{label}");
        let (token, _) = issue_plan(&service, &store, &source).await;
        let created =
            prepare_import_operation(&store, &service, &repository, &token, idempotency_key)
                .await
                .unwrap_or_else(|error| panic!("{label} failed with {}", error.code()));
        assert!(created.created, "{label}");
        assert_eq!(
            created.operation.idempotency_key, *idempotency_key,
            "{label}"
        );
        let raw_key: String =
            sqlx::query_scalar("SELECT idempotency_key FROM sh_import_operations WHERE id = ?")
                .bind(&created.operation.id)
                .fetch_one(repository.pool())
                .await
                .expect("raw persisted key");
        assert_eq!(raw_key, *idempotency_key, "{label}");
    }

    assert_eq!(import_fact_counts(&repository).await, (7, 7));
    assert_eq!(fixture_manifest(&source), source_before);
    assert_eq!(fixture_manifest(&library), library_before);
    println!(
        "unicode_key_matrix_evidence db={} source={} central={} cases={} operations=7 events=7 manifests_unchanged=true",
        database_path.display(),
        source.display(),
        library.display(),
        cases.len()
    );
}

#[tokio::test]
async fn prepare_only_falls_back_on_plan_expired_and_preserves_preflight_errors() {
    let directory = tempdir().expect("temporary directory");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&library, "managed", "Managed", "Duplicate", "same body");
    for folder in ["existing", "stale", "missing"] {
        write_skill(&incoming, folder, folder, "Fail closed", "before");
    }
    write_skill(&incoming, "duplicate", "Managed", "Duplicate", "same body");
    let database = Database::connect_path(directory.path().join("promptdock.sqlite3"))
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::default());
    let (existing_token, _) = issue_plan(&service, &store, &incoming.join("existing")).await;
    let existing = prepare_import_operation(
        &store,
        &service,
        &repository,
        &existing_token,
        "preflight-error-key",
    )
    .await
    .expect("existing prepared operation");

    let (stale_token, _) = issue_plan(&service, &store, &incoming.join("stale")).await;
    fs::write(
        incoming.join("stale/SKILL.md"),
        "---\nname: stale\ndescription: Fail closed\n---\nafter",
    )
    .expect("mutate source after preview");
    let stale = prepare_import_operation(
        &store,
        &service,
        &repository,
        &stale_token,
        "preflight-error-key",
    )
    .await
    .expect_err("BASE_STALE must not fall back to existing operation");
    assert_eq!(stale.code(), "BASE_STALE");

    let (missing_token, _) = issue_plan(&service, &store, &incoming.join("missing")).await;
    fs::remove_dir_all(incoming.join("missing")).expect("remove source after preview");
    let missing = prepare_import_operation(
        &store,
        &service,
        &repository,
        &missing_token,
        "preflight-error-key",
    )
    .await
    .expect_err("ENTRY_MISSING must not fall back to existing operation");
    assert_eq!(missing.code(), "ENTRY_MISSING");

    let (approval_token, approval_plan) =
        issue_plan(&service, &store, &incoming.join("duplicate")).await;
    assert_eq!(
        approval_plan.classification,
        ImportClassification::DuplicateContent
    );
    let approval = prepare_import_operation(
        &store,
        &service,
        &repository,
        &approval_token,
        "preflight-error-key",
    )
    .await
    .expect_err("APPROVAL_REQUIRED must not fall back to existing operation");
    assert_eq!(approval.code(), "APPROVAL_REQUIRED");

    let unknown = prepare_import_operation(
        &store,
        &service,
        &repository,
        "missing-secret-token",
        "missing-plan-key",
    )
    .await
    .expect_err("missing token and key remain PLAN_EXPIRED");
    assert_eq!(unknown.code(), "PLAN_EXPIRED");
    assert!(!unknown.to_string().contains("missing-secret-token"));
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
    assert_eq!(
        repository
            .find_import_operation_by_idempotency_key("preflight-error-key")
            .await
            .expect("lookup operation")
            .expect("existing operation")
            .id,
        existing.operation.id
    );
}

#[tokio::test]
async fn prepared_operation_survives_reopen_with_clean_sqlite_integrity() {
    let directory = tempdir().expect("temporary directory");
    let database_path = directory.path().join("promptdock.sqlite3");
    let library = directory.path().join("library");
    let incoming = directory.path().join("incoming");
    fs::create_dir(&library).expect("library");
    fs::create_dir(&incoming).expect("incoming");
    write_skill(&incoming, "new", "New", "Persistence", "body");
    let database = Database::connect_path(&database_path)
        .await
        .expect("database");
    let service = configured_service(&database, &library).await;
    let repository = SkillHubRepository::new(database.pool().clone());
    let store = Mutex::new(ImportPlanStore::new(Duration::from_secs(60), 4));
    let (token, _) = issue_plan(&service, &store, &incoming.join("new")).await;
    let created = prepare_import_operation(
        &store,
        &service,
        &repository,
        &token,
        "persistent-prepared-operation",
    )
    .await
    .expect("create persistent operation");
    let expected = created.operation;
    drop(repository);
    drop(service);
    database.close().await;

    let reopened = Database::connect_path(&database_path)
        .await
        .expect("reopen database");
    let repository = SkillHubRepository::new(reopened.pool().clone());
    let actual = repository
        .get_import_operation(&expected.id)
        .await
        .expect("read reopened operation")
        .expect("persisted operation");
    assert_eq!(actual, expected);
    let events = repository
        .list_import_operation_events(&expected.id)
        .await
        .expect("persisted event");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].sequence, 0);
    assert_eq!(events[0].code, "IMPORT_PREPARED");
    let integrity = sqlx::query_scalar::<_, String>("PRAGMA integrity_check")
        .fetch_one(reopened.pool())
        .await
        .expect("integrity check");
    let foreign_key_rows = sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(reopened.pool())
        .await
        .expect("foreign key check");
    assert_eq!(integrity, "ok");
    assert!(foreign_key_rows.is_empty());
    assert_eq!(import_fact_counts(&repository).await, (1, 1));
    println!(
        "prepare_reopen_evidence operation_id={} operations=1 prepared_events=1 integrity_check={} foreign_key_check={}",
        expected.id,
        integrity,
        foreign_key_rows.len()
    );
}

#[test]
fn frozen_binding_example_is_a_json_object_without_sensitive_fields() {
    let example: Value = json!({
        "sourceManifest": {
            "schemaVersion": 1,
            "canonicalPath": "<redacted-canonical-source>",
            "identity": "<opaque-source-identity>",
            "folder": "example-skill",
            "manifestHash": "<sha256>",
            "fileCount": 2,
            "totalBytes": 321,
            "files": [
                {
                    "relativePath": "SKILL.md",
                    "sha256": "<sha256>",
                    "sizeBytes": 123,
                    "executable": false,
                    "kind": "markdown",
                    "previewable": true
                }
            ]
        },
        "baselineManifest": {
            "schemaVersion": 1,
            "classification": "new",
            "target": {"proposedFolder": "example-skill"},
            "ownership": {"source": "external", "target": "unoccupied", "reason": "<safe-reason>"}
        },
        "recoveryMetadata": {"schemaVersion": 1, "lastCompletedState": "prepared"}
    });
    assert!(example.is_object());
    let serialized = serde_json::to_string(&example).expect("example JSON");
    for forbidden in ["displayPath", "token", "private body", "staging", "backup"] {
        assert!(!serialized.contains(forbidden));
    }
}
