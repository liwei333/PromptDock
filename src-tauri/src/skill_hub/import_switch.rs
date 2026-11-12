use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportOperation, ImportOperationKind, ImportOperationState, ImportOperationTransition,
    },
    import_backup::{
        ValidatedBinding, revalidate_current_facts, validate_binding,
        verify_existing_backed_up_checkpoint,
    },
    import_persistence::{
        ImmutablePublishFault, PersistenceError, open_control_root, open_or_create_dir,
        publish_immutable_file, read_immutable_file, sync_dir,
    },
    import_stage::{
        StagedCandidate, StagedCheckpoint, load_staged_checkpoint, staged_recovery_metadata,
        validate_checkpoint_and_candidate, validate_staged_checkpoint, validate_staged_recovery,
    },
    repositories::SkillHubRepository,
    security::{open_verified_root, verify_stored_root},
    services::SkillHubService,
};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const FILE: &str = "switching.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CompletedState {
    Staged,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Switch,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    TargetAbsent,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CheckpointRef {
    path: String,
    sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Library {
    id: String,
    identity: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Baseline {
    identity: String,
    hash: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    proposed_folder: String,
    disposition: Disposition,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SwitchingCheckpoint {
    schema_version: u32,
    checkpoint_version: u32,
    operation_id: String,
    kind: ImportOperationKind,
    previous: CheckpointRef,
    candidate: StagedCandidate,
    library: Library,
    baseline: Baseline,
    target: Target,
    last_completed_state: CompletedState,
    intent: Intent,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SwitchingRecoveryMetadata {
    schema_version: u32,
    last_completed_state: CompletedState,
    backup_disposition: Disposition,
    journal_version: u32,
    journal_path: String,
    journal_sha256: String,
    staged_checkpoint_version: u32,
    staged_checkpoint_path: String,
    staged_checkpoint_sha256: String,
    staging_path: String,
    staging_manifest_hash: String,
    switching_checkpoint_version: u32,
    switching_checkpoint_path: String,
    switching_checkpoint_sha256: String,
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) enum SwitchTestFault {
    Write,
    Sync,
    Publish,
    ReadBack,
}
#[derive(Default)]
pub(crate) struct SwitchOptions {
    #[cfg(test)]
    pub(crate) fault: Option<SwitchTestFault>,
    #[cfg(test)]
    pub(crate) after_durable: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) publish_barrier: Option<std::sync::Arc<std::sync::Barrier>>,
}

pub(crate) async fn checkpoint_import_switching(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
) -> Result<ImportOperation, AppError> {
    checkpoint_import_switching_with_options(
        service,
        repository,
        control_root,
        operation_id,
        SwitchOptions::default(),
    )
    .await
}

pub(crate) async fn checkpoint_import_switching_with_options(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control_root: &Path,
    operation_id: &str,
    options: SwitchOptions,
) -> Result<ImportOperation, AppError> {
    if Uuid::parse_str(operation_id)
        .map_err(|_| invalid())?
        .to_string()
        != operation_id
    {
        return Err(invalid());
    }
    let operation = repository
        .get_import_operation(operation_id)
        .await?
        .ok_or(AppError::NotFound("导入操作"))?;
    if !matches!(
        operation.state,
        ImportOperationState::Staged | ImportOperationState::Switching
    ) {
        return Err(conflict());
    }
    let binding = validate_binding(&operation).map_err(|_| invalid())?;
    let journal = verify_existing_backed_up_checkpoint(control_root, &operation)
        .await
        .map_err(|_| invalid())?;
    let staged_bytes = load_staged_checkpoint(control_root, operation_id)
        .await
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let staged = validate_checkpoint_and_candidate(
        service,
        control_root,
        &operation,
        &binding,
        &journal.relative_path,
        &journal.sha256,
        &staged_bytes,
    )
    .await
    .map_err(|_| invalid())?;
    let (bytes, metadata, recovery, staged_recovery) = build_switching_evidence(
        &operation,
        &binding,
        &journal.relative_path,
        &journal.sha256,
        &staged,
        &staged_bytes,
    )?;
    if operation.state == ImportOperationState::Staged {
        validate_staged_recovery(&operation.recovery_metadata, &staged_recovery)
            .map_err(|_| invalid())?;
    } else {
        validate_recovery(&operation, &recovery)?;
    }
    let require_absence = operation.state == ImportOperationState::Staged;
    if require_absence {
        revalidate_current_facts(service, &operation, &binding)
            .await
            .map_err(|_| stale())?;
    }
    validate_library(service, &operation, &binding.source.folder, require_absence).await?;
    let control = control_root.to_path_buf();
    let id = operation_id.to_string();
    let expected = bytes.clone();
    let switching = operation.state == ImportOperationState::Switching;
    #[cfg(test)]
    let mut options = options;
    #[cfg(not(test))]
    let _ = options;
    #[cfg(test)]
    let fault = options.fault;
    #[cfg(test)]
    let barrier = options.publish_barrier.take();
    tokio::task::spawn_blocking(move || {
        let root = open_control_root(&control).map_err(map_io)?;
        let hub = open_or_create_dir(&root, "skill_hub", false).map_err(map_io)?;
        let journals = open_or_create_dir(&hub, "journals", false).map_err(map_io)?;
        let dir = open_or_create_dir(&journals, &id, false).map_err(map_io)?;
        let actual = if switching {
            read_immutable_file(&dir, FILE, MAX_BYTES)
                .map_err(map_io)?
                .ok_or_else(invalid)?
        } else {
            #[cfg(test)]
            if let Some(barrier) = barrier {
                barrier.wait();
            }
            let publish_fault = ImmutablePublishFault::None;
            #[cfg(test)]
            let publish_fault = match fault {
                Some(SwitchTestFault::Write) => ImmutablePublishFault::Write,
                Some(SwitchTestFault::Publish) => ImmutablePublishFault::Publish,
                Some(SwitchTestFault::ReadBack) => ImmutablePublishFault::ReadBack,
                _ => publish_fault,
            };
            publish_immutable_file(
                &dir,
                FILE,
                ".switching-",
                &expected,
                MAX_BYTES,
                publish_fault,
                || Ok(()),
            )
            .map_err(map_io)?
            .bytes
        };
        // An existing winner must be canonical, typed and exactly byte-identical.
        let parsed: SwitchingCheckpoint = serde_json::from_slice(&actual).map_err(|_| invalid())?;
        if actual != expected || serde_json::to_vec(&parsed).map_err(|_| invalid())? != expected {
            return Err(invalid());
        }
        // Also synchronize a reused winner: a previous publisher may have crashed before its directory sync.
        #[cfg(test)]
        if matches!(fault, Some(SwitchTestFault::Sync)) {
            return Err(io());
        }
        sync_dir(&dir).map_err(map_io)?;
        let readback = read_immutable_file(&dir, FILE, MAX_BYTES)
            .map_err(map_io)?
            .ok_or_else(invalid)?;
        if readback != expected || hash(&readback) != hash(&expected) {
            return Err(invalid());
        }
        Ok(())
    })
    .await
    .map_err(|_| io())??;
    #[cfg(test)]
    if let Some(hook) = options.after_durable.take() {
        hook();
    }
    // Re-read the entire immutable chain and candidate after durability, before any DB mutation.
    let journal_after = verify_existing_backed_up_checkpoint(control_root, &operation)
        .await
        .map_err(|_| invalid())?;
    let staged_after = load_staged_checkpoint(control_root, operation_id)
        .await
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    if journal_after != journal || staged_after != staged_bytes {
        return Err(invalid());
    }
    validate_checkpoint_and_candidate(
        service,
        control_root,
        &operation,
        &binding,
        &journal.relative_path,
        &journal.sha256,
        &staged_after,
    )
    .await
    .map_err(|_| invalid())?;
    let final_control = control_root.to_path_buf();
    let final_id = operation_id.to_string();
    tokio::task::spawn_blocking(move || {
        let root = open_control_root(&final_control).map_err(map_io)?;
        let hub = open_or_create_dir(&root, "skill_hub", false).map_err(map_io)?;
        let journals = open_or_create_dir(&hub, "journals", false).map_err(map_io)?;
        let directory = open_or_create_dir(&journals, &final_id, false).map_err(map_io)?;
        let current = read_immutable_file(&directory, FILE, MAX_BYTES)
            .map_err(map_io)?
            .ok_or_else(invalid)?;
        if current != bytes {
            return Err(invalid());
        }
        Ok(())
    })
    .await
    .map_err(|_| io())??;
    if require_absence {
        revalidate_current_facts(service, &operation, &binding)
            .await
            .map_err(|_| stale())?;
    }
    validate_library(service, &operation, &binding.source.folder, require_absence).await?;
    if switching {
        return Ok(operation);
    }
    match repository
        .transition_import_operation(
            operation_id,
            ImportOperationTransition {
                expected_state: ImportOperationState::Staged,
                next_state: ImportOperationState::Switching,
                recovery_metadata: metadata,
                failure: None,
            },
        )
        .await
    {
        Ok(current) => Ok(current),
        Err(error) if error.code() == "IMPORT_STATE_CONFLICT" => {
            let current = repository
                .get_import_operation(operation_id)
                .await?
                .ok_or_else(conflict)?;
            if current.state != ImportOperationState::Switching
                || current.binding != operation.binding
            {
                return Err(conflict());
            }
            validate_recovery(&current, &recovery)?;
            Ok(current)
        }
        Err(error) => Err(error),
    }
}

fn build_switching_evidence(
    operation: &ImportOperation,
    binding: &ValidatedBinding,
    journal_path: &str,
    journal_sha256: &str,
    staged: &StagedCheckpoint,
    staged_bytes: &[u8],
) -> Result<
    (
        Vec<u8>,
        serde_json::Value,
        SwitchingRecoveryMetadata,
        super::import_stage::StagedRecoveryMetadata,
    ),
    AppError,
> {
    let operation_id = operation.id.as_str();
    let staged_recovery = staged_recovery_metadata(
        operation_id,
        journal_path,
        journal_sha256,
        staged,
        staged_bytes,
    );
    let staged_path = format!("skill_hub/journals/{operation_id}/staged.json");
    let checkpoint = SwitchingCheckpoint {
        schema_version: 1,
        checkpoint_version: staged.checkpoint_version,
        operation_id: operation_id.to_string(),
        kind: ImportOperationKind::Import,
        previous: CheckpointRef {
            path: staged_path.clone(),
            sha256: hash(staged_bytes),
        },
        candidate: staged.candidate.clone(),
        library: Library {
            id: operation.binding.library_id.clone(),
            identity: operation.binding.library_identity.clone(),
        },
        baseline: Baseline {
            identity: operation.binding.baseline_identity.clone(),
            hash: operation.binding.baseline_hash.clone(),
        },
        target: Target {
            proposed_folder: binding.source.folder.clone(),
            disposition: Disposition::TargetAbsent,
        },
        last_completed_state: CompletedState::Staged,
        intent: Intent::Switch,
    };
    let bytes = serde_json::to_vec(&checkpoint).map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let mut metadata = serde_json::to_value(&staged_recovery).map_err(|_| invalid())?;
    metadata["switchingCheckpointVersion"] = staged.checkpoint_version.into();
    metadata["switchingCheckpointPath"] =
        format!("skill_hub/journals/{operation_id}/{FILE}").into();
    metadata["switchingCheckpointSha256"] = hash(&bytes).into();
    let recovery: SwitchingRecoveryMetadata =
        serde_json::from_value(metadata.clone()).map_err(|_| invalid())?;
    Ok((bytes, metadata, recovery, staged_recovery))
}

// Structural evidence validation deliberately does not require the historical candidate location.
pub(crate) async fn read_switching_evidence(
    control_root: &Path,
    operation: &ImportOperation,
    binding: &ValidatedBinding,
) -> Result<(StagedCandidate, Vec<u8>, serde_json::Value), AppError> {
    let journal = verify_existing_backed_up_checkpoint(control_root, operation).await?;
    let staged_bytes = load_staged_checkpoint(control_root, &operation.id)
        .await?
        .ok_or_else(invalid)?;
    let staged = validate_staged_checkpoint(
        operation,
        binding,
        &journal.relative_path,
        &journal.sha256,
        &staged_bytes,
    )?;
    let (bytes, metadata, _, _) = build_switching_evidence(
        operation,
        binding,
        &journal.relative_path,
        &journal.sha256,
        &staged,
        &staged_bytes,
    )?;
    let control = control_root.to_path_buf();
    let id = operation.id.clone();
    let expected = bytes.clone();
    tokio::task::spawn_blocking(move || {
        let root = open_control_root(&control).map_err(map_io)?;
        let hub = open_or_create_dir(&root, "skill_hub", false).map_err(map_io)?;
        let journals = open_or_create_dir(&hub, "journals", false).map_err(map_io)?;
        let dir = open_or_create_dir(&journals, &id, false).map_err(map_io)?;
        let actual = read_immutable_file(&dir, FILE, MAX_BYTES)
            .map_err(map_io)?
            .ok_or_else(invalid)?;
        let parsed: SwitchingCheckpoint = serde_json::from_slice(&actual).map_err(|_| invalid())?;
        if actual != expected || serde_json::to_vec(&parsed).map_err(|_| invalid())? != expected {
            return Err(invalid());
        }
        Ok(())
    })
    .await
    .map_err(|_| io())??;
    Ok((staged.candidate, bytes, metadata))
}

async fn validate_library(
    service: &SkillHubService,
    operation: &ImportOperation,
    folder: &str,
    absent: bool,
) -> Result<(), AppError> {
    let library = service.get_library().await?.ok_or_else(stale)?;
    if library.id != operation.binding.library_id
        || library.identity != operation.binding.library_identity
    {
        return Err(stale());
    }
    let folder = folder.to_string();
    tokio::task::spawn_blocking(move || {
        let canonical = verify_stored_root(Path::new(&library.canonical_path), &library.identity)
            .map_err(|_| stale())?;
        let root = open_verified_root(&canonical, &library.identity).map_err(|_| stale())?;
        if absent {
            match root.symlink_metadata(folder) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(stale()),
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| io())?
}
fn validate_recovery(
    operation: &ImportOperation,
    expected: &SwitchingRecoveryMetadata,
) -> Result<(), AppError> {
    let actual: SwitchingRecoveryMetadata =
        serde_json::from_value(operation.recovery_metadata.clone()).map_err(|_| invalid())?;
    if actual != *expected {
        return Err(invalid());
    }
    Ok(())
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn invalid() -> AppError {
    AppError::skill_hub("IMPORT_SWITCHING_INVALID", "切换意图或校验链无效")
}
fn io() -> AppError {
    AppError::skill_hub("IMPORT_SWITCHING_IO", "无法持久化或读取切换意图")
}
fn stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "中央库或目标状态已变化")
}
fn conflict() -> AppError {
    AppError::skill_hub("IMPORT_STATE_CONFLICT", "导入操作状态不允许切换意图")
}
fn map_io(error: PersistenceError) -> AppError {
    match error {
        PersistenceError::Invalid => invalid(),
        PersistenceError::Io => io(),
    }
}
