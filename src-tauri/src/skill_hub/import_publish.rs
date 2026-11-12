//! New-only central publication. The write-ahead directory identity proves ownership after rename.
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
use super::directory_move::rename_directory_noreplace;
#[cfg(windows)]
use super::directory_move::{open_directory_for_rename, rename_open_directory_noreplace};

#[cfg(any(target_os = "macos", windows))]
use super::import_persistence::{FileStamp, TreeStamps};

use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    domain::{
        ImportOperation, ImportOperationKind, ImportOperationState, ImportOperationTransition,
    },
    import_backup::{ValidatedBinding, revalidate_current_facts, validate_binding},
    import_persistence::{
        ImmutablePublishFault, PersistenceError, open_control_root, open_or_create_dir,
        publish_immutable_file, read_immutable_file, sync_dir,
    },
    import_stage::{StagedCandidate, open_staged_candidate_parent, verify_candidate_tree},
    import_switch::read_switching_evidence,
    repositories::{SkillHubRepository, read_import_operation},
    security::{
        cap_identity, is_cap_link_like, open_verified_root, valid_handle_identity,
        verify_publish_library_root, verify_stored_root,
    },
    services::SkillHubService,
};
use crate::domain::errors::AppError;

// The Windows integration test drives the backend with isolated files. The
// user-facing confirmation gate stays closed until native acceptance passes.
pub(super) const FILESYSTEM_IMPORT_AVAILABLE: bool =
    cfg!(any(target_os = "macos", all(windows, test)));

const LIMIT: u64 = 2 * 1024 * 1024;
const INTENT: &str = "publish-intent.json";
const VERIFIED: &str = "fs-verified.json";
const CLEANUP_DONE: &str = "cleanup-done.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reference {
    path: String,
    sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Library {
    id: String,
    identity: String,
}

struct VerifiedCandidate {
    directory: Dir,
    #[cfg(any(target_os = "macos", windows))]
    stamps: PublishStamps,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone)]
struct PublishStamps {
    tree: TreeStamps,
    journal: Vec<FileStamp>,
}

#[cfg(any(target_os = "macos", windows))]
impl PublishStamps {
    fn capture(
        candidate: &Dir,
        journal: &Dir,
        binding: &ValidatedBinding,
    ) -> Result<Self, AppError> {
        let tree = TreeStamps::capture(
            candidate,
            binding
                .source
                .files
                .iter()
                .map(|file| file.relative_path.as_str()),
        )
        .map_err(|_| invalid())?;
        let journal = Self::journal(journal)?;
        Ok(Self { tree, journal })
    }

    fn journal(directory: &Dir) -> Result<Vec<FileStamp>, AppError> {
        ["journal.json", "staged.json", "switching.json", INTENT]
            .into_iter()
            .map(|name| FileStamp::read(directory, Some(OsStr::new(name))).map_err(|_| invalid()))
            .collect()
    }

    fn recheck(&self, candidate: &Dir, journal: &Dir) -> Result<(), AppError> {
        self.tree.recheck(candidate).map_err(|_| invalid())?;
        if Self::journal(journal)? != self.journal {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    TargetAbsent,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CompletedState {
    FsVerified,
    CleanupDone,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishIntent {
    schema_version: u32,
    checkpoint_version: u32,
    operation_id: String,
    kind: ImportOperationKind,
    previous: Reference,
    candidate_path: String,
    candidate_identity: String,
    library: Library,
    folder: String,
    manifest_hash: String,
    disposition: Disposition,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FsVerified {
    schema_version: u32,
    checkpoint_version: u32,
    operation_id: String,
    previous: Reference,
    switching: Reference,
    library: Library,
    folder: String,
    target_identity: String,
    manifest: StagedCandidate,
    last_completed_state: CompletedState,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanupCheckpoint {
    schema_version: u32,
    checkpoint_version: u32,
    operation_id: String,
    previous: Reference,
    target_identity: String,
    last_completed_state: CompletedState,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublishFault {
    AfterIntent,
    AfterRename,
    AfterParentSync,
    BeforeCheckpoint,
    BeforeDb,
    Exdev,
    Unsupported,
}
type CanonicalIntent = (PublishIntent, Vec<u8>);
#[cfg(test)]
type ImmutableHook = (&'static str, Box<dyn FnOnce() + Send>);
#[derive(Default)]
pub(crate) struct PublishOptions {
    pub(crate) resume_only: bool,
    #[cfg(test)]
    pub(crate) fault: Option<PublishFault>,
    #[cfg(test)]
    pub(crate) before_rename: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) after_rename: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) before_final_rechecks: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) after_staged_check: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) after_intent: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) immutable_fault: Option<(&'static str, ImmutablePublishFault)>,
    #[cfg(test)]
    pub(crate) before_immutable: Option<ImmutableHook>,
    #[cfg(test)]
    pub(crate) after_checkpoint: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(test)]
    pub(crate) intent_barrier: Option<std::sync::Arc<std::sync::Barrier>>,
}

impl PublishOptions {
    pub(crate) fn resume_only(mut self) -> Self {
        self.resume_only = true;
        self
    }
}

pub(crate) async fn publish_import(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<ImportOperation, AppError> {
    publish_import_with_options(service, repository, control, id, PublishOptions::default()).await
}

pub(crate) async fn publish_import_with_options(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
    options: PublishOptions,
) -> Result<ImportOperation, AppError> {
    if Uuid::parse_str(id).map_err(|_| invalid())?.to_string() != id {
        return Err(invalid());
    }
    // No other platform is allowed to silently substitute weaker rename semantics.
    if !FILESYSTEM_IMPORT_AVAILABLE {
        return Err(unsupported());
    }
    let operation = repository
        .get_import_operation(id)
        .await?
        .ok_or(AppError::NotFound("导入操作"))?;
    if !matches!(
        operation.state,
        ImportOperationState::Switching | ImportOperationState::FsVerified
    ) {
        return Err(conflict());
    }
    if operation.kind != ImportOperationKind::Import
        || operation.recovery_from_state.is_some()
        || operation.error_code.is_some()
        || operation.error_summary.is_some()
        || operation.finished_at.is_some()
    {
        return Err(invalid());
    }
    let context = Context::load(service, control, operation.clone()).await?;
    // Only the pre-rename location requires a New baseline. A concurrent publisher can have
    // completed the rename while preview was running; re-inspect the ownership evidence.
    let initial = context.clone();
    let before_move = tokio::task::spawn_blocking(move || initial.before_move())
        .await
        .map_err(|_| io())??;
    if before_move {
        if options.resume_only {
            return Err(awaiting_move());
        }
        let facts = revalidate_current_facts(service, &operation, &context.binding).await;
        if let Err(error) = facts {
            let retry = context.clone();
            if tokio::task::spawn_blocking(move || retry.before_move())
                .await
                .map_err(|_| io())??
            {
                return Err(error);
            }
        }
    }
    let prepare = context.clone();
    let options = tokio::task::spawn_blocking(move || prepare.durable_intent(options))
        .await
        .map_err(|_| io())??;
    current_library(service, &operation).await?;
    let evidence = context
        .clone()
        .publish(service, repository, options)
        .await?;
    // Re-open all historical evidence after filesystem durability and before the short DB transaction.
    let after = read_switching_evidence(control, &operation, &context.binding)
        .await
        .map_err(|_| invalid())?;
    if after
        != (
            context.candidate.clone(),
            context.switching_bytes.clone(),
            context.historical.clone(),
        )
    {
        return Err(invalid());
    }
    current_library(service, &operation).await?;
    let final_context = context.clone();
    let final_evidence = evidence.clone();
    tokio::task::spawn_blocking(move || final_context.verify_final(&final_evidence))
        .await
        .map_err(|_| io())??;
    let metadata = recovery(&context.historical, &evidence);
    if operation.state == ImportOperationState::FsVerified {
        if operation.recovery_metadata != metadata {
            return Err(invalid());
        }
        return Ok(operation);
    }
    match repository
        .transition_import_operation(
            id,
            ImportOperationTransition {
                expected_state: ImportOperationState::Switching,
                next_state: ImportOperationState::FsVerified,
                recovery_metadata: metadata.clone(),
                failure: None,
            },
        )
        .await
    {
        Ok(updated) => Ok(updated),
        Err(error) if error.code() == "IMPORT_STATE_CONFLICT" => {
            let current = repository
                .get_import_operation(id)
                .await?
                .ok_or_else(conflict)?;
            if current.state != ImportOperationState::FsVerified
                || current.binding != operation.binding
                || current.recovery_metadata != metadata
                || current.recovery_from_state.is_some()
            {
                return Err(conflict());
            }
            let final_context = context;
            let final_evidence = evidence;
            tokio::task::spawn_blocking(move || final_context.verify_final(&final_evidence))
                .await
                .map_err(|_| io())??;
            Ok(current)
        }
        Err(error) => Err(error),
    }
}

pub(crate) async fn commit_published_import(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<ImportOperation, AppError> {
    commit_published_import_after_read(service, repository, control, id, || {}).await
}

pub(crate) async fn commit_published_import_after_read(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
    after_read: impl FnOnce(),
) -> Result<ImportOperation, AppError> {
    if Uuid::parse_str(id).map_err(|_| invalid())?.to_string() != id {
        return Err(invalid());
    }
    if !FILESYSTEM_IMPORT_AVAILABLE {
        return Err(unsupported());
    }
    let operation = repository
        .get_import_operation(id)
        .await?
        .ok_or_else(conflict)?;
    if !matches!(
        operation.state,
        ImportOperationState::FsVerified | ImportOperationState::DbCommitted
    ) {
        return Err(conflict());
    }
    let context = Context::load(service, control, operation.clone()).await?;
    let folder = context.binding.source.folder.clone();
    let verifier = context.clone();
    let (snapshot, guard) = tokio::task::spawn_blocking(move || verifier.read_published_snapshot())
        .await
        .map_err(|_| io())??;
    after_read();
    repository
        .commit_verified_import(&operation, &folder, &snapshot, move || {
            guard.recheck(&context)
        })
        .await
}

pub(crate) async fn finalize_published_import(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<ImportOperation, AppError> {
    if Uuid::parse_str(id).map_err(|_| invalid())?.to_string() != id {
        return Err(invalid());
    }
    if !FILESYSTEM_IMPORT_AVAILABLE {
        return Err(unsupported());
    }
    let operation = repository
        .get_import_operation(id)
        .await?
        .ok_or_else(conflict)?;
    if !matches!(
        operation.state,
        ImportOperationState::DbCommitted | ImportOperationState::CleanupDone
    ) {
        return Err(conflict());
    }
    let context = Context::load(service, control, operation.clone()).await?;
    let folder = context.binding.source.folder.clone();
    let verifier = context.clone();
    let (snapshot, guard) = tokio::task::spawn_blocking(move || verifier.read_published_snapshot())
        .await
        .map_err(|_| io())??;
    if operation.state == ImportOperationState::DbCommitted {
        repository
            .verify_committed_import_index(&operation, &folder, &snapshot)
            .await?;
    }
    let prepare = context.clone();
    let (metadata, evidence) = tokio::task::spawn_blocking(move || prepare.finalize(guard))
        .await
        .map_err(|_| io())??;
    repository
        .finalize_import_operation(&operation, &folder, &snapshot, metadata, move || {
            evidence.recheck(&context)
        })
        .await
}

#[cfg(target_os = "macos")]
pub(super) async fn unpublished_migration_guard(
    service: &SkillHubService,
    control: &Path,
    operation: ImportOperation,
) -> Result<impl Fn() -> Result<(), AppError> + Send, AppError> {
    let context = Context::load(service, control, operation).await?;
    Ok(move || {
        let handles = context.handles()?;
        let folder = &context.binding.source.folder;
        let candidate = handles
            .staged_identity(folder)?
            .ok_or_else(target_conflict)?;
        if context
            .candidate
            .directory_identity
            .as_ref()
            .is_some_and(|expected| expected != &candidate)
        {
            return Err(target_conflict());
        }
        let intent = context.intent(&handles)?;
        let target = entry_identity(&handles.library, folder)?;
        if let Some((intent, _)) = intent {
            if candidate != intent.candidate_identity {
                return Err(target_conflict());
            }
        } else {
            if target.is_some() {
                return Err(target_conflict());
            }
            let tree = open_or_create_dir(handles.parent()?, folder, false).map_err(map_io)?;
            if directory_identity(&tree)? != candidate {
                return Err(invalid());
            }
            verify_candidate_tree(&tree, &context.binding.source).map_err(|_| invalid())?;
        }
        if target.as_ref() == Some(&candidate)
            || entry_identity(&handles.library, folder)? != target
            || handles.staged_identity(folder)?.as_ref() != Some(&candidate)
        {
            return Err(target_conflict());
        }
        // A persisted completion marker conflicts with any claim that the
        // operation is still safe to stop before publication.
        match handles.journal.symlink_metadata(VERIFIED) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(invalid()),
        }
        context.check_handles(&handles)
    })
}

async fn lock_migration_publication(
    repository: &SkillHubRepository,
    operation: &ImportOperation,
) -> Result<Option<sqlx::Transaction<'static, sqlx::Sqlite>>, AppError> {
    let migration: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sh_skill_migrations WHERE id = ?)")
            .bind(&operation.id)
            .fetch_one(repository.pool())
            .await?;
    if !migration {
        return Ok(None);
    }
    let mut tx = repository.pool().begin_with("BEGIN IMMEDIATE").await?;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_skill_migrations WHERE id = ? AND ended_at IS NULL)",
    )
    .bind(&operation.id)
    .fetch_one(&mut *tx)
    .await?;
    let current = read_import_operation(&mut *tx, &operation.id).await?;
    if !active || current.as_ref() != Some(operation) {
        return Err(conflict());
    }
    Ok(Some(tx))
}

pub(super) async fn current_library(
    service: &SkillHubService,
    operation: &ImportOperation,
) -> Result<String, AppError> {
    let library = service.get_library().await?.ok_or_else(stale)?;
    if library.id != operation.binding.library_id
        || library.identity != operation.binding.library_identity
    {
        return Err(stale());
    }
    Ok(library.canonical_path)
}

#[derive(Clone)]
struct Context {
    control: PathBuf,
    control_canonical: PathBuf,
    library: PathBuf,
    operation: ImportOperation,
    binding: std::sync::Arc<ValidatedBinding>,
    candidate: StagedCandidate,
    switching_bytes: Vec<u8>,
    historical: Value,
}
#[derive(Clone)]
struct Evidence {
    intent: PublishIntent,
    intent_bytes: Vec<u8>,
    checkpoint: FsVerified,
    checkpoint_bytes: Vec<u8>,
}

#[derive(Clone)]
struct PublishedGuard {
    target_identity: String,
    #[cfg(any(target_os = "macos", windows))]
    stamps: PublishStamps,
    #[cfg(any(target_os = "macos", windows))]
    checkpoint: FileStamp,
}

#[derive(Clone)]
struct CleanupEvidence {
    guard: PublishedGuard,
    bytes: Vec<u8>,
}

impl CleanupEvidence {
    fn recheck(&self, context: &Context) -> Result<(), AppError> {
        let handles = context.handles()?;
        self.guard.recheck_with_handles(context, &handles)?;
        let actual = read_immutable_file(&handles.journal, CLEANUP_DONE, self.bytes.len() as u64)
            .map_err(map_io)?
            .ok_or_else(invalid)?;
        if actual != self.bytes {
            return Err(invalid());
        }
        handles.verify_no_staged_payload()?;
        context.check_handles(&handles)
    }
}

impl PublishedGuard {
    fn recheck(&self, context: &Context) -> Result<(), AppError> {
        let handles = context.handles()?;
        self.recheck_with_handles(context, &handles)
    }

    fn recheck_with_handles(&self, context: &Context, handles: &Handles) -> Result<(), AppError> {
        let folder = &context.binding.source.folder;
        let target = open_or_create_dir(&handles.library, folder, false).map_err(map_io)?;
        if directory_identity(&target)? != self.target_identity {
            return Err(target_conflict());
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            self.stamps.recheck(&target, &handles.journal)?;
            let checkpoint = FileStamp::read(&handles.journal, Some(OsStr::new(VERIFIED)))
                .map_err(|_| invalid())?;
            if checkpoint != self.checkpoint {
                return Err(invalid());
            }
        }
        context.check_handles(handles)?;
        if handles.staged_identity(folder)?.is_some()
            || entry_identity(&handles.library, folder)?.as_deref()
                != Some(self.target_identity.as_str())
        {
            return Err(target_conflict());
        }
        Ok(())
    }
}
struct Handles {
    control: Dir,
    journal: Dir,
    parent: Option<Dir>,
    library: Dir,
}

impl Handles {
    fn parent(&self) -> Result<&Dir, AppError> {
        self.parent.as_ref().ok_or_else(target_conflict)
    }

    fn staged_identity(&self, folder: &str) -> Result<Option<String>, AppError> {
        match &self.parent {
            Some(parent) => entry_identity(parent, folder),
            None => Ok(None),
        }
    }

    fn verify_no_staged_payload(&self) -> Result<(), AppError> {
        if let Some(parent) = &self.parent {
            verify_no_staged_payload(parent)?;
        }
        Ok(())
    }
}

impl Context {
    async fn load(
        service: &SkillHubService,
        control: &Path,
        operation: ImportOperation,
    ) -> Result<Self, AppError> {
        let binding = validate_binding(&operation).map_err(|_| invalid())?;
        let chain = read_switching_evidence(control, &operation, &binding)
            .await
            .map_err(|_| invalid())?;
        if operation.state == ImportOperationState::Switching
            && operation.recovery_metadata != chain.2
        {
            return Err(invalid());
        }
        let library = current_library(service, &operation).await?;
        let control_path = control.to_path_buf();
        let control_canonical = tokio::task::spawn_blocking(move || {
            let root = open_control_root(&control_path).map_err(map_io)?;
            let canonical = control_path.canonicalize().map_err(|_| io())?;
            let canonical_root = open_control_root(&canonical).map_err(map_io)?;
            if directory_identity(&root)? != directory_identity(&canonical_root)? {
                return Err(invalid());
            }
            Ok(canonical)
        })
        .await
        .map_err(|_| io())??;
        Ok(Self {
            control: control.to_path_buf(),
            control_canonical,
            library: PathBuf::from(library),
            operation,
            binding: std::sync::Arc::new(binding),
            candidate: chain.0.clone(),
            switching_bytes: chain.1.clone(),
            historical: chain.2.clone(),
        })
    }

    fn read_published_snapshot(
        &self,
    ) -> Result<(super::domain::StableSnapshot, PublishedGuard), AppError> {
        let handles = self.handles()?;
        let (intent, intent_bytes) = self.intent(&handles)?.ok_or_else(invalid)?;
        let checkpoint = self.checkpoint(&intent, &intent_bytes);
        let checkpoint_bytes = encode(&checkpoint)?;
        let evidence = Evidence {
            intent,
            intent_bytes,
            checkpoint,
            checkpoint_bytes,
        };
        let mut persisted = self.operation.recovery_metadata.clone();
        if matches!(
            self.operation.state,
            ImportOperationState::DbCommitted | ImportOperationState::CleanupDone
        ) {
            if persisted.get("lastCompletedState").and_then(Value::as_str)
                != Some(self.operation.state.as_str())
            {
                return Err(invalid());
            }
            if self.operation.state == ImportOperationState::CleanupDone {
                let object = persisted.as_object_mut().ok_or_else(invalid)?;
                object.remove("cleanupCheckpointPath");
                object.remove("cleanupCheckpointSha256");
            }
            persisted["lastCompletedState"] = "fs_verified".into();
        }
        if persisted != recovery(&self.historical, &evidence) {
            return Err(invalid());
        }
        let target = open_or_create_dir(&handles.library, &self.binding.source.folder, false)
            .map_err(map_io)?;
        if directory_identity(&target)? != evidence.intent.candidate_identity {
            return Err(target_conflict());
        }
        let guard = PublishedGuard {
            target_identity: evidence.intent.candidate_identity.clone(),
            #[cfg(any(target_os = "macos", windows))]
            stamps: PublishStamps::capture(&target, &handles.journal, &self.binding)?,
            #[cfg(any(target_os = "macos", windows))]
            checkpoint: FileStamp::read(&handles.journal, Some(OsStr::new(VERIFIED)))
                .map_err(|_| invalid())?,
        };
        self.verify_final(&evidence)?;
        let snapshot = super::services::read_published_skill(&target, &self.binding.source.folder)?;
        if snapshot.manifest_hash != self.binding.source.manifest_hash
            || snapshot.excluded_count != 0
        {
            return Err(invalid());
        }
        Ok((snapshot, guard))
    }

    fn finalize(&self, guard: PublishedGuard) -> Result<(Value, CleanupEvidence), AppError> {
        let handles = self.handles()?;
        guard.recheck_with_handles(self, &handles)?;
        handles.verify_no_staged_payload()?;
        let mut metadata = self.operation.recovery_metadata.clone();
        let verified_hash = metadata
            .get("fsVerifiedCheckpointSha256")
            .and_then(Value::as_str)
            .ok_or_else(invalid)?
            .to_owned();
        let checkpoint = CleanupCheckpoint {
            schema_version: 1,
            checkpoint_version: 1,
            operation_id: self.operation.id.clone(),
            previous: Reference {
                path: relative(&self.operation.id, VERIFIED),
                sha256: verified_hash,
            },
            target_identity: guard.target_identity.clone(),
            last_completed_state: CompletedState::CleanupDone,
        };
        let bytes = encode(&checkpoint)?;
        metadata["lastCompletedState"] = "cleanup_done".into();
        metadata["cleanupCheckpointPath"] = relative(&self.operation.id, CLEANUP_DONE).into();
        metadata["cleanupCheckpointSha256"] = hash(&bytes).into();
        if self.operation.state == ImportOperationState::CleanupDone {
            if self.operation.recovery_metadata != metadata {
                return Err(invalid());
            }
            require_bytes(&handles.journal, CLEANUP_DONE, &bytes)?;
        } else {
            immutable(
                &handles.journal,
                CLEANUP_DONE,
                &bytes,
                &mut PublishOptions::default(),
            )?;
        }
        if let Some(identity) = &self.candidate.container_identity {
            self.remove_library_container(&guard, identity)?;
        }
        let evidence = CleanupEvidence { guard, bytes };
        evidence.recheck(self)?;
        Ok((metadata, evidence))
    }

    fn remove_library_container(
        &self,
        guard: &PublishedGuard,
        expected_identity: &str,
    ) -> Result<(), AppError> {
        let handles = self.handles()?;
        guard.recheck_with_handles(self, &handles)?;
        handles.verify_no_staged_payload()?;
        if handles.parent.is_some() {
            let name = Path::new(&self.candidate.relative_path)
                .parent()
                .and_then(Path::file_name)
                .and_then(OsStr::to_str)
                .ok_or_else(invalid)?;
            match entry_identity(&handles.library, name)? {
                Some(identity) if identity == expected_identity => {
                    match handles.library.remove_dir(name) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => return Err(io()),
                    }
                }
                None => {}
                Some(_) => return Err(invalid()),
            }
        }
        sync_dir(&handles.library).map_err(map_io)
    }

    fn handles(&self) -> Result<Handles, AppError> {
        if self.control.canonicalize().map_err(|_| invalid())? != self.control_canonical {
            return Err(invalid());
        }
        let control = open_control_root(&self.control).map_err(map_io)?;
        let journal = descend(&control, &["skill_hub", "journals", &self.operation.id])?;
        let path =
            verify_publish_library_root(&self.library, &self.operation.binding.library_identity)
                .map_err(library_access_error)?;
        if path != self.library {
            return Err(stale());
        }
        let library = open_verified_root(&path, &self.operation.binding.library_identity)
            .map_err(library_access_error)?;
        let parent = open_staged_candidate_parent(
            &control,
            &library,
            &self.operation.id,
            &self.candidate,
            &self.binding.source.folder,
        )
        .map_err(|error| {
            if error.code() == "IMPORT_STAGING_IO" {
                io()
            } else {
                invalid()
            }
        })?;
        Ok(Handles {
            control,
            journal,
            parent,
            library,
        })
    }
    fn check_handles(&self, h: &Handles) -> Result<(), AppError> {
        let fresh = self.handles()?;
        for (a, b) in [
            (&fresh.control, &h.control),
            (&fresh.journal, &h.journal),
            (&fresh.library, &h.library),
        ] {
            if directory_identity(a)? != directory_identity(b)? {
                return Err(invalid());
            }
        }
        if fresh.parent.as_ref().map(directory_identity).transpose()?
            != h.parent.as_ref().map(directory_identity).transpose()?
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn expected_intent(&self, identity: String) -> PublishIntent {
        PublishIntent {
            schema_version: 1,
            checkpoint_version: 1,
            operation_id: self.operation.id.clone(),
            kind: ImportOperationKind::Import,
            previous: Reference {
                path: relative(&self.operation.id, "switching.json"),
                sha256: hash(&self.switching_bytes),
            },
            candidate_path: self.candidate.relative_path.clone(),
            candidate_identity: self
                .candidate
                .directory_identity
                .clone()
                .unwrap_or(identity),
            library: Library {
                id: self.operation.binding.library_id.clone(),
                identity: self.operation.binding.library_identity.clone(),
            },
            folder: self.binding.source.folder.clone(),
            manifest_hash: self.binding.source.manifest_hash.clone(),
            disposition: Disposition::TargetAbsent,
        }
    }
    fn intent(&self, h: &Handles) -> Result<Option<CanonicalIntent>, AppError> {
        let Some(bytes) = read_immutable_file(&h.journal, INTENT, LIMIT).map_err(map_io)? else {
            return Ok(None);
        };
        let parsed: PublishIntent = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if !valid_handle_identity(&parsed.candidate_identity)
            || parsed != self.expected_intent(parsed.candidate_identity.clone())
            || encode(&parsed)? != bytes
        {
            return Err(invalid());
        }
        Ok(Some((parsed, bytes)))
    }
    // Returns the only two admissible ownership states. Metadata inspection never follows a link.
    fn location(&self, h: &Handles, intent: Option<&PublishIntent>) -> Result<bool, AppError> {
        let folder = &self.binding.source.folder;
        let mut candidate = h.staged_identity(folder)?;
        let target = entry_identity(&h.library, folder)?;
        // A rename between the two metadata reads can appear as dual presence of
        // one inode. Re-read the source name; real simultaneous directories still fail.
        if candidate.is_some() && candidate == target {
            candidate = h.staged_identity(folder)?;
        }
        match (candidate, target, intent) {
            (Some(c), None, i) => {
                if self.operation.state == ImportOperationState::FsVerified
                    || self
                        .candidate
                        .directory_identity
                        .as_ref()
                        .is_some_and(|expected| expected != &c)
                    || i.is_some_and(|v| v.candidate_identity != c)
                {
                    return Err(target_conflict());
                }
                let root = open_or_create_dir(h.parent()?, folder, false).map_err(map_io)?;
                if directory_identity(&root)? != c {
                    return Err(invalid());
                }
                verify_candidate_tree(&root, &self.binding.source).map_err(|_| invalid())?;
                if h.staged_identity(folder)?.as_deref() != Some(c.as_str()) {
                    return Err(invalid());
                }
                Ok(true)
            }
            (None, Some(t), Some(i)) if t == i.candidate_identity => {
                let root = open_or_create_dir(&h.library, folder, false).map_err(map_io)?;
                if directory_identity(&root)? != t {
                    return Err(target_conflict());
                }
                verify_candidate_tree(&root, &self.binding.source).map_err(|_| invalid())?;
                if entry_identity(&h.library, folder)?.as_deref() != Some(t.as_str()) {
                    return Err(target_conflict());
                }
                Ok(false)
            }
            _ => Err(target_conflict()),
        }
    }
    fn snapshot(&self, h: &Handles) -> Result<(Option<CanonicalIntent>, bool), AppError> {
        let intent = self.intent(h)?;
        match self.location(h, intent.as_ref().map(|v| &v.0)) {
            Ok(moving) => Ok((intent, moving)),
            Err(error) => {
                let current = self.intent(h)?;
                let moving = self
                    .location(h, current.as_ref().map(|v| &v.0))
                    .map_err(|_| error)?;
                Ok((current, moving))
            }
        }
    }
    fn historical(&self, h: &Handles) -> Result<(), AppError> {
        for (name, key) in [
            ("journal.json", "journalSha256"),
            ("staged.json", "stagedCheckpointSha256"),
            ("switching.json", "switchingCheckpointSha256"),
        ] {
            let bytes = read_immutable_file(&h.journal, name, LIMIT)
                .map_err(map_io)?
                .ok_or_else(invalid)?;
            if self.historical[key].as_str() != Some(hash(&bytes).as_str()) {
                return Err(invalid());
            }
        }
        Ok(())
    }
    fn before_move(&self) -> Result<bool, AppError> {
        let h = self.handles()?;
        let (intent, result) = self.snapshot(&h)?;
        // FS_VERIFIED may never manufacture missing write-ahead evidence.
        if self.operation.state == ImportOperationState::FsVerified && intent.is_none() {
            return Err(invalid());
        }
        self.check_handles(&h)?;
        Ok(result)
    }
    fn verify_source(&self) -> Result<(), AppError> {
        let source = &self.binding.source;
        let path = verify_stored_root(Path::new(&source.canonical_path), &source.identity)
            .map_err(|_| stale())?;
        if path != Path::new(&source.canonical_path) {
            return Err(stale());
        }
        let root = open_verified_root(&path, &source.identity).map_err(|_| stale())?;
        verify_candidate_tree(&root, source).map_err(|_| stale())?;
        verify_stored_root(Path::new(&source.canonical_path), &source.identity)
            .map_err(|_| stale())?;
        Ok(())
    }
    fn durable_intent(&self, options: PublishOptions) -> Result<PublishOptions, AppError> {
        let mut options = options;
        let h = self.handles()?;
        self.historical(&h)?;
        let (previous, moving) = self.snapshot(&h)?;
        if options.resume_only && moving {
            return Err(awaiting_move());
        }
        let intent = match previous {
            Some((intent, _)) => intent,
            None => {
                if !moving {
                    return Err(invalid());
                }
                self.verify_source()?;
                match h.staged_identity(&self.binding.source.folder)? {
                    Some(identity) => self.expected_intent(identity),
                    None => self.intent(&h)?.ok_or_else(invalid)?.0,
                }
            }
        };
        // Bind the just-verified root, and refuse a replacement between inventory and intent.
        if self.location(&h, Some(&intent))? && options.resume_only {
            return Err(awaiting_move());
        }
        self.check_handles(&h)?;
        let intent_bytes = encode(&intent)?;
        #[cfg(test)]
        if let Some(barrier) = options.intent_barrier.take() {
            barrier.wait();
        }
        if options.resume_only || self.operation.state == ImportOperationState::FsVerified {
            require_bytes(&h.journal, INTENT, &intent_bytes)?;
        } else {
            immutable(&h.journal, INTENT, &intent_bytes, &mut options)?;
        }
        self.check_handles(&h)?;
        #[cfg(test)]
        if options.fault == Some(PublishFault::AfterIntent) {
            return Err(io());
        }
        #[cfg(test)]
        if let Some(hook) = options.after_intent.take() {
            hook();
        }
        Ok(options)
    }
    async fn publish(
        self,
        service: &SkillHubService,
        repository: &SkillHubRepository,
        options: PublishOptions,
    ) -> Result<Evidence, AppError> {
        let preflight = self.clone();
        let (h, intent, candidate, options) =
            tokio::task::spawn_blocking(move || preflight.prepare_publish(options))
                .await
                .map_err(|_| io())??;
        #[cfg(test)]
        let options = {
            let mut options = options;
            if let Some(hook) = options.after_staged_check.take() {
                tokio::task::spawn_blocking(hook).await.map_err(|_| io())?;
            }
            options
        };
        // Read the central facts only after the full source, history and staged
        // tree checks. An already published directory is verified by ownership.
        let baseline = if candidate.is_some() {
            revalidate_current_facts(service, &self.operation, &self.binding).await
        } else {
            Ok(())
        };
        let publication_lock = lock_migration_publication(repository, &self.operation).await?;
        tokio::task::spawn_blocking(move || {
            // A cancelled caller cannot release the writer lock while this
            // worker still has permission to move a migration directory.
            let _publication_lock = publication_lock;
            self.finish_publish(h, intent, candidate, options, baseline)
        })
        .await
        .map_err(|_| io())?
    }
    fn prepare_publish(
        &self,
        #[allow(unused_mut)] mut options: PublishOptions,
    ) -> Result<
        (
            Handles,
            CanonicalIntent,
            Option<VerifiedCandidate>,
            PublishOptions,
        ),
        AppError,
    > {
        let h = self.handles()?;
        self.historical(&h)?;
        let intent = self.intent(&h)?.ok_or_else(invalid)?;
        let moving = self.snapshot(&h)?.1;
        if !moving {
            return Ok((h, intent, None, options));
        }
        if options.resume_only {
            return Err(awaiting_move());
        }
        self.verify_source()?;
        self.check_handles(&h)?;
        #[cfg(test)]
        if let Some(hook) = options.before_rename.take() {
            hook();
        }
        #[cfg(test)]
        if let Some(hook) = options.before_final_rechecks.take() {
            hook();
        }
        self.check_handles(&h)?;
        self.verify_source()?;
        let candidate = match self.verify_staged_candidate(&h, &intent) {
            Ok(candidate) => Some(candidate),
            // The candidate can disappear here if another publisher moved it.
            Err(_)
                if self
                    .location(&h, Some(&intent.0))
                    .is_ok_and(|moving| !moving) =>
            {
                None
            }
            Err(error) => return Err(error),
        };
        Ok((h, intent, candidate, options))
    }
    fn verify_staged_candidate(
        &self,
        h: &Handles,
        (intent, intent_bytes): &CanonicalIntent,
    ) -> Result<VerifiedCandidate, AppError> {
        #[cfg(not(windows))]
        let candidate =
            open_or_create_dir(h.parent()?, &self.binding.source.folder, false).map_err(map_io)?;
        #[cfg(windows)]
        let candidate = open_directory_for_rename(
            h.parent()?,
            OsStr::new(&self.binding.source.folder),
            &intent.candidate_identity,
        )
        .map_err(|error| rename_app_error(classify_rename_error(error)))?;
        if directory_identity(&candidate)? != intent.candidate_identity {
            return Err(target_conflict());
        }
        // Record the metadata before reading the contents. Any change during
        // verification or during the central scan invalidates these reads.
        #[cfg(any(target_os = "macos", windows))]
        let stamps = PublishStamps::capture(&candidate, &h.journal, &self.binding)?;
        self.historical(h)?;
        require_bytes(&h.journal, INTENT, intent_bytes)?;
        verify_candidate_tree(&candidate, &self.binding.source).map_err(|_| invalid())?;
        Ok(VerifiedCandidate {
            directory: candidate,
            #[cfg(any(target_os = "macos", windows))]
            stamps,
        })
    }
    fn finish_publish(
        &self,
        h: Handles,
        (intent, intent_bytes): CanonicalIntent,
        candidate: Option<VerifiedCandidate>,
        mut options: PublishOptions,
        baseline: Result<(), AppError>,
    ) -> Result<Evidence, AppError> {
        if let Some(candidate) = candidate {
            self.check_handles(&h)?;
            let attempt = (|| -> Result<(), AppError> {
                baseline?;
                #[cfg(any(target_os = "macos", windows))]
                candidate.stamps.recheck(&candidate.directory, &h.journal)?;
                self.check_handles(&h)?;
                let folder = &self.binding.source.folder;
                if directory_identity(&candidate.directory)? != intent.candidate_identity
                    || h.staged_identity(folder)?.as_deref()
                        != Some(intent.candidate_identity.as_str())
                {
                    return Err(target_conflict());
                }
                #[cfg(target_os = "macos")]
                {
                    use cap_std::fs::MetadataExt;
                    let target_device = h.library.dir_metadata().map_err(|_| io())?.dev();
                    if h.parent()?.dir_metadata().map_err(|_| io())?.dev() != target_device
                        || candidate.directory.dir_metadata().map_err(|_| io())?.dev()
                            != target_device
                    {
                        return Err(unsupported());
                    }
                }
                // The baseline read and rename are separate filesystem operations.
                // RENAME_EXCL protects the target name from concurrent creation.
                let result = exclusive_rename(
                    h.parent()?,
                    folder,
                    &intent.candidate_identity,
                    &candidate.directory,
                    &h.library,
                    options_fault(&options),
                );
                result.map_err(rename_app_error)?;
                #[cfg(test)]
                if let Some(hook) = options.after_rename.take() {
                    hook();
                }
                Ok(())
            })();
            if let Err(error) = attempt {
                // Another publisher may have moved the candidate during the baseline check
                // or before open/rename. Re-read physical ownership and the full target tree.
                if !self.location(&h, Some(&intent)).is_ok_and(|moving| !moving) {
                    return Err(error);
                }
            }
            #[cfg(test)]
            if options.fault == Some(PublishFault::AfterRename) {
                return Err(io());
            }
        }
        if let Some(parent) = &h.parent {
            sync_dir(parent).map_err(map_io)?;
        }
        sync_dir(&h.library).map_err(map_io)?;
        self.check_handles(&h)?;
        #[cfg(test)]
        if options.fault == Some(PublishFault::AfterParentSync) {
            return Err(io());
        }
        if self.location(&h, Some(&intent))? {
            return Err(target_conflict());
        }
        require_bytes(&h.journal, INTENT, &intent_bytes)?;
        let checkpoint = self.checkpoint(&intent, &intent_bytes);
        let checkpoint_bytes = encode(&checkpoint)?;
        #[cfg(test)]
        if options.fault == Some(PublishFault::BeforeCheckpoint) {
            return Err(io());
        }
        if self.operation.state == ImportOperationState::FsVerified {
            require_bytes(&h.journal, VERIFIED, &checkpoint_bytes)?;
        } else {
            immutable(&h.journal, VERIFIED, &checkpoint_bytes, &mut options)?;
        }
        #[cfg(test)]
        if let Some(hook) = options.after_checkpoint.take() {
            hook();
        }
        let evidence = Evidence {
            intent,
            intent_bytes,
            checkpoint,
            checkpoint_bytes,
        };
        self.verify_final(&evidence)?;
        #[cfg(test)]
        if options.fault == Some(PublishFault::BeforeDb) {
            return Err(io());
        }
        Ok(evidence)
    }
    fn checkpoint(&self, intent: &PublishIntent, intent_bytes: &[u8]) -> FsVerified {
        FsVerified {
            schema_version: 1,
            checkpoint_version: 1,
            operation_id: self.operation.id.clone(),
            previous: Reference {
                path: relative(&self.operation.id, INTENT),
                sha256: hash(intent_bytes),
            },
            switching: intent.previous.clone(),
            library: intent.library.clone(),
            folder: intent.folder.clone(),
            target_identity: intent.candidate_identity.clone(),
            manifest: self.candidate.clone(),
            last_completed_state: CompletedState::FsVerified,
        }
    }

    fn verify_final(&self, e: &Evidence) -> Result<(), AppError> {
        let h = self.handles()?;
        self.historical(&h)?;
        require_bytes(&h.journal, INTENT, &e.intent_bytes)?;
        require_bytes(&h.journal, VERIFIED, &e.checkpoint_bytes)?;
        if self.location(&h, Some(&e.intent))? {
            return Err(target_conflict());
        }
        self.check_handles(&h)
    }
}

fn recovery(switching: &Value, e: &Evidence) -> Value {
    let mut value = switching.clone();
    value["lastCompletedState"] = "fs_verified".into();
    value["publishIntentVersion"] = 1.into();
    value["publishIntentPath"] = e.checkpoint.previous.path.clone().into();
    value["publishIntentSha256"] = hash(&e.intent_bytes).into();
    value["fsVerifiedCheckpointVersion"] = 1.into();
    value["fsVerifiedCheckpointPath"] = relative(&e.intent.operation_id, VERIFIED).into();
    value["fsVerifiedCheckpointSha256"] = hash(&e.checkpoint_bytes).into();
    value["targetIdentity"] = e.intent.candidate_identity.clone().into();
    value
}
fn descend(root: &Dir, names: &[&str]) -> Result<Dir, AppError> {
    let mut dir = root.try_clone().map_err(|_| io())?;
    for name in names {
        dir = open_or_create_dir(&dir, name, false).map_err(map_io)?;
    }
    Ok(dir)
}

fn verify_no_staged_payload(parent: &Dir) -> Result<(), AppError> {
    // A new import moved its whole payload at FS_VERIFIED. Any remaining entry
    // at the old candidate UUID is unexpected and must stay available for inspection.
    if parent.entries().map_err(|_| io())?.next().is_some() {
        return Err(target_conflict());
    }
    Ok(())
}
fn directory_identity(dir: &Dir) -> Result<String, AppError> {
    Ok(cap_identity(&dir.dir_metadata().map_err(|_| io())?))
}
fn entry_identity(dir: &Dir, name: &str) -> Result<Option<String>, AppError> {
    match dir.symlink_metadata(name) {
        Ok(m) => {
            if is_cap_link_like(&m) || !m.is_dir() {
                return Err(target_conflict());
            }
            Ok(Some(cap_identity(&m)))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(io()),
    }
}
fn require_bytes(dir: &Dir, name: &str, expected: &[u8]) -> Result<(), AppError> {
    let actual = read_immutable_file(dir, name, LIMIT)
        .map_err(map_io)?
        .ok_or_else(invalid)?;
    if actual != expected {
        return Err(invalid());
    }
    let before = dir.symlink_metadata(name).map_err(|_| invalid())?;
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &options).map_err(|_| invalid())?;
    let opened = file.metadata().map_err(|_| io())?;
    if !opened.is_file() || !super::security::same_cap_identity(&before, &opened) {
        return Err(invalid());
    }
    file.sync_all().map_err(|_| io())?;
    sync_dir(dir).map_err(map_io)?;
    if read_immutable_file(dir, name, LIMIT)
        .map_err(map_io)?
        .as_deref()
        != Some(expected)
    {
        return Err(invalid());
    }
    Ok(())
}
fn immutable(
    dir: &Dir,
    name: &str,
    bytes: &[u8],
    options: &mut PublishOptions,
) -> Result<(), AppError> {
    #[cfg(not(test))]
    let _ = options;
    let fault = ImmutablePublishFault::None;
    #[cfg(test)]
    let fault = options
        .immutable_fault
        .filter(|(file, _)| *file == name)
        .map(|(_, f)| f)
        .unwrap_or(fault);
    #[cfg(test)]
    let hook = if options
        .before_immutable
        .as_ref()
        .is_some_and(|(file, _)| *file == name)
    {
        options.before_immutable.take().map(|(_, hook)| hook)
    } else {
        None
    };
    let actual = publish_immutable_file(dir, name, ".publish-", bytes, LIMIT, fault, || {
        #[cfg(test)]
        if let Some(hook) = hook {
            hook();
        }
        Ok(())
    })
    .map_err(map_io)?;
    if actual.bytes != bytes {
        return Err(invalid());
    }
    require_bytes(dir, name, bytes)
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, AppError> {
    let bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    Ok(bytes)
}
fn relative(id: &str, name: &str) -> String {
    format!("skill_hub/journals/{id}/{name}")
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
#[derive(Clone, Copy)]
enum RenameFault {
    None,
    #[cfg(test)]
    Exdev,
    #[cfg(test)]
    Unsupported,
}
fn options_fault(options: &PublishOptions) -> RenameFault {
    #[cfg(not(test))]
    let _ = options;
    #[cfg(test)]
    match options.fault {
        Some(PublishFault::Exdev) => return RenameFault::Exdev,
        Some(PublishFault::Unsupported) => return RenameFault::Unsupported,
        _ => {}
    }
    RenameFault::None
}
enum RenameError {
    Contended,
    Unsupported,
    Io,
}
#[cfg(any(target_os = "macos", windows))]
fn exclusive_rename(
    _parent: &Dir,
    folder: &str,
    _identity: &str,
    _candidate: &Dir,
    library: &Dir,
    fault: RenameFault,
) -> Result<(), RenameError> {
    #[cfg(test)]
    match fault {
        RenameFault::Exdev | RenameFault::Unsupported => return Err(RenameError::Unsupported),
        RenameFault::None => {}
    }
    #[cfg(not(test))]
    let _ = fault;

    let name = OsStr::new(folder);
    #[cfg(target_os = "macos")]
    let result = rename_directory_noreplace(_parent, name, _identity, library, name);
    #[cfg(windows)]
    let result = rename_open_directory_noreplace(_candidate, library, name);
    result.map_err(classify_rename_error)
}

#[cfg(any(target_os = "macos", windows))]
fn classify_rename_error(error: std::io::Error) -> RenameError {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::AlreadyExists | ErrorKind::NotFound | ErrorKind::InvalidData => {
            RenameError::Contended
        }
        ErrorKind::CrossesDevices | ErrorKind::Unsupported | ErrorKind::InvalidInput => {
            RenameError::Unsupported
        }
        _ => RenameError::Io,
    }
}

fn rename_app_error(error: RenameError) -> AppError {
    match error {
        RenameError::Contended => target_conflict(),
        RenameError::Unsupported => unsupported(),
        RenameError::Io => io(),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn exclusive_rename(
    _: &Dir,
    _: &str,
    _: &str,
    _: &Dir,
    _: &Dir,
    _: RenameFault,
) -> Result<(), RenameError> {
    Err(RenameError::Unsupported)
}
fn invalid() -> AppError {
    AppError::skill_hub("IMPORT_PUBLISH_INVALID", "发布证据或校验链无效")
}
fn awaiting_move() -> AppError {
    AppError::skill_hub(
        "IMPORT_AWAITING_MOVE",
        "导入尚未移动到中央库，需要确认后继续",
    )
}
fn io() -> AppError {
    AppError::skill_hub("IMPORT_PUBLISH_IO", "无法安全持久化中央发布")
}
fn stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "中央库或来源事实已变化")
}
fn library_access_error(error: AppError) -> AppError {
    match error.code() {
        "ENTRY_MISSING" | "PERMISSION_DENIED" => AppError::skill_hub(
            "IMPORT_LIBRARY_UNAVAILABLE",
            "暂时无法访问中央 Skill 库，请恢复目录连接或权限后重试",
        ),
        _ => stale(),
    }
}
fn conflict() -> AppError {
    AppError::skill_hub("IMPORT_STATE_CONFLICT", "导入状态不允许中央发布")
}
fn target_conflict() -> AppError {
    AppError::skill_hub("IMPORT_TARGET_CONFLICT", "发布目录身份或占用状态冲突")
}
fn unsupported() -> AppError {
    AppError::skill_hub(
        "IMPORT_PUBLISH_UNSUPPORTED",
        "当前平台或文件系统不支持同卷独占发布",
    )
}
fn map_io(error: PersistenceError) -> AppError {
    match error {
        PersistenceError::Invalid => invalid(),
        PersistenceError::Io => io(),
    }
}
