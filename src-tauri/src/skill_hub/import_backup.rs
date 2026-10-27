use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path},
};

#[cfg(test)]
use std::sync::{Arc, Mutex};

use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportClassification, ImportOperation, ImportOperationKind, ImportOperationState,
        ImportOperationTransition, ImportOwnership, ImportTargetSummary, SkillFile,
    },
    repositories::SkillHubRepository,
    security::{cap_identity, is_link_like, same_cap_identity, validate_relative_path},
    services::SkillHubService,
};

const JOURNAL_SCHEMA_VERSION: u32 = 1;
const JOURNAL_VERSION: u32 = 1;
const JOURNAL_FILE_NAME: &str = "journal.json";
const MAX_JOURNAL_BYTES: u64 = 2 * 1024 * 1024;
const NEW_IMPORT_OWNERSHIP_REASON: &str = "未发现相同内容、同名或目标文件夹占用";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JournalCompletedState {
    Prepared,
    BackedUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BackupDisposition {
    TargetAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenSourceManifest {
    schema_version: u32,
    canonical_path: String,
    identity: String,
    folder: String,
    manifest_hash: String,
    file_count: usize,
    total_bytes: u64,
    files: Vec<FrozenSkillFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenSkillFile {
    relative_path: String,
    sha256: String,
    size_bytes: i64,
    executable: bool,
    kind: String,
    previewable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenBaselineManifest {
    schema_version: u32,
    classification: ImportClassification,
    target: FrozenTarget,
    ownership: FrozenOwnership,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenTarget {
    proposed_folder: String,
    existing_skill_id: Option<String>,
    existing_folder: Option<String>,
    existing_manifest_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FrozenOwnership {
    source: String,
    target: String,
    reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreparedRecoveryMetadata {
    schema_version: u32,
    last_completed_state: JournalCompletedState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackedUpRecoveryMetadata {
    schema_version: u32,
    journal_version: u32,
    journal_path: String,
    journal_sha256: String,
    backup_disposition: BackupDisposition,
    last_completed_state: JournalCompletedState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportBackupJournal {
    schema_version: u32,
    journal_version: u32,
    operation_id: String,
    kind: ImportOperationKind,
    last_completed_state: JournalCompletedState,
    plan_hash: String,
    source: JournalSource,
    library: JournalLibrary,
    baseline: JournalBaseline,
    target: JournalTarget,
    backup_disposition: BackupDisposition,
    backup_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalSource {
    canonical_path: String,
    identity: String,
    manifest_hash: String,
    file_count: usize,
    total_bytes: u64,
    files: Vec<FrozenSkillFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalLibrary {
    id: String,
    identity: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalBaseline {
    identity: String,
    hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct JournalTarget {
    proposed_folder: String,
    ownership: FrozenOwnership,
}

struct ValidatedBinding {
    source: FrozenSourceManifest,
    baseline: FrozenBaselineManifest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JournalFault {
    None,
    #[cfg(test)]
    Write,
    #[cfg(test)]
    Rename,
    #[cfg(test)]
    ReadBack,
}

#[cfg(test)]
type BeforePublishHook = Arc<Mutex<Option<Box<dyn FnOnce(&Path, &[u8]) + Send + 'static>>>>;

#[derive(Clone)]
struct JournalPersistenceOptions {
    fault: JournalFault,
    #[cfg(test)]
    before_publish: Option<BeforePublishHook>,
}

impl JournalPersistenceOptions {
    fn normal() -> Self {
        Self {
            fault: JournalFault::None,
            #[cfg(test)]
            before_publish: None,
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JournalTestFault {
    Write,
    Rename,
    ReadBack,
}

pub(crate) async fn checkpoint_import_backed_up(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
) -> Result<ImportOperation, AppError> {
    checkpoint_import_backed_up_inner(
        service,
        repository,
        control_root,
        operation_id,
        JournalPersistenceOptions::normal(),
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_backed_up_with_fault(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    fault: JournalTestFault,
) -> Result<ImportOperation, AppError> {
    let fault = match fault {
        JournalTestFault::Write => JournalFault::Write,
        JournalTestFault::Rename => JournalFault::Rename,
        JournalTestFault::ReadBack => JournalFault::ReadBack,
    };
    checkpoint_import_backed_up_inner(
        service,
        repository,
        control_root,
        operation_id,
        JournalPersistenceOptions {
            fault,
            before_publish: None,
        },
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_backed_up_with_before_publish_hook<F>(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    hook: F,
) -> Result<ImportOperation, AppError>
where
    F: FnOnce(&Path, &[u8]) + Send + 'static,
{
    checkpoint_import_backed_up_inner(
        service,
        repository,
        control_root,
        operation_id,
        JournalPersistenceOptions {
            fault: JournalFault::None,
            before_publish: Some(Arc::new(Mutex::new(Some(Box::new(hook))))),
        },
    )
    .await
}

async fn checkpoint_import_backed_up_inner(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    persistence: JournalPersistenceOptions,
) -> Result<ImportOperation, AppError> {
    let parsed_operation_id = Uuid::parse_str(operation_id).map_err(|_| journal_invalid())?;
    let canonical_operation_id = parsed_operation_id.to_string();
    if canonical_operation_id != operation_id {
        return Err(journal_invalid());
    }

    let operation = repository
        .get_import_operation(operation_id)
        .await?
        .ok_or(AppError::NotFound("导入操作"))?;
    let is_prepared = match operation.state {
        ImportOperationState::Prepared => true,
        ImportOperationState::BackedUp => false,
        _ => return Err(state_conflict()),
    };
    let binding = validate_binding(&operation)?;
    if is_prepared {
        validate_prepared_metadata(&operation.recovery_metadata)?;
        revalidate_current_facts(service, &operation, &binding).await?;
    }
    let journal = build_journal(&operation, &binding);
    let journal_bytes = serde_json::to_vec(&journal).map_err(|_| journal_invalid())?;
    let journal_sha256 = sha256_hex(&journal_bytes);
    let relative_path = format!("skill_hub/journals/{canonical_operation_id}/{JOURNAL_FILE_NAME}");
    let recovery_metadata = BackedUpRecoveryMetadata {
        schema_version: JOURNAL_SCHEMA_VERSION,
        journal_version: JOURNAL_VERSION,
        journal_path: relative_path,
        journal_sha256: journal_sha256.clone(),
        backup_disposition: BackupDisposition::TargetAbsent,
        last_completed_state: JournalCompletedState::BackedUp,
    };

    if !is_prepared {
        validate_backed_up_metadata(&operation.recovery_metadata, &recovery_metadata)?;
        persist_and_verify_journal(
            control_root,
            &canonical_operation_id,
            &journal_bytes,
            &journal,
            false,
            persistence.clone(),
        )
        .await?;
        return Ok(operation);
    }

    persist_and_verify_journal(
        control_root,
        &canonical_operation_id,
        &journal_bytes,
        &journal,
        true,
        persistence.clone(),
    )
    .await?;
    let metadata_value = serde_json::to_value(&recovery_metadata).map_err(|_| journal_invalid())?;
    match repository
        .transition_import_operation(
            operation_id,
            ImportOperationTransition {
                expected_state: ImportOperationState::Prepared,
                next_state: ImportOperationState::BackedUp,
                recovery_metadata: metadata_value,
                failure: None,
            },
        )
        .await
    {
        Ok(updated) => Ok(updated),
        Err(error) if error.code() == "IMPORT_STATE_CONFLICT" => {
            let current = repository
                .get_import_operation(operation_id)
                .await?
                .ok_or(AppError::NotFound("导入操作"))?;
            if current.state != ImportOperationState::BackedUp
                || current.binding != operation.binding
            {
                return Err(error);
            }
            validate_backed_up_metadata(&current.recovery_metadata, &recovery_metadata)?;
            persist_and_verify_journal(
                control_root,
                &canonical_operation_id,
                &journal_bytes,
                &journal,
                false,
                persistence,
            )
            .await?;
            Ok(current)
        }
        Err(error) => Err(error),
    }
}

fn validate_binding(operation: &ImportOperation) -> Result<ValidatedBinding, AppError> {
    operation
        .binding
        .validate()
        .map_err(|_| journal_invalid())?;
    let source: FrozenSourceManifest =
        serde_json::from_value(operation.binding.source_manifest.clone())
            .map_err(|_| journal_invalid())?;
    let baseline: FrozenBaselineManifest =
        serde_json::from_value(operation.binding.baseline_manifest.clone())
            .map_err(|_| journal_invalid())?;

    if source.schema_version != JOURNAL_SCHEMA_VERSION
        || source.identity != operation.binding.source_identity
        || source.manifest_hash != operation.binding.source_manifest_hash
        || !Path::new(&source.canonical_path).is_absolute()
        || !valid_single_component(&source.folder)
        || source.file_count != source.files.len()
        || source.files.is_empty()
        || !source
            .files
            .iter()
            .any(|file| file.relative_path == "SKILL.md")
    {
        return Err(journal_invalid());
    }
    let mut previous_path: Option<&str> = None;
    let mut total_bytes = 0_u64;
    let files = source
        .files
        .iter()
        .map(|file| {
            if validate_relative_path(&file.relative_path).is_err()
                || !valid_sha256(&file.sha256)
                || file.size_bytes < 0
                || file.kind.trim().is_empty()
                || previous_path.is_some_and(|previous| previous >= file.relative_path.as_str())
            {
                return Err(journal_invalid());
            }
            previous_path = Some(&file.relative_path);
            total_bytes = total_bytes
                .checked_add(file.size_bytes as u64)
                .ok_or_else(journal_invalid)?;
            Ok(SkillFile {
                relative_path: file.relative_path.clone(),
                sha256: file.sha256.clone(),
                size_bytes: file.size_bytes,
                executable: file.executable,
                kind: file.kind.clone(),
                previewable: file.previewable,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    if total_bytes != source.total_bytes
        || sha256_hex(&serde_json::to_vec(&files).map_err(|_| journal_invalid())?)
            != source.manifest_hash
    {
        return Err(journal_invalid());
    }

    if baseline.schema_version != JOURNAL_SCHEMA_VERSION
        || baseline.classification != ImportClassification::New
        || !valid_single_component(&baseline.target.proposed_folder)
        || baseline.target.proposed_folder != source.folder
        || baseline.target.existing_skill_id.is_some()
        || baseline.target.existing_folder.is_some()
        || baseline.target.existing_manifest_hash.is_some()
        || baseline.ownership.source != "external"
        || baseline.ownership.target != "unoccupied"
        || baseline.ownership.reason != NEW_IMPORT_OWNERSHIP_REASON
    {
        return Err(journal_invalid());
    }
    let target = target_summary(&baseline.target);
    let baseline_identity_bytes = serde_json::to_vec(&(
        "target-absent-v1",
        &operation.binding.library_id,
        &operation.binding.library_identity,
        &target,
    ))
    .map_err(|_| journal_invalid())?;
    let expected_identity = format!("target-absent:{}", sha256_hex(&baseline_identity_bytes));
    if operation.binding.baseline_identity != expected_identity {
        return Err(journal_invalid());
    }

    Ok(ValidatedBinding { source, baseline })
}

async fn revalidate_current_facts(
    service: &SkillHubService,
    operation: &ImportOperation,
    binding: &ValidatedBinding,
) -> Result<(), AppError> {
    let current = service
        .preview_local_import(binding.source.canonical_path.clone())
        .await
        .map_err(|_| base_stale())?;
    let current_files = binding
        .source
        .files
        .iter()
        .map(|file| SkillFile {
            relative_path: file.relative_path.clone(),
            sha256: file.sha256.clone(),
            size_bytes: file.size_bytes,
            executable: file.executable,
            kind: file.kind.clone(),
            previewable: file.previewable,
        })
        .collect::<Vec<_>>();
    if current.classification != ImportClassification::New
        || current.source.canonical_path != binding.source.canonical_path
        || current.source.identity != binding.source.identity
        || current.source.folder != binding.source.folder
        || current.source.manifest_hash != binding.source.manifest_hash
        || current.source.file_count != binding.source.file_count
        || current.source.total_bytes != binding.source.total_bytes
        || current.source.files != current_files
        || current.library_id != operation.binding.library_id
        || current.library_identity != operation.binding.library_identity
        || current.baseline_hash != operation.binding.baseline_hash
        || current.target != target_summary(&binding.baseline.target)
        || current.ownership != ownership(&binding.baseline.ownership)
    {
        return Err(base_stale());
    }
    Ok(())
}

fn build_journal(operation: &ImportOperation, binding: &ValidatedBinding) -> ImportBackupJournal {
    ImportBackupJournal {
        schema_version: JOURNAL_SCHEMA_VERSION,
        journal_version: JOURNAL_VERSION,
        operation_id: operation.id.clone(),
        kind: ImportOperationKind::Import,
        last_completed_state: JournalCompletedState::BackedUp,
        plan_hash: operation.binding.plan_hash.clone(),
        source: JournalSource {
            canonical_path: binding.source.canonical_path.clone(),
            identity: binding.source.identity.clone(),
            manifest_hash: binding.source.manifest_hash.clone(),
            file_count: binding.source.file_count,
            total_bytes: binding.source.total_bytes,
            files: binding.source.files.clone(),
        },
        library: JournalLibrary {
            id: operation.binding.library_id.clone(),
            identity: operation.binding.library_identity.clone(),
        },
        baseline: JournalBaseline {
            identity: operation.binding.baseline_identity.clone(),
            hash: operation.binding.baseline_hash.clone(),
        },
        target: JournalTarget {
            proposed_folder: binding.baseline.target.proposed_folder.clone(),
            ownership: binding.baseline.ownership.clone(),
        },
        backup_disposition: BackupDisposition::TargetAbsent,
        backup_path: None,
    }
}

async fn persist_and_verify_journal(
    control_root: &Path,
    operation_id: &str,
    expected_bytes: &[u8],
    expected: &ImportBackupJournal,
    allow_create: bool,
    persistence: JournalPersistenceOptions,
) -> Result<(), AppError> {
    let control_root = control_root.to_path_buf();
    let operation_id = operation_id.to_string();
    let expected_bytes = expected_bytes.to_vec();
    let expected = expected.clone();
    tokio::task::spawn_blocking(move || {
        persist_and_verify_journal_blocking(
            &control_root,
            &operation_id,
            &expected_bytes,
            &expected,
            allow_create,
            persistence,
        )
    })
    .await
    .map_err(|_| journal_io())?
}

fn persist_and_verify_journal_blocking(
    control_root: &Path,
    operation_id: &str,
    expected_bytes: &[u8],
    expected: &ImportBackupJournal,
    allow_create: bool,
    persistence: JournalPersistenceOptions,
) -> Result<(), AppError> {
    #[cfg(not(test))]
    let _ = persistence;
    let root_metadata = fs::symlink_metadata(control_root).map_err(|_| journal_io())?;
    if is_link_like(&root_metadata) || !root_metadata.is_dir() {
        return Err(journal_invalid());
    }
    let root =
        Dir::open_ambient_dir(control_root, ambient_authority()).map_err(|_| journal_io())?;
    let opened_root_metadata = root.dir_metadata().map_err(|_| journal_io())?;
    if !opened_root_metadata.is_dir()
        || format!("handle:{}:{}", root_metadata.dev(), root_metadata.ino())
            != cap_identity(&opened_root_metadata)
    {
        return Err(journal_invalid());
    }

    let skill_hub = open_or_create_dir(&root, "skill_hub", allow_create)?;
    let journals = open_or_create_dir(&skill_hub, "journals", allow_create)?;
    let operation_dir = open_or_create_dir(&journals, operation_id, allow_create)?;

    match read_journal(&operation_dir)? {
        Some(bytes) => return verify_journal_bytes(&bytes, expected_bytes, expected),
        None if !allow_create => return Err(journal_invalid()),
        None => {}
    }

    let temporary_name = format!(".journal-{}.tmp", Uuid::new_v4());
    let write_result = (|| {
        #[cfg(test)]
        if persistence.fault == JournalFault::Write {
            return Err(journal_io());
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut temporary = operation_dir
            .open_with(&temporary_name, &options)
            .map_err(|_| journal_io())?;
        temporary
            .write_all(expected_bytes)
            .map_err(|_| journal_io())?;
        temporary.sync_all().map_err(|_| journal_io())?;

        if let Some(bytes) = read_journal(&operation_dir)? {
            verify_journal_bytes(&bytes, expected_bytes, expected)?;
            return Ok(());
        }
        #[cfg(test)]
        if let Some(hook) = &persistence.before_publish {
            let hook = hook
                .lock()
                .map_err(|_| journal_io())?
                .take()
                .ok_or_else(journal_io)?;
            let operation_path = control_root.join("skill_hub/journals").join(operation_id);
            hook(&operation_path, expected_bytes);
        }
        #[cfg(test)]
        if persistence.fault == JournalFault::Rename {
            return Err(journal_io());
        }
        if operation_dir
            .hard_link(&temporary_name, &operation_dir, JOURNAL_FILE_NAME)
            .is_err()
        {
            sync_dir(&operation_dir)?;
            let published = read_journal(&operation_dir)?.ok_or_else(journal_io)?;
            return verify_journal_bytes(&published, expected_bytes, expected);
        }
        sync_dir(&operation_dir)?;
        #[cfg(test)]
        if persistence.fault == JournalFault::ReadBack {
            return Err(journal_io());
        }
        let read_back = read_journal(&operation_dir)?.ok_or_else(journal_io)?;
        verify_journal_bytes(&read_back, expected_bytes, expected)
    })();
    let cleanup_result = match operation_dir.remove_file(&temporary_name) {
        Ok(()) => sync_dir(&operation_dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(journal_io()),
    };
    match write_result {
        Err(error) => Err(error),
        Ok(()) => cleanup_result,
    }
}

fn open_or_create_dir(parent: &Dir, name: &str, allow_create: bool) -> Result<Dir, AppError> {
    let before = match parent.symlink_metadata(name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && allow_create => {
            match parent.create_dir(name) {
                Ok(()) => sync_dir(parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(journal_io()),
            }
            parent.symlink_metadata(name).map_err(|_| journal_io())?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(journal_invalid());
        }
        Err(_) => return Err(journal_io()),
    };
    if before.file_type().is_symlink() || !before.is_dir() {
        return Err(journal_invalid());
    }
    let directory = parent
        .open_dir_nofollow(name)
        .map_err(|_| journal_invalid())?;
    let after = directory.dir_metadata().map_err(|_| journal_io())?;
    if !after.is_dir() || !same_cap_identity(&before, &after) {
        return Err(journal_invalid());
    }
    Ok(directory)
}

fn read_journal(directory: &Dir) -> Result<Option<Vec<u8>>, AppError> {
    let before = match directory.symlink_metadata(JOURNAL_FILE_NAME) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(journal_io()),
    };
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(journal_invalid());
    }
    if before.len() > MAX_JOURNAL_BYTES {
        return Err(journal_invalid());
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = directory
        .open_with(JOURNAL_FILE_NAME, &options)
        .map_err(|_| journal_invalid())?;
    let after = file.metadata().map_err(|_| journal_io())?;
    if !after.is_file() || !same_cap_identity(&before, &after) {
        return Err(journal_invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_JOURNAL_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| journal_io())?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(journal_invalid());
    }
    Ok(Some(bytes))
}

fn verify_journal_bytes(
    actual: &[u8],
    expected_bytes: &[u8],
    expected: &ImportBackupJournal,
) -> Result<(), AppError> {
    let parsed: ImportBackupJournal =
        serde_json::from_slice(actual).map_err(|_| journal_invalid())?;
    if parsed != *expected || actual != expected_bytes {
        return Err(journal_invalid());
    }
    Ok(())
}

fn validate_prepared_metadata(value: &Value) -> Result<(), AppError> {
    let metadata: PreparedRecoveryMetadata =
        serde_json::from_value(value.clone()).map_err(|_| journal_invalid())?;
    if metadata.schema_version != JOURNAL_SCHEMA_VERSION
        || metadata.last_completed_state != JournalCompletedState::Prepared
    {
        return Err(journal_invalid());
    }
    Ok(())
}

fn validate_backed_up_metadata(
    value: &Value,
    expected: &BackedUpRecoveryMetadata,
) -> Result<(), AppError> {
    let metadata: BackedUpRecoveryMetadata =
        serde_json::from_value(value.clone()).map_err(|_| journal_invalid())?;
    if metadata != *expected || !valid_sha256(&metadata.journal_sha256) {
        return Err(journal_invalid());
    }
    Ok(())
}

fn target_summary(target: &FrozenTarget) -> ImportTargetSummary {
    ImportTargetSummary {
        proposed_folder: target.proposed_folder.clone(),
        existing_skill_id: target.existing_skill_id.clone(),
        existing_folder: target.existing_folder.clone(),
        existing_manifest_hash: target.existing_manifest_hash.clone(),
    }
}

fn ownership(value: &FrozenOwnership) -> ImportOwnership {
    ImportOwnership {
        source: value.source.clone(),
        target: value.target.clone(),
        reason: value.reason.clone(),
    }
}

fn valid_single_component(value: &str) -> bool {
    let path = Path::new(value);
    let mut components = path.components();
    !value.is_empty()
        && matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn sync_dir(directory: &Dir) -> Result<(), AppError> {
    directory
        .try_clone()
        .map_err(|_| journal_io())?
        .into_std_file()
        .sync_all()
        .map_err(|_| journal_io())
}

fn journal_invalid() -> AppError {
    AppError::skill_hub(
        "IMPORT_JOURNAL_INVALID",
        "导入恢复 journal 无效或与持久绑定不一致",
    )
}

fn journal_io() -> AppError {
    AppError::skill_hub("IMPORT_JOURNAL_IO", "无法安全持久化导入恢复 journal")
}

fn base_stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "导入来源或中央库事实已变化，请重新预览")
}

fn state_conflict() -> AppError {
    AppError::skill_hub("IMPORT_STATE_CONFLICT", "导入操作状态不允许创建备份检查点")
}
