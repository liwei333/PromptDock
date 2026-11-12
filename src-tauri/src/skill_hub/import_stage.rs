use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
use std::sync::{Arc, Barrier, Mutex, mpsc};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, Metadata, OpenOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportOperation, ImportOperationKind, ImportOperationState, ImportOperationTransition,
    },
    import_backup::{
        FrozenSkillFile, FrozenSourceManifest, ValidatedBinding, revalidate_current_facts,
        validate_binding, verify_existing_backed_up_checkpoint,
    },
    import_persistence::{
        ImmutablePublishFault, PersistenceError, directory_entry_names, open_control_root,
        open_or_create_dir, publish_immutable_file, read_immutable_file, sync_dir,
    },
    import_publish::current_library,
    repositories::SkillHubRepository,
    security::{
        cap_identity, is_cap_link_like, open_verified_root, same_cap_identity,
        valid_handle_identity, validate_relative_path, verify_stored_root,
    },
    services::SkillHubService,
};

const STAGED_SCHEMA_VERSION: u32 = 1;
const STAGED_CHECKPOINT_VERSION: u32 = 2;
const LIBRARY_STAGED_CHECKPOINT_VERSION: u32 = 3;
const LIBRARY_STAGING_PREFIX: &str = ".promptdock-import-";
const STAGED_FILE_NAME: &str = "staged.json";
const MAX_STAGED_CHECKPOINT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageFault {
    None,
    #[cfg(test)]
    CandidateSetup,
    #[cfg(test)]
    CopyWrite,
    #[cfg(test)]
    FileSync,
    #[cfg(test)]
    CheckpointWrite,
    #[cfg(test)]
    CheckpointPublish,
    #[cfg(test)]
    CheckpointReadBack,
    #[cfg(test)]
    Cleanup,
}

#[cfg(test)]
type AfterCopyHook = Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>>;

#[cfg(test)]
type BeforePublishHook = Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>>;

#[derive(Clone)]
struct StageOptions {
    fault: StageFault,
    #[cfg(test)]
    after_copy: Option<AfterCopyHook>,
    #[cfg(all(test, target_os = "macos"))]
    write_error_observer: Option<mpsc::Sender<i32>>,
    #[cfg(test)]
    before_publish: Option<BeforePublishHook>,
    #[cfg(test)]
    publish_barrier: Option<Arc<Barrier>>,
    #[cfg(test)]
    wait_for_publication: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
    #[cfg(test)]
    signal_publication: Option<mpsc::Sender<()>>,
    #[cfg(test)]
    wait_after_publication: Option<Arc<Mutex<mpsc::Receiver<()>>>>,
}

impl StageOptions {
    fn normal() -> Self {
        Self {
            fault: StageFault::None,
            #[cfg(test)]
            after_copy: None,
            #[cfg(all(test, target_os = "macos"))]
            write_error_observer: None,
            #[cfg(test)]
            before_publish: None,
            #[cfg(test)]
            publish_barrier: None,
            #[cfg(test)]
            wait_for_publication: None,
            #[cfg(test)]
            signal_publication: None,
            #[cfg(test)]
            wait_after_publication: None,
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageTestFault {
    CandidateSetup,
    CopyWrite,
    FileSync,
    CheckpointWrite,
    CheckpointPublish,
    CheckpointReadBack,
}

#[cfg(test)]
pub(crate) enum StageTestRaceRole {
    Winner {
        barrier: Arc<Barrier>,
        published: mpsc::Sender<()>,
        release: Arc<Mutex<mpsc::Receiver<()>>>,
    },
    Loser {
        barrier: Arc<Barrier>,
        published: Arc<Mutex<mpsc::Receiver<()>>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CompletedState {
    BackedUp,
    Staged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum BackupDisposition {
    TargetAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BackedUpRecoveryMetadata {
    schema_version: u32,
    journal_version: u32,
    journal_path: String,
    journal_sha256: String,
    backup_disposition: BackupDisposition,
    last_completed_state: CompletedState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StagedRecoveryMetadata {
    schema_version: u32,
    last_completed_state: CompletedState,
    backup_disposition: BackupDisposition,
    journal_version: u32,
    journal_path: String,
    journal_sha256: String,
    staged_checkpoint_version: u32,
    staged_checkpoint_path: String,
    staged_checkpoint_sha256: String,
    staging_path: String,
    staging_manifest_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StagedCheckpoint {
    schema_version: u32,
    pub(super) checkpoint_version: u32,
    operation_id: String,
    kind: ImportOperationKind,
    previous: PreviousCheckpoint,
    last_completed_state: CompletedState,
    pub(crate) candidate: StagedCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreviousCheckpoint {
    path: String,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StagedCandidate {
    pub(crate) relative_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) directory_identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) container_identity: Option<String>,
    manifest_hash: String,
    file_count: usize,
    total_bytes: u64,
    files: Vec<FrozenSkillFile>,
}

#[derive(Clone)]
struct OwnedCandidate {
    id: String,
    relative_path: String,
    #[cfg(not(windows))]
    parent_name: String,
    library: Option<(PathBuf, String)>,
    directory_identity: Option<String>,
    #[cfg(not(windows))]
    root_identity: String,
    #[cfg(windows)]
    identities: BTreeMap<std::path::PathBuf, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StagingArea {
    Control,
    Library,
}

impl StagingArea {
    fn checkpoint_version(self) -> u32 {
        match self {
            Self::Control => STAGED_CHECKPOINT_VERSION,
            Self::Library => LIBRARY_STAGED_CHECKPOINT_VERSION,
        }
    }

    fn parent_name(self, operation_id: &str, id: &str) -> String {
        match self {
            Self::Control => id.to_owned(),
            Self::Library => format!("{LIBRARY_STAGING_PREFIX}{operation_id}-{id}"),
        }
    }
}

impl OwnedCandidate {
    fn area(&self) -> StagingArea {
        if self.library.is_some() {
            StagingArea::Library
        } else {
            StagingArea::Control
        }
    }

    fn container_identity(&self) -> Option<&str> {
        #[cfg(not(windows))]
        if self.area() == StagingArea::Library {
            return Some(&self.root_identity);
        }
        None
    }
}

fn select_staging_area(
    control: &Dir,
    library: Option<&(PathBuf, String)>,
) -> Result<(StagingArea, Option<Dir>), AppError> {
    use cap_fs_ext::MetadataExt;

    if let Some((path, expected)) = library {
        let root = open_staging_library(path, expected)?;
        if control.dir_metadata().map_err(|_| staging_io())?.dev()
            != root.dir_metadata().map_err(|_| staging_io())?.dev()
        {
            return Ok((StagingArea::Library, Some(root)));
        }
    }
    Ok((StagingArea::Control, None))
}

fn open_staging_library(path: &Path, expected: &str) -> Result<Dir, AppError> {
    let canonical = verify_stored_root(path, expected).map_err(|_| base_stale())?;
    if canonical != path {
        return Err(base_stale());
    }
    let root = open_verified_root(&canonical, expected).map_err(|_| base_stale())?;
    if verify_stored_root(path, expected).map_err(|_| base_stale())? != canonical {
        return Err(base_stale());
    }
    Ok(root)
}

fn staging_parent(
    control: &Dir,
    library: Option<&Dir>,
    area: StagingArea,
    operation_id: &str,
    create: bool,
) -> Result<Dir, AppError> {
    if area == StagingArea::Library {
        return library
            .ok_or_else(staging_invalid)?
            .try_clone()
            .map_err(|_| staging_io());
    }
    let hub = open_or_create_dir(control, "skill_hub", create).map_err(map_persistence_error)?;
    let staging = open_or_create_dir(&hub, "staging", create).map_err(map_persistence_error)?;
    let operation =
        open_or_create_dir(&staging, operation_id, create).map_err(map_persistence_error)?;
    open_or_create_dir(&operation, "candidates", create).map_err(map_persistence_error)
}

pub(crate) async fn checkpoint_import_staged(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
) -> Result<ImportOperation, AppError> {
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions::normal(),
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_staged_with_fault(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    fault: StageTestFault,
) -> Result<ImportOperation, AppError> {
    let fault = match fault {
        StageTestFault::CandidateSetup => StageFault::CandidateSetup,
        StageTestFault::CopyWrite => StageFault::CopyWrite,
        StageTestFault::FileSync => StageFault::FileSync,
        StageTestFault::CheckpointWrite => StageFault::CheckpointWrite,
        StageTestFault::CheckpointPublish => StageFault::CheckpointPublish,
        StageTestFault::CheckpointReadBack => StageFault::CheckpointReadBack,
    };
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions {
            fault,
            ..StageOptions::normal()
        },
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_staged_with_after_copy_hook<F>(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    hook: F,
) -> Result<ImportOperation, AppError>
where
    F: FnOnce() + Send + 'static,
{
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions {
            after_copy: Some(Arc::new(Mutex::new(Some(Box::new(hook))))),
            ..StageOptions::normal()
        },
    )
    .await
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) async fn checkpoint_import_staged_observing_write_error(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    observer: mpsc::Sender<i32>,
) -> Result<ImportOperation, AppError> {
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions {
            write_error_observer: Some(observer),
            ..StageOptions::normal()
        },
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_staged_with_publish_barrier(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    barrier: Arc<Barrier>,
) -> Result<ImportOperation, AppError> {
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions {
            publish_barrier: Some(barrier),
            ..StageOptions::normal()
        },
    )
    .await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_staged_with_race_role(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    role: StageTestRaceRole,
) -> Result<ImportOperation, AppError> {
    let options = match role {
        StageTestRaceRole::Winner {
            barrier,
            published,
            release,
        } => StageOptions {
            publish_barrier: Some(barrier),
            signal_publication: Some(published),
            wait_after_publication: Some(release),
            ..StageOptions::normal()
        },
        StageTestRaceRole::Loser { barrier, published } => StageOptions {
            fault: StageFault::Cleanup,
            publish_barrier: Some(barrier),
            wait_for_publication: Some(published),
            ..StageOptions::normal()
        },
    };
    checkpoint_import_staged_inner(service, repository, control_root, operation_id, options).await
}

#[cfg(test)]
pub(crate) async fn checkpoint_import_staged_with_before_publish_hook<F>(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    hook: F,
) -> Result<ImportOperation, AppError>
where
    F: FnOnce() + Send + 'static,
{
    checkpoint_import_staged_inner(
        service,
        repository,
        control_root,
        operation_id,
        StageOptions {
            before_publish: Some(Arc::new(Mutex::new(Some(Box::new(hook))))),
            ..StageOptions::normal()
        },
    )
    .await
}

async fn checkpoint_import_staged_inner(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    options: StageOptions,
) -> Result<ImportOperation, AppError> {
    let parsed_operation_id = Uuid::parse_str(operation_id).map_err(|_| staging_invalid())?;
    let canonical_operation_id = parsed_operation_id.to_string();
    if canonical_operation_id != operation_id {
        return Err(staging_invalid());
    }

    let operation = repository
        .get_import_operation(operation_id)
        .await?
        .ok_or(AppError::NotFound("导入操作"))?;
    if !matches!(
        operation.state,
        ImportOperationState::BackedUp | ImportOperationState::Staged
    ) {
        return Err(state_conflict());
    }
    let binding = validate_binding(&operation).map_err(|_| staging_invalid())?;
    let journal = verify_existing_backed_up_checkpoint(control_root, &operation)
        .await
        .map_err(|_| staging_invalid())?;

    if operation.state == ImportOperationState::Staged {
        let checkpoint_bytes = load_staged_checkpoint(control_root, operation_id)
            .await?
            .ok_or_else(staging_invalid)?;
        let checkpoint = validate_checkpoint_and_candidate(
            service,
            control_root,
            &operation,
            &binding,
            &journal.relative_path,
            &journal.sha256,
            &checkpoint_bytes,
        )
        .await?;
        let expected_metadata = staged_recovery_metadata(
            operation_id,
            &journal.relative_path,
            &journal.sha256,
            &checkpoint,
            &checkpoint_bytes,
        );
        validate_staged_recovery(&operation.recovery_metadata, &expected_metadata)?;
        return Ok(operation);
    }

    validate_backed_up_recovery(
        &operation.recovery_metadata,
        &journal.relative_path,
        &journal.sha256,
    )?;
    revalidate_current_facts(service, &operation, &binding)
        .await
        .map_err(|_| base_stale())?;

    let mut owned_candidate: Option<OwnedCandidate> = None;
    let checkpoint_bytes = match load_staged_checkpoint(control_root, operation_id).await? {
        Some(bytes) => bytes,
        None => {
            let candidate_id = Uuid::new_v4().to_string();
            let candidate = copy_candidate(
                service,
                control_root,
                &operation,
                &candidate_id,
                &binding.source,
                options.clone(),
            )
            .await?;
            if let Err(error) = verify_candidate(
                service,
                control_root,
                &operation,
                &binding.source,
                &candidate.relative_path,
                candidate.directory_identity.as_deref(),
                candidate.container_identity(),
            )
            .await
            {
                cleanup_owned_candidate(control_root, operation_id, &candidate, options.fault)
                    .await?;
                return Err(error);
            }
            if revalidate_current_facts(service, &operation, &binding)
                .await
                .is_err()
            {
                cleanup_owned_candidate(control_root, operation_id, &candidate, options.fault)
                    .await?;
                return Err(base_stale());
            }
            let proposed = build_checkpoint(
                &operation,
                &binding.source,
                &journal.relative_path,
                &journal.sha256,
                &candidate,
            )?;
            let proposed_bytes = serde_json::to_vec(&proposed).map_err(|_| staging_invalid())?;
            match publish_staged_checkpoint(
                control_root,
                operation_id,
                proposed_bytes,
                options.clone(),
            )
            .await
            {
                Ok(bytes) => {
                    owned_candidate = Some(candidate);
                    bytes
                }
                Err(error) => {
                    // A failed Windows publication can still have installed its marker.
                    #[cfg(not(windows))]
                    if matches!(
                        load_staged_checkpoint(control_root, operation_id).await,
                        Ok(None)
                    ) {
                        cleanup_owned_candidate(
                            control_root,
                            operation_id,
                            &candidate,
                            options.fault,
                        )
                        .await?;
                    }
                    return Err(error);
                }
            }
        }
    };

    let checkpoint = match validate_checkpoint_and_candidate(
        service,
        control_root,
        &operation,
        &binding,
        &journal.relative_path,
        &journal.sha256,
        &checkpoint_bytes,
    )
    .await
    {
        Ok(checkpoint) => checkpoint,
        Err(error) => {
            #[cfg(not(windows))]
            if let Some(candidate) = &owned_candidate {
                cleanup_owned_candidate(control_root, operation_id, candidate, options.fault)
                    .await?;
            }
            return Err(error);
        }
    };
    if let Some(candidate) = owned_candidate
        && checkpoint.candidate.relative_path != candidate.relative_path
    {
        cleanup_owned_candidate(control_root, operation_id, &candidate, options.fault).await?;
    }
    revalidate_current_facts(service, &operation, &binding)
        .await
        .map_err(|_| base_stale())?;

    let recovery = staged_recovery_metadata(
        operation_id,
        &journal.relative_path,
        &journal.sha256,
        &checkpoint,
        &checkpoint_bytes,
    );
    let recovery_value = serde_json::to_value(&recovery).map_err(|_| staging_invalid())?;
    match repository
        .transition_import_operation(
            operation_id,
            ImportOperationTransition {
                expected_state: ImportOperationState::BackedUp,
                next_state: ImportOperationState::Staged,
                recovery_metadata: recovery_value,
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
            if current.state != ImportOperationState::Staged || current.binding != operation.binding
            {
                return Err(error);
            }
            validate_staged_recovery(&current.recovery_metadata, &recovery)?;
            Ok(current)
        }
        Err(error) => Err(error),
    }
}

fn build_checkpoint(
    operation: &ImportOperation,
    source: &FrozenSourceManifest,
    journal_path: &str,
    journal_sha256: &str,
    candidate: &OwnedCandidate,
) -> Result<StagedCheckpoint, AppError> {
    let directory_identity = candidate
        .directory_identity
        .clone()
        .ok_or_else(staging_invalid)?;
    Ok(StagedCheckpoint {
        schema_version: STAGED_SCHEMA_VERSION,
        checkpoint_version: candidate.area().checkpoint_version(),
        operation_id: operation.id.clone(),
        kind: ImportOperationKind::Import,
        previous: PreviousCheckpoint {
            path: journal_path.to_string(),
            sha256: journal_sha256.to_string(),
        },
        last_completed_state: CompletedState::Staged,
        candidate: StagedCandidate {
            relative_path: candidate.relative_path.clone(),
            directory_identity: Some(directory_identity),
            container_identity: candidate.container_identity().map(str::to_owned),
            manifest_hash: source.manifest_hash.clone(),
            file_count: source.file_count,
            total_bytes: source.total_bytes,
            files: source.files.clone(),
        },
    })
}

pub(crate) fn staged_recovery_metadata(
    operation_id: &str,
    journal_path: &str,
    journal_sha256: &str,
    checkpoint: &StagedCheckpoint,
    checkpoint_bytes: &[u8],
) -> StagedRecoveryMetadata {
    StagedRecoveryMetadata {
        schema_version: STAGED_SCHEMA_VERSION,
        last_completed_state: CompletedState::Staged,
        backup_disposition: BackupDisposition::TargetAbsent,
        journal_version: 1,
        journal_path: journal_path.to_string(),
        journal_sha256: journal_sha256.to_string(),
        staged_checkpoint_version: checkpoint.checkpoint_version,
        staged_checkpoint_path: format!("skill_hub/journals/{operation_id}/{STAGED_FILE_NAME}"),
        staged_checkpoint_sha256: sha256_hex(checkpoint_bytes),
        staging_path: checkpoint.candidate.relative_path.clone(),
        staging_manifest_hash: checkpoint.candidate.manifest_hash.clone(),
    }
}

fn validate_backed_up_recovery(
    value: &Value,
    journal_path: &str,
    journal_sha256: &str,
) -> Result<(), AppError> {
    let actual: BackedUpRecoveryMetadata =
        serde_json::from_value(value.clone()).map_err(|_| staging_invalid())?;
    let expected = BackedUpRecoveryMetadata {
        schema_version: STAGED_SCHEMA_VERSION,
        journal_version: 1,
        journal_path: journal_path.to_string(),
        journal_sha256: journal_sha256.to_string(),
        backup_disposition: BackupDisposition::TargetAbsent,
        last_completed_state: CompletedState::BackedUp,
    };
    if actual != expected || !valid_sha256(&actual.journal_sha256) {
        return Err(staging_invalid());
    }
    Ok(())
}

pub(crate) fn validate_staged_recovery(
    value: &Value,
    expected: &StagedRecoveryMetadata,
) -> Result<(), AppError> {
    let actual: StagedRecoveryMetadata =
        serde_json::from_value(value.clone()).map_err(|_| staging_invalid())?;
    if actual != *expected
        || !valid_sha256(&actual.journal_sha256)
        || !valid_sha256(&actual.staged_checkpoint_sha256)
        || !valid_sha256(&actual.staging_manifest_hash)
    {
        return Err(staging_invalid());
    }
    Ok(())
}

pub(crate) async fn load_staged_checkpoint(
    control_root: &Path,
    operation_id: &str,
) -> Result<Option<Vec<u8>>, AppError> {
    let control_root = control_root.to_path_buf();
    let operation_id = operation_id.to_string();
    tokio::task::spawn_blocking(move || {
        let root = open_control_root(&control_root).map_err(map_persistence_error)?;
        let skill_hub =
            open_or_create_dir(&root, "skill_hub", false).map_err(map_persistence_error)?;
        let journals =
            open_or_create_dir(&skill_hub, "journals", false).map_err(map_persistence_error)?;
        let operation =
            open_or_create_dir(&journals, &operation_id, false).map_err(map_persistence_error)?;
        read_immutable_file(&operation, STAGED_FILE_NAME, MAX_STAGED_CHECKPOINT_BYTES)
            .map_err(map_persistence_error)
    })
    .await
    .map_err(|_| staging_io())?
}

async fn publish_staged_checkpoint(
    control_root: &Path,
    operation_id: &str,
    expected_bytes: Vec<u8>,
    options: StageOptions,
) -> Result<Vec<u8>, AppError> {
    let control_root = control_root.to_path_buf();
    let operation_id = operation_id.to_string();
    tokio::task::spawn_blocking(move || {
        let root = open_control_root(&control_root).map_err(map_persistence_error)?;
        let skill_hub =
            open_or_create_dir(&root, "skill_hub", false).map_err(map_persistence_error)?;
        let journals =
            open_or_create_dir(&skill_hub, "journals", false).map_err(map_persistence_error)?;
        let operation =
            open_or_create_dir(&journals, &operation_id, false).map_err(map_persistence_error)?;
        let publish_fault = match options.fault {
            StageFault::None => ImmutablePublishFault::None,
            #[cfg(test)]
            StageFault::CandidateSetup | StageFault::CopyWrite | StageFault::FileSync => {
                ImmutablePublishFault::None
            }
            #[cfg(test)]
            StageFault::Cleanup => ImmutablePublishFault::None,
            #[cfg(test)]
            StageFault::CheckpointWrite => ImmutablePublishFault::Write,
            #[cfg(test)]
            StageFault::CheckpointPublish => ImmutablePublishFault::Publish,
            #[cfg(test)]
            StageFault::CheckpointReadBack => ImmutablePublishFault::ReadBack,
        };
        let publication = publish_immutable_file(
            &operation,
            STAGED_FILE_NAME,
            ".staged-",
            &expected_bytes,
            MAX_STAGED_CHECKPOINT_BYTES,
            publish_fault,
            || {
                #[cfg(test)]
                if let Some(barrier) = &options.publish_barrier {
                    barrier.wait();
                }
                #[cfg(test)]
                if let Some(receiver) = &options.wait_for_publication {
                    receiver
                        .lock()
                        .map_err(|_| PersistenceError::Io)?
                        .recv()
                        .map_err(|_| PersistenceError::Io)?;
                }
                #[cfg(test)]
                if let Some(hook) = &options.before_publish {
                    let hook = hook
                        .lock()
                        .map_err(|_| PersistenceError::Io)?
                        .take()
                        .ok_or(PersistenceError::Io)?;
                    hook();
                }
                Ok(())
            },
        )
        .map_err(map_persistence_error)?;
        #[cfg(test)]
        if publication.created {
            if let Some(sender) = &options.signal_publication {
                sender.send(()).map_err(|_| staging_io())?;
            }
            if let Some(receiver) = &options.wait_after_publication {
                receiver
                    .lock()
                    .map_err(|_| staging_io())?
                    .recv()
                    .map_err(|_| staging_io())?;
            }
        }
        Ok(publication.bytes)
    })
    .await
    .map_err(|_| staging_io())?
}

pub(crate) async fn validate_checkpoint_and_candidate(
    service: &SkillHubService,
    control_root: &Path,
    operation: &ImportOperation,
    binding: &ValidatedBinding,
    journal_path: &str,
    journal_sha256: &str,
    bytes: &[u8],
) -> Result<StagedCheckpoint, AppError> {
    let checkpoint =
        validate_staged_checkpoint(operation, binding, journal_path, journal_sha256, bytes)?;
    verify_candidate(
        service,
        control_root,
        operation,
        &binding.source,
        &checkpoint.candidate.relative_path,
        checkpoint.candidate.directory_identity.as_deref(),
        checkpoint.candidate.container_identity.as_deref(),
    )
    .await?;
    Ok(checkpoint)
}

pub(crate) fn validate_staged_checkpoint(
    operation: &ImportOperation,
    binding: &ValidatedBinding,
    journal_path: &str,
    journal_sha256: &str,
    bytes: &[u8],
) -> Result<StagedCheckpoint, AppError> {
    let checkpoint: StagedCheckpoint =
        serde_json::from_slice(bytes).map_err(|_| staging_invalid())?;
    let (area, _) = candidate_location(
        &checkpoint.candidate.relative_path,
        &operation.id,
        &binding.source.folder,
    )?;
    let supported_identity = match (
        area,
        checkpoint.checkpoint_version,
        checkpoint.candidate.directory_identity.as_deref(),
    ) {
        (StagingArea::Control, 1, None) => !cfg!(windows),
        (area, version, Some(identity)) if version == area.checkpoint_version() => {
            valid_handle_identity(identity)
        }
        _ => false,
    };
    let supported_container = match (area, checkpoint.candidate.container_identity.as_deref()) {
        (StagingArea::Control, None) => true,
        (StagingArea::Library, Some(identity)) => valid_handle_identity(identity),
        _ => false,
    };
    if serde_json::to_vec(&checkpoint).map_err(|_| staging_invalid())? != bytes
        || checkpoint.schema_version != STAGED_SCHEMA_VERSION
        || !supported_identity
        || !supported_container
        || checkpoint.operation_id != operation.id
        || checkpoint.kind != ImportOperationKind::Import
        || checkpoint.previous.path != journal_path
        || checkpoint.previous.sha256 != journal_sha256
        || checkpoint.last_completed_state != CompletedState::Staged
        || checkpoint.candidate.manifest_hash != binding.source.manifest_hash
        || checkpoint.candidate.file_count != binding.source.file_count
        || checkpoint.candidate.total_bytes != binding.source.total_bytes
        || checkpoint.candidate.files != binding.source.files
        || !valid_sha256(&checkpoint.previous.sha256)
    {
        return Err(staging_invalid());
    }
    Ok(checkpoint)
}

fn candidate_location(
    relative_path: &str,
    operation_id: &str,
    folder: &str,
) -> Result<(StagingArea, String), AppError> {
    let parsed_operation_id = Uuid::parse_str(operation_id).map_err(|_| staging_invalid())?;
    if parsed_operation_id.to_string() != operation_id {
        return Err(staging_invalid());
    }
    let mut folder_components = Path::new(folder).components();
    if !matches!(folder_components.next(), Some(Component::Normal(_)))
        || folder_components.next().is_some()
    {
        return Err(staging_invalid());
    }
    let components = relative_path.split('/').collect::<Vec<_>>();
    let (area, id) = match components.as_slice() {
        ["skill_hub", "staging", op, "candidates", id, leaf]
            if *op == operation_id && *leaf == folder =>
        {
            (StagingArea::Control, *id)
        }
        [name, leaf] if cfg!(target_os = "macos") && *leaf == folder => (
            StagingArea::Library,
            name.strip_prefix(LIBRARY_STAGING_PREFIX)
                .and_then(|value| value.strip_prefix(operation_id))
                .and_then(|value| value.strip_prefix('-'))
                .ok_or_else(staging_invalid)?,
        ),
        _ => return Err(staging_invalid()),
    };
    let candidate_id = Uuid::parse_str(id).map_err(|_| staging_invalid())?;
    if candidate_id.to_string() != id {
        return Err(staging_invalid());
    }
    Ok((area, candidate_id.to_string()))
}

async fn copy_candidate(
    service: &SkillHubService,
    control_root: &Path,
    operation: &ImportOperation,
    candidate_id: &str,
    source: &FrozenSourceManifest,
    options: StageOptions,
) -> Result<OwnedCandidate, AppError> {
    let control_root = control_root.to_path_buf();
    let operation_id = operation.id.clone();
    #[cfg(target_os = "macos")]
    let library = Some((
        PathBuf::from(current_library(service, operation).await?),
        operation.binding.library_identity.clone(),
    ));
    #[cfg(not(target_os = "macos"))]
    let library = {
        let _ = service;
        None
    };
    let candidate_id = candidate_id.to_string();
    let source = source.clone();
    tokio::task::spawn_blocking(move || {
        copy_candidate_blocking(
            &control_root,
            library,
            &operation_id,
            &candidate_id,
            &source,
            options,
        )
    })
    .await
    .map_err(|_| staging_io())?
}

fn copy_candidate_blocking(
    control_root: &Path,
    library: Option<(PathBuf, String)>,
    operation_id: &str,
    candidate_id: &str,
    source: &FrozenSourceManifest,
    options: StageOptions,
) -> Result<OwnedCandidate, AppError> {
    let canonical_source = verify_stored_root(Path::new(&source.canonical_path), &source.identity)
        .map_err(|_| base_stale())?;
    let source_root =
        open_verified_root(&canonical_source, &source.identity).map_err(|_| base_stale())?;

    let control = open_control_root(control_root).map_err(map_persistence_error)?;
    let (area, library_root) = select_staging_area(&control, library.as_ref())?;
    let parent_name = area.parent_name(operation_id, candidate_id);
    let candidates = staging_parent(&control, library_root.as_ref(), area, operation_id, true)?;
    let candidate = create_owned_candidate_dir(&candidates, candidate_id, &parent_name)?;
    let mut owned = OwnedCandidate {
        id: candidate_id.to_owned(),
        relative_path: match area {
            StagingArea::Control => format!(
                "skill_hub/staging/{operation_id}/candidates/{parent_name}/{}",
                source.folder
            ),
            StagingArea::Library => format!("{parent_name}/{}", source.folder),
        },
        library: library.filter(|_| area == StagingArea::Library),
        #[cfg(not(windows))]
        parent_name,
        directory_identity: None,
        #[cfg(not(windows))]
        root_identity: cap_identity(&candidate.dir_metadata().map_err(|_| staging_io())?),
        #[cfg(windows)]
        identities: BTreeMap::from([(
            std::path::PathBuf::new(),
            cap_identity(&candidate.dir_metadata().map_err(|_| staging_io())?),
        )]),
    };

    let result = (|| {
        #[cfg(test)]
        if options.fault == StageFault::CandidateSetup {
            return Err(staging_io());
        }
        #[cfg(not(windows))]
        let destination = create_candidate_payload(&candidate, &source.folder)?;
        #[cfg(windows)]
        let destination = open_owned_windows_child(
            &candidate,
            OsStr::new(&source.folder),
            Path::new(&source.folder),
            &mut owned.identities,
        )?;
        owned.directory_identity = Some(cap_identity(
            &destination.dir_metadata().map_err(|_| staging_io())?,
        ));
        for (index, frozen) in source.files.iter().enumerate() {
            copy_frozen_file(
                &source_root,
                &destination,
                frozen,
                options.fault,
                #[cfg(all(test, target_os = "macos"))]
                options.write_error_observer.as_ref(),
                #[cfg(windows)]
                Some((Path::new(&source.folder), &mut owned.identities)),
            )?;
            #[cfg(not(test))]
            let _ = index;
            #[cfg(test)]
            if index == 0
                && let Some(hook) = &options.after_copy
            {
                let hook = hook
                    .lock()
                    .map_err(|_| staging_io())?
                    .take()
                    .ok_or_else(staging_io)?;
                hook();
            }
        }
        sync_dir(&destination).map_err(map_persistence_error)?;
        sync_dir(&candidate).map_err(map_persistence_error)?;
        sync_dir(&candidates).map_err(map_persistence_error)?;
        Ok(())
    })();
    if let Err(error) = result {
        #[cfg(windows)]
        drop(candidate);
        remove_owned_candidate(&candidates, &owned)?;
        return Err(error);
    }
    Ok(owned)
}

#[cfg(not(windows))]
fn create_candidate_payload(parent: &Dir, folder: &str) -> Result<Dir, AppError> {
    parent.create_dir(folder).map_err(|_| staging_io())?;
    open_or_create_dir(parent, folder, false).map_err(map_persistence_error)
}

fn create_owned_candidate_dir(
    parent: &Dir,
    candidate_id: &str,
    name: &str,
) -> Result<Dir, AppError> {
    let parsed = Uuid::parse_str(candidate_id).map_err(|_| staging_invalid())?;
    if parsed.to_string() != candidate_id {
        return Err(staging_invalid());
    }
    #[cfg(windows)]
    return super::directory_move::create_windows_directory_noreplace(parent, OsStr::new(name))
        .map_err(|_| staging_io());

    #[cfg(not(windows))]
    {
        parent.create_dir(name).map_err(|_| staging_io())?;
        let opened = (|| {
            sync_dir(parent).map_err(map_persistence_error)?;
            open_or_create_dir(parent, name, false).map_err(map_persistence_error)
        })();
        match opened {
            Ok(directory) => Ok(directory),
            Err(error) => {
                parent.remove_dir(name).map_err(|_| cleanup_failed())?;
                sync_dir(parent).map_err(|_| cleanup_failed())?;
                Err(error)
            }
        }
    }
}

fn copy_frozen_file(
    source_root: &Dir,
    destination_root: &Dir,
    frozen: &FrozenSkillFile,
    fault: StageFault,
    #[cfg(all(test, target_os = "macos"))] write_error_observer: Option<&mpsc::Sender<i32>>,
    #[cfg(windows)] mut ownership: Option<(&Path, &mut BTreeMap<std::path::PathBuf, String>)>,
) -> Result<(), AppError> {
    #[cfg(not(test))]
    let _ = fault;
    let relative = validate_relative_path(&frozen.relative_path).map_err(|_| staging_invalid())?;
    let components = relative.components().collect::<Vec<_>>();
    let mut source_parent = source_root.try_clone().map_err(|_| staging_io())?;
    let mut destination_parent = destination_root.try_clone().map_err(|_| staging_io())?;
    #[cfg(windows)]
    let mut created_path = ownership.as_ref().map(|(path, _)| path.to_path_buf());
    for component in &components[..components.len().saturating_sub(1)] {
        let Component::Normal(name) = component else {
            return Err(staging_invalid());
        };
        source_parent = open_source_directory(&source_parent, name)?;
        let name = name.to_str().ok_or_else(staging_invalid)?;
        #[cfg(windows)]
        if let (Some((_, identities)), Some(path)) = (&mut ownership, &mut created_path) {
            path.push(name);
            destination_parent =
                open_owned_windows_child(&destination_parent, OsStr::new(name), path, identities)?;
            continue;
        }
        destination_parent =
            open_or_create_dir(&destination_parent, name, true).map_err(map_persistence_error)?;
    }
    let Some(Component::Normal(file_name)) = components.last() else {
        return Err(staging_invalid());
    };
    let (bytes, permissions) = read_frozen_source_file(&source_parent, file_name, frozen)?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ,
        };

        super::directory_move::windows_component(file_name).map_err(|_| staging_invalid())?;
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH);
    }
    let mut target = destination_parent
        .open_with(Path::new(file_name), &options)
        .map_err(|_| staging_io())?;
    #[cfg(windows)]
    if let (Some((_, identities)), Some(path)) = (ownership, created_path) {
        let metadata = target.metadata().map_err(|_| staging_io())?;
        if !metadata.is_file() || is_cap_link_like(&metadata) {
            return Err(staging_invalid());
        }
        identities.insert(
            path.join(file_name),
            super::security::cap_identity(&metadata),
        );
    }
    #[cfg(test)]
    if fault == StageFault::CopyWrite {
        return Err(staging_io());
    }
    target.write_all(&bytes).map_err(|_error| {
        #[cfg(all(test, target_os = "macos"))]
        if let Some(observer) = write_error_observer
            && let Some(code) = _error.raw_os_error()
        {
            let _ = observer.send(code);
        }
        staging_io()
    })?;
    target
        .set_permissions(permissions)
        .map_err(|_| staging_io())?;
    #[cfg(test)]
    if fault == StageFault::FileSync {
        return Err(staging_io());
    }
    target.sync_all().map_err(|_| staging_io())?;
    let target_metadata = target.metadata().map_err(|_| staging_io())?;
    if target_metadata.len() != frozen.size_bytes as u64
        || is_executable(&target_metadata) != frozen.executable
    {
        return Err(staging_invalid());
    }
    sync_dir(&destination_parent).map_err(map_persistence_error)
}

fn open_source_directory(parent: &Dir, name: &OsStr) -> Result<Dir, AppError> {
    let path = Path::new(name);
    let before = parent.symlink_metadata(path).map_err(|_| base_stale())?;
    if is_cap_link_like(&before) || !before.is_dir() {
        return Err(base_stale());
    }
    let directory = parent.open_dir_nofollow(path).map_err(|_| base_stale())?;
    let after = directory.dir_metadata().map_err(|_| base_stale())?;
    if is_cap_link_like(&after) || !after.is_dir() || !same_cap_identity(&before, &after) {
        return Err(base_stale());
    }
    Ok(directory)
}

fn read_frozen_source_file(
    parent: &Dir,
    name: &OsStr,
    frozen: &FrozenSkillFile,
) -> Result<(Vec<u8>, cap_std::fs::Permissions), AppError> {
    let path = Path::new(name);
    let before = parent.symlink_metadata(path).map_err(|_| base_stale())?;
    if is_cap_link_like(&before)
        || !before.is_file()
        || before.len() != frozen.size_bytes as u64
        || is_executable(&before) != frozen.executable
    {
        return Err(base_stale());
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = parent.open_with(path, &options).map_err(|_| base_stale())?;
    let after = file.metadata().map_err(|_| base_stale())?;
    if is_cap_link_like(&after)
        || !after.is_file()
        || !same_cap_identity(&before, &after)
        || after.len() != frozen.size_bytes as u64
        || is_executable(&after) != frozen.executable
    {
        return Err(base_stale());
    }
    let mut bytes = Vec::new();
    file.take((frozen.size_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| base_stale())?;
    if bytes.len() != frozen.size_bytes as usize || sha256_hex(&bytes) != frozen.sha256 {
        return Err(base_stale());
    }
    Ok((bytes, after.permissions()))
}

async fn verify_candidate(
    service: &SkillHubService,
    control_root: &Path,
    operation: &ImportOperation,
    source: &FrozenSourceManifest,
    relative_path: &str,
    expected_identity: Option<&str>,
    expected_container: Option<&str>,
) -> Result<(), AppError> {
    let (area, id) = candidate_location(relative_path, &operation.id, &source.folder)?;
    let library = if area == StagingArea::Library {
        Some((
            PathBuf::from(current_library(service, operation).await?),
            operation.binding.library_identity.clone(),
        ))
    } else {
        None
    };
    let control_root = control_root.to_path_buf();
    let operation_id = operation.id.clone();
    let source = source.clone();
    let expected_identity = expected_identity.map(str::to_owned);
    let expected_container = expected_container.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let control = open_control_root(&control_root).map_err(map_persistence_error)?;
        let library = library
            .as_ref()
            .map(|(path, identity)| open_staging_library(path, identity))
            .transpose()?;
        let parent = open_candidate_parent(&control, library.as_ref(), &operation_id, area, &id)?;
        if let Some(expected) = expected_container
            && cap_identity(&parent.dir_metadata().map_err(|_| staging_io())?) != expected
        {
            return Err(staging_invalid());
        }
        let candidate =
            open_or_create_dir(&parent, &source.folder, false).map_err(map_persistence_error)?;
        if let Some(expected) = expected_identity
            && cap_identity(&candidate.dir_metadata().map_err(|_| staging_io())?) != expected
        {
            return Err(staging_invalid());
        }
        verify_candidate_tree(&candidate, &source)
    })
    .await
    .map_err(|_| staging_io())?
}

pub(super) fn open_staged_candidate_parent(
    control: &Dir,
    library: &Dir,
    operation_id: &str,
    candidate: &StagedCandidate,
    folder: &str,
) -> Result<Option<Dir>, AppError> {
    let (area, id) = candidate_location(&candidate.relative_path, operation_id, folder)?;
    if area == StagingArea::Library {
        let name = area.parent_name(operation_id, &id);
        match library.symlink_metadata(&name) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(staging_io()),
            Ok(metadata) => {
                if !metadata.is_dir()
                    || is_cap_link_like(&metadata)
                    || candidate.container_identity.as_deref() != Some(&cap_identity(&metadata))
                {
                    return Err(staging_invalid());
                }
            }
        }
    }
    let parent = open_candidate_parent(control, Some(library), operation_id, area, &id)?;
    if let Some(expected) = &candidate.container_identity
        && cap_identity(&parent.dir_metadata().map_err(|_| staging_io())?) != *expected
    {
        return Err(staging_invalid());
    }
    Ok(Some(parent))
}

fn open_candidate_parent(
    control: &Dir,
    library: Option<&Dir>,
    operation_id: &str,
    area: StagingArea,
    candidate_id: &str,
) -> Result<Dir, AppError> {
    let candidates = staging_parent(control, library, area, operation_id, false)?;
    open_or_create_dir(
        &candidates,
        &area.parent_name(operation_id, candidate_id),
        false,
    )
    .map_err(map_persistence_error)
}

pub(crate) fn verify_candidate_tree(
    root: &Dir,
    source: &FrozenSourceManifest,
) -> Result<(), AppError> {
    verify_frozen_tree(root, &source.files)
}

pub(crate) fn copy_frozen_tree(
    source: &Dir,
    destination: &Dir,
    files: &[FrozenSkillFile],
) -> Result<(), AppError> {
    for file in files {
        copy_frozen_file(
            source,
            destination,
            file,
            StageFault::None,
            #[cfg(all(test, target_os = "macos"))]
            None,
            #[cfg(windows)]
            None,
        )?;
    }
    sync_dir(destination).map_err(map_persistence_error)
}

pub(crate) fn verify_frozen_tree(root: &Dir, files: &[FrozenSkillFile]) -> Result<(), AppError> {
    let expected_files = files
        .iter()
        .map(|file| (file.relative_path.as_str(), file))
        .collect::<BTreeMap<_, _>>();
    let mut expected_directories = BTreeSet::new();
    for file in files {
        let path = validate_relative_path(&file.relative_path).map_err(|_| staging_invalid())?;
        let mut parent = path.parent();
        while let Some(value) = parent {
            if value.as_os_str().is_empty() {
                break;
            }
            expected_directories.insert(value.to_string_lossy().replace('\\', "/"));
            parent = value.parent();
        }
    }
    let mut seen_files = BTreeSet::new();
    let mut seen_directories = BTreeSet::new();
    inventory_candidate(
        root,
        Path::new(""),
        &expected_files,
        expected_directories.len(),
        &mut seen_files,
        &mut seen_directories,
    )?;
    if seen_files.len() != expected_files.len()
        || seen_directories != expected_directories
        || !expected_files.keys().all(|path| seen_files.contains(*path))
    {
        return Err(staging_invalid());
    }
    Ok(())
}

fn inventory_candidate(
    current: &Dir,
    current_relative: &Path,
    expected_files: &BTreeMap<&str, &FrozenSkillFile>,
    directory_limit: usize,
    seen_files: &mut BTreeSet<String>,
    seen_directories: &mut BTreeSet<String>,
) -> Result<(), AppError> {
    let limit = expected_files.len().saturating_sub(seen_files.len())
        + directory_limit.saturating_sub(seen_directories.len());
    let mut names = directory_entry_names(current, limit).map_err(map_persistence_error)?;
    names.sort();
    for name in names {
        let relative = current_relative.join(&name);
        let relative_text = relative.to_string_lossy().replace('\\', "/");
        let metadata = current
            .symlink_metadata(Path::new(&name))
            .map_err(|_| staging_io())?;
        if is_cap_link_like(&metadata) {
            return Err(staging_invalid());
        }
        if metadata.is_dir() {
            seen_directories.insert(relative_text);
            let child = current
                .open_dir_nofollow(Path::new(&name))
                .map_err(|_| staging_invalid())?;
            let opened = child.dir_metadata().map_err(|_| staging_io())?;
            if is_cap_link_like(&opened)
                || !opened.is_dir()
                || !same_cap_identity(&metadata, &opened)
            {
                return Err(staging_invalid());
            }
            inventory_candidate(
                &child,
                &relative,
                expected_files,
                directory_limit,
                seen_files,
                seen_directories,
            )?;
            continue;
        }
        if !metadata.is_file() {
            return Err(staging_invalid());
        }
        let expected = expected_files
            .get(relative_text.as_str())
            .ok_or_else(staging_invalid)?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        let file = current
            .open_with(Path::new(&name), &options)
            .map_err(|_| staging_invalid())?;
        let opened = file.metadata().map_err(|_| staging_io())?;
        if is_cap_link_like(&opened)
            || !opened.is_file()
            || !same_cap_identity(&metadata, &opened)
            || opened.len() != expected.size_bytes as u64
            || is_executable(&opened) != expected.executable
        {
            return Err(staging_invalid());
        }
        let mut bytes = Vec::new();
        file.take((expected.size_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| staging_io())?;
        if bytes.len() != expected.size_bytes as usize || sha256_hex(&bytes) != expected.sha256 {
            return Err(staging_invalid());
        }
        seen_files.insert(relative_text);
    }
    Ok(())
}

async fn cleanup_owned_candidate(
    control_root: &Path,
    operation_id: &str,
    candidate: &OwnedCandidate,
    fault: StageFault,
) -> Result<(), AppError> {
    #[cfg(not(test))]
    let _ = fault;
    #[cfg(test)]
    if fault == StageFault::Cleanup {
        return Err(cleanup_failed());
    }
    let control_root = control_root.to_path_buf();
    let operation_id = operation_id.to_string();
    let candidate = candidate.clone();
    tokio::task::spawn_blocking(move || {
        let control = open_control_root(&control_root).map_err(map_persistence_error)?;
        let library = candidate
            .library
            .as_ref()
            .map(|(path, identity)| open_staging_library(path, identity))
            .transpose()?;
        let candidates = staging_parent(
            &control,
            library.as_ref(),
            candidate.area(),
            &operation_id,
            false,
        )?;
        remove_owned_candidate(&candidates, &candidate)
    })
    .await
    .map_err(|_| cleanup_failed())?
}

#[cfg(not(windows))]
fn remove_owned_candidate(parent: &Dir, candidate: &OwnedCandidate) -> Result<(), AppError> {
    let parsed = Uuid::parse_str(&candidate.id).map_err(|_| cleanup_failed())?;
    if parsed.to_string() != candidate.id {
        return Err(cleanup_failed());
    }
    let candidate_id = &candidate.parent_name;
    let metadata = parent
        .symlink_metadata(candidate_id)
        .map_err(|_| cleanup_failed())?;
    if is_cap_link_like(&metadata) || !metadata.is_dir() {
        return Err(cleanup_failed());
    }
    let directory = parent
        .open_dir_nofollow(candidate_id)
        .map_err(|_| cleanup_failed())?;
    let opened = directory.dir_metadata().map_err(|_| cleanup_failed())?;
    if is_cap_link_like(&opened) || !opened.is_dir() || !same_cap_identity(&metadata, &opened) {
        return Err(cleanup_failed());
    }
    if cap_identity(&opened) != candidate.root_identity {
        return Err(cleanup_failed());
    }
    if let Some(expected) = &candidate.directory_identity {
        let folder = Path::new(&candidate.relative_path)
            .file_name()
            .ok_or_else(cleanup_failed)?;
        let payload = directory
            .symlink_metadata(folder)
            .map_err(|_| cleanup_failed())?;
        if is_cap_link_like(&payload) || !payload.is_dir() || cap_identity(&payload) != *expected {
            return Err(cleanup_failed());
        }
        let payload = directory
            .open_dir_nofollow(folder)
            .map_err(|_| cleanup_failed())?;
        if cap_identity(&payload.dir_metadata().map_err(|_| cleanup_failed())?) != *expected {
            return Err(cleanup_failed());
        }
        remove_tree_contents(&payload)?;
        directory.remove_dir(folder).map_err(|_| cleanup_failed())?;
    }
    parent
        .remove_dir(candidate_id)
        .map_err(|_| cleanup_failed())?;
    sync_dir(parent).map_err(|_| cleanup_failed())
}

#[cfg(not(windows))]
fn remove_tree_contents(directory: &Dir) -> Result<(), AppError> {
    let entries = directory
        .entries()
        .map_err(|_| cleanup_failed())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| cleanup_failed())?;
    for entry in entries {
        let name = entry.file_name();
        let metadata = directory
            .symlink_metadata(Path::new(&name))
            .map_err(|_| cleanup_failed())?;
        if is_cap_link_like(&metadata) {
            return Err(cleanup_failed());
        }
        if metadata.is_dir() {
            let child = directory
                .open_dir_nofollow(Path::new(&name))
                .map_err(|_| cleanup_failed())?;
            let opened = child.dir_metadata().map_err(|_| cleanup_failed())?;
            if is_cap_link_like(&opened)
                || !opened.is_dir()
                || !same_cap_identity(&metadata, &opened)
            {
                return Err(cleanup_failed());
            }
            remove_tree_contents(&child)?;
            directory
                .remove_dir(Path::new(&name))
                .map_err(|_| cleanup_failed())?;
        } else if metadata.is_file() {
            directory
                .remove_file(Path::new(&name))
                .map_err(|_| cleanup_failed())?;
        } else {
            return Err(cleanup_failed());
        }
    }
    sync_dir(directory).map_err(|_| cleanup_failed())
}

#[cfg(unix)]
fn is_executable(metadata: &Metadata) -> bool {
    use cap_std::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &Metadata) -> bool {
    false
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

fn map_persistence_error(error: PersistenceError) -> AppError {
    match error {
        PersistenceError::Invalid => staging_invalid(),
        PersistenceError::Io => staging_io(),
    }
}

fn staging_invalid() -> AppError {
    AppError::skill_hub(
        "IMPORT_STAGING_INVALID",
        "导入 staging candidate 或 checkpoint 无效",
    )
}

fn staging_io() -> AppError {
    AppError::skill_hub(
        "IMPORT_STAGING_IO",
        "无法安全持久化导入 staging candidate 或 checkpoint",
    )
}

fn cleanup_failed() -> AppError {
    AppError::skill_hub(
        "IMPORT_STAGING_CLEANUP_FAILED",
        "无法安全清理当前调用拥有的未发布 staging candidate",
    )
}

fn base_stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "导入来源或中央库事实已变化，请重新预览")
}

fn state_conflict() -> AppError {
    AppError::skill_hub(
        "IMPORT_STATE_CONFLICT",
        "导入操作状态不允许创建 staging 检查点",
    )
}

#[cfg(windows)]
fn open_owned_windows_child(
    parent: &Dir,
    name: &OsStr,
    path: &Path,
    identities: &mut BTreeMap<std::path::PathBuf, String>,
) -> Result<Dir, AppError> {
    use super::{directory_move::create_windows_directory_noreplace, security::cap_identity};

    if let Some(expected) = identities.get(path) {
        let name = name.to_str().ok_or_else(staging_invalid)?;
        let child = open_or_create_dir(parent, name, false).map_err(map_persistence_error)?;
        if cap_identity(&child.dir_metadata().map_err(|_| staging_io())?) != *expected {
            return Err(staging_invalid());
        }
        return Ok(child);
    }
    let child = create_windows_directory_noreplace(parent, name).map_err(|_| staging_io())?;
    identities.insert(
        path.to_path_buf(),
        cap_identity(&child.dir_metadata().map_err(|_| staging_io())?),
    );
    Ok(child)
}

#[cfg(windows)]
enum WindowsCleanupEntry {
    File(cap_std::fs::File),
    Directory(Dir, Vec<Self>),
}

#[cfg(windows)]
impl WindowsCleanupEntry {
    fn inspect(
        parent: &Dir,
        name: &OsStr,
        path: &Path,
        identities: &BTreeMap<std::path::PathBuf, String>,
        remaining: &mut usize,
    ) -> Result<Self, AppError> {
        use cap_std::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES,
        };

        use super::{directory_move::open_directory_for_rename, security::cap_identity};
        let expected = identities.get(path).ok_or_else(cleanup_failed)?;
        let before = parent
            .symlink_metadata(name)
            .map_err(|_| cleanup_failed())?;
        if is_cap_link_like(&before) || cap_identity(&before) != *expected {
            return Err(cleanup_failed());
        }
        *remaining = remaining.checked_sub(1).ok_or_else(cleanup_failed)?;
        if before.is_dir() {
            let directory =
                open_directory_for_rename(parent, name, expected).map_err(|_| cleanup_failed())?;
            let names =
                directory_entry_names(&directory, *remaining).map_err(|_| cleanup_failed())?;
            let children = names
                .into_iter()
                .map(|name| {
                    Self::inspect(&directory, &name, &path.join(&name), identities, remaining)
                })
                .collect::<Result<_, _>>()?;
            Ok(Self::Directory(directory, children))
        } else if before.is_file() {
            let mut options = OpenOptions::new();
            options
                .access_mode(
                    DELETE
                        | FILE_READ_ATTRIBUTES
                        | if before.permissions().readonly() {
                            FILE_WRITE_ATTRIBUTES
                        } else {
                            0
                        },
                )
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
                .follow(FollowSymlinks::No);
            let file = parent
                .open_with(name, &options)
                .map_err(|_| cleanup_failed())?;
            let opened = file.metadata().map_err(|_| cleanup_failed())?;
            if is_cap_link_like(&opened) || !opened.is_file() || cap_identity(&opened) != *expected
            {
                return Err(cleanup_failed());
            }
            Ok(Self::File(file))
        } else {
            Err(cleanup_failed())
        }
    }

    fn delete(self) -> Result<(), AppError> {
        use super::import_persistence::mark_windows_delete;
        use std::os::windows::io::AsHandle;

        match self {
            Self::File(file) => {
                let metadata = file.metadata().map_err(|_| cleanup_failed())?;
                if is_cap_link_like(&metadata) {
                    return Err(cleanup_failed());
                }
                mark_windows_delete(file.as_handle(), metadata.permissions().readonly())
                    .map_err(|_| cleanup_failed())
            }
            Self::Directory(directory, children) => {
                for child in children {
                    child.delete()?;
                }
                if is_cap_link_like(&directory.dir_metadata().map_err(|_| cleanup_failed())?) {
                    return Err(cleanup_failed());
                }
                mark_windows_delete(directory.as_handle(), false).map_err(|_| cleanup_failed())
            }
        }
    }
}

#[cfg(windows)]
fn remove_owned_candidate(parent: &Dir, candidate: &OwnedCandidate) -> Result<(), AppError> {
    let id = Uuid::parse_str(&candidate.id).map_err(|_| cleanup_failed())?;
    if id.to_string() != candidate.id {
        return Err(cleanup_failed());
    }
    let mut remaining = candidate.identities.len();
    let tree = WindowsCleanupEntry::inspect(
        parent,
        OsStr::new(&candidate.id),
        Path::new(""),
        &candidate.identities,
        &mut remaining,
    )?;
    if remaining != 0 {
        return Err(cleanup_failed());
    }
    tree.delete()?;
    match parent.symlink_metadata(&candidate.id) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(cleanup_failed()),
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn staging_library_rejects_a_symlink_to_the_original_directory_identity() {
    let root = tempfile::tempdir().unwrap();
    let original = root.path().canonicalize().unwrap().join("library");
    let moved = original.with_file_name("moved-library");
    std::fs::create_dir(&original).unwrap();
    let directory = Dir::open_ambient_dir(&original, cap_std::ambient_authority()).unwrap();
    let identity = cap_identity(&directory.dir_metadata().unwrap());
    std::fs::rename(&original, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &original).unwrap();
    assert_eq!(
        open_staging_library(&original, &identity)
            .unwrap_err()
            .code(),
        "BASE_STALE"
    );
    assert_eq!(std::fs::read_dir(moved).unwrap().count(), 0);
}

#[cfg(all(test, not(windows)))]
#[test]
fn candidate_payload_creation_and_cleanup_preserve_an_occupied_name() {
    let temp = tempfile::tempdir().unwrap();
    let parent = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority()).unwrap();
    let id = Uuid::new_v4().to_string();
    let candidate = create_owned_candidate_dir(&parent, &id, &id).unwrap();
    let owned = OwnedCandidate {
        relative_path: format!("{id}/payload"),
        parent_name: id.clone(),
        library: None,
        directory_identity: None,
        root_identity: cap_identity(&candidate.dir_metadata().unwrap()),
        id,
    };
    candidate.create_dir("payload").unwrap();
    candidate.write("payload/SKILL.md", b"existing").unwrap();
    let before = cap_identity(&candidate.symlink_metadata("payload").unwrap());

    assert!(create_candidate_payload(&candidate, "payload").is_err());
    assert!(remove_owned_candidate(&parent, &owned).is_err());
    assert_eq!(candidate.read("payload/SKILL.md").unwrap(), b"existing");
    assert_eq!(
        cap_identity(&candidate.symlink_metadata("payload").unwrap()),
        before,
    );
}

#[cfg(all(test, windows))]
mod windows_cleanup_tests {
    use super::*;
    use cap_std::ambient_authority;
    use std::{fs, path::PathBuf};

    fn candidate_fixture(parent: &Dir, root: &Path) -> OwnedCandidate {
        let id = Uuid::new_v4().to_string();
        let candidate = create_owned_candidate_dir(parent, &id, &id).unwrap();
        let mut identities = BTreeMap::from([(
            PathBuf::new(),
            super::super::security::cap_identity(&candidate.dir_metadata().unwrap()),
        )]);
        let child = open_owned_windows_child(
            &candidate,
            OsStr::new("payload"),
            Path::new("payload"),
            &mut identities,
        )
        .unwrap();
        fs::write(root.join(&id).join("payload/SKILL.md"), b"owned").unwrap();
        identities.insert(
            PathBuf::from("payload/SKILL.md"),
            super::super::security::cap_identity(&child.symlink_metadata("SKILL.md").unwrap()),
        );
        OwnedCandidate {
            id,
            relative_path: String::new(),
            library: None,
            directory_identity: None,
            identities,
        }
    }

    #[test]
    fn windows_cleanup_audits_whole_tree_and_preserves_unknown_entries() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let candidate = candidate_fixture(&root, temp.path());
        let path = temp.path().join(&candidate.id);
        let unknown = path.join("payload/unknown");
        fs::write(&unknown, b"foreign").unwrap();
        assert!(remove_owned_candidate(&root, &candidate).is_err());
        assert_eq!(fs::read(path.join("payload/SKILL.md")).unwrap(), b"owned");
        assert_eq!(fs::read(&unknown).unwrap(), b"foreign");

        fs::remove_file(unknown).unwrap();
        let original = path.join("payload/SKILL.md");
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&original)
            .unwrap();
        assert!(remove_owned_candidate(&root, &candidate).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"owned");
        drop(reader);

        let mut permissions = fs::metadata(&original).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(original, permissions).unwrap();
        remove_owned_candidate(&root, &candidate).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn windows_cleanup_rejects_replaced_root_and_same_name_replaced_child() {
        let temp = tempfile::tempdir().unwrap();
        let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let candidate = candidate_fixture(&root, temp.path());
        let path = temp.path().join(&candidate.id);
        let payload = path.join("payload/SKILL.md");
        let original_file = temp.path().join("saved-file");
        fs::rename(&payload, &original_file).unwrap();
        fs::write(&payload, b"owned").unwrap();
        assert!(remove_owned_candidate(&root, &candidate).is_err());
        assert_eq!(fs::read(&payload).unwrap(), b"owned");
        fs::remove_file(payload).unwrap();
        fs::rename(original_file, path.join("payload/SKILL.md")).unwrap();

        let saved_root = temp.path().join("saved-root");
        fs::rename(&path, &saved_root).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("foreign"), b"foreign").unwrap();
        assert!(remove_owned_candidate(&root, &candidate).is_err());
        assert_eq!(fs::read(path.join("foreign")).unwrap(), b"foreign");
        assert_eq!(
            fs::read(saved_root.join("payload/SKILL.md")).unwrap(),
            b"owned"
        );
    }
}
