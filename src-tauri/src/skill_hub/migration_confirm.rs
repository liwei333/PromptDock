use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportClassification, ImportOperation, ImportOperationState, NewImportOperation, SkillFile,
        StableSnapshot,
    },
    import_confirm::advance_import,
    import_preflight::plan_hash_is_valid,
    import_prepare::new_import_operation,
    import_publish::finalize_published_import,
    migration_preview::{
        MigrationAction, MigrationPreview, VerifiedTree, compute_migration_hash, dir_identity,
        frozen_files, open_child,
    },
    repositories::{SkillHubRepository, indexed_skill_id, read_import_operation},
    services::{SkillHubService, read_published_skill},
};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerifiedMigrationTarget {
    pub(crate) skill_id: String,
    pub(crate) revision_id: String,
    pub(crate) target_identity: String,
}

#[derive(sqlx::FromRow)]
struct MigrationRow {
    plan_hash: String,
    source_identity: String,
    library_id: String,
    plan_json: String,
    state: String,
    ownership_confirmed: bool,
    approved_at: i64,
    ended_at: Option<i64>,
    central_skill_id: Option<String>,
    central_revision_id: Option<String>,
    central_identity: Option<String>,
}

const MIGRATION_ROW: &str =
    "SELECT plan_hash, source_identity, library_id, plan_json, state, ownership_confirmed, approved_at, ended_at,
            central_skill_id, central_revision_id, central_identity
     FROM sh_skill_migrations WHERE id = ?";

pub(crate) async fn confirm_central_migration(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
    source_path: &str,
    approved_hash: &str,
    ownership_confirmed: bool,
) -> Result<VerifiedMigrationTarget, AppError> {
    if !ownership_confirmed {
        return Err(AppError::skill_hub(
            "APPROVAL_REQUIRED",
            "请先确认来源目录的管理权",
        ));
    }
    if !Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id)
        || approved_hash.len() != 64
        || !approved_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(conflict());
    }
    let row = match sqlx::query_as::<_, MigrationRow>(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(repository.pool())
        .await?
    {
        Some(row) => row,
        None => {
            let plan = service
                .preview_local_migration(source_path.to_owned(), control)
                .await?;
            if plan.migration_hash != approved_hash {
                return Err(stale());
            }
            validate_plan(&plan)?;
            let now = chrono::Utc::now().timestamp_millis();
            let plan_json = serde_json::to_string(&plan)?;
            sqlx::query(
                "INSERT INTO sh_skill_migrations
                    (id, plan_hash, source_identity, library_id, plan_json, state, ownership_confirmed, approved_at)
                 SELECT ?, ?, ?, l.id, ?, 'approved', 1, ? FROM sh_libraries l
                 WHERE l.id = ? AND l.identity = ? AND l.active = 1 ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(approved_hash)
            .bind(&plan.import.source.identity)
            .bind(&plan_json)
            .bind(now)
            .bind(&plan.import.library_id)
            .bind(&plan.import.library_identity)
            .execute(repository.pool())
            .await?;
            let persisted: MigrationRow = sqlx::query_as(MIGRATION_ROW)
                .bind(id)
                .fetch_optional(repository.pool())
                .await?
                .ok_or_else(conflict)?;
            if persisted.plan_json != plan_json {
                return Err(conflict());
            }
            persisted
        }
    };
    require_active(&row)?;
    let plan = decode(&row)?;
    if plan.migration_hash != approved_hash || plan.import.source.display_path != source_path {
        return Err(conflict());
    }
    let evidence = match plan.action {
        MigrationAction::PublishNew => {
            let request = import_request(&plan, id)?;
            let operation = match repository.get_import_operation(id).await? {
                Some(operation) => {
                    check_child(&request, &operation)?;
                    operation
                }
                None if row.state == "approved" => {
                    revalidate_preview(service, control, &plan).await?;
                    let created = repository
                        .create_migration_import_operation(request.clone(), &plan.migration_hash)
                        .await?
                        .operation;
                    check_child(&request, &created)?;
                    created
                }
                None => return Err(conflict()),
            };
            verify_source(&plan).await?;
            let completed = advance_import(service, repository, control, operation).await?;
            check_child(&request, &completed)?;
            // Read back cleanup and ownership evidence even on a terminal retry.
            let completed = finalize_published_import(service, repository, control, id).await?;
            check_child(&request, &completed)?;
            let identity = completed.recovery_metadata["targetIdentity"]
                .as_str()
                .ok_or_else(conflict)?
                .to_owned();
            CentralBinding {
                folder: plan.import.target.proposed_folder.clone(),
                skill_id: indexed_skill_id(
                    &plan.import.library_id,
                    &plan.import.target.proposed_folder,
                ),
                identity,
                import_id: Some(completed.id),
            }
        }
        MigrationAction::ReuseExisting => {
            revalidate_preview(service, control, &plan).await?;
            CentralBinding {
                folder: plan
                    .import
                    .target
                    .existing_folder
                    .clone()
                    .ok_or_else(conflict)?,
                skill_id: plan
                    .import
                    .target
                    .existing_skill_id
                    .clone()
                    .ok_or_else(conflict)?,
                identity: plan.target_identity.clone().ok_or_else(conflict)?,
                import_id: None,
            }
        }
        MigrationAction::Blocked => return Err(conflict()),
    };
    record_verified_target(service, repository, id, row, plan, evidence).await
}

fn decode(row: &MigrationRow) -> Result<MigrationPreview, AppError> {
    let plan: MigrationPreview = serde_json::from_str(&row.plan_json).map_err(|_| conflict())?;
    validate_plan(&plan)?;
    if !row.ownership_confirmed
        || plan.migration_hash != row.plan_hash
        || plan.import.library_id != row.library_id
        || plan.import.source.identity != row.source_identity
        || serde_json::to_string(&plan)? != row.plan_json
    {
        return Err(conflict());
    }
    Ok(plan)
}

fn validate_plan(plan: &MigrationPreview) -> Result<(), AppError> {
    let (parent, parent_identity) = source_parent(plan)?;
    let source = &plan.import.source;
    let action_valid = match plan.action {
        MigrationAction::PublishNew => {
            plan.import.classification == ImportClassification::New
                && plan.target_identity.is_none()
                && plan.import.target.proposed_folder == source.folder
        }
        MigrationAction::ReuseExisting => {
            plan.import.classification == ImportClassification::DuplicateContent
                && plan
                    .target_identity
                    .as_ref()
                    .is_some_and(|identity| identity != &source.identity)
                && plan
                    .import
                    .target
                    .existing_folder
                    .as_deref()
                    .is_some_and(is_folder)
                && plan.import.target.existing_skill_id.is_some()
                && plan.import.target.existing_manifest_hash.as_ref() == Some(&source.manifest_hash)
        }
        MigrationAction::Blocked => false,
    };
    if !action_valid
        || !plan.requires_ownership_confirmation
        || plan.block_reason.is_some()
        || !is_folder(&source.folder)
        || !parent.is_absolute()
        || parent_identity.is_empty()
        || parent.join(&source.folder) != Path::new(&source.canonical_path)
        || !plan_hash_is_valid(&plan.import)
        || compute_migration_hash(plan)? != plan.migration_hash
    {
        return Err(conflict());
    }
    Ok(())
}

fn is_folder(folder: &str) -> bool {
    Path::new(folder)
        .file_name()
        .is_some_and(|name| name == folder)
}

fn source_parent(plan: &MigrationPreview) -> Result<(&Path, &str), AppError> {
    Ok((
        plan.source_parent_path.as_deref().ok_or_else(conflict)?,
        plan.source_parent_identity
            .as_deref()
            .ok_or_else(conflict)?,
    ))
}

async fn revalidate_preview(
    service: &SkillHubService,
    control: &Path,
    approved: &MigrationPreview,
) -> Result<(), AppError> {
    let fresh = service
        .preview_local_migration(approved.import.source.display_path.clone(), control)
        .await?;
    if &fresh != approved {
        return Err(stale());
    }
    Ok(())
}

fn import_request(plan: &MigrationPreview, id: &str) -> Result<NewImportOperation, AppError> {
    let key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            "local-skill-migration-import-v1",
            id,
            &plan.migration_hash,
        ))?)
    );
    let mut request = new_import_operation(plan.import.clone(), &key)?;
    request.id = id.to_owned();
    Ok(request)
}

fn check_child(request: &NewImportOperation, operation: &ImportOperation) -> Result<(), AppError> {
    if request.id != operation.id
        || request.idempotency_key != operation.idempotency_key
        || request.binding != operation.binding
    {
        return Err(conflict());
    }
    Ok(())
}

async fn verify_source(plan: &MigrationPreview) -> Result<(), AppError> {
    let (parent, parent_identity) = source_parent(plan)?;
    let parent = parent.to_owned();
    let parent_identity = parent_identity.to_owned();
    let source = plan.import.source.clone();
    tokio::task::spawn_blocking(move || {
        let directory =
            open_child(&parent, &parent_identity, &source.folder).map_err(|_| stale())?;
        let files = frozen_files(&source.files);
        let proof = VerifiedTree::capture(&directory, &files).map_err(|_| stale())?;
        if proof.identity != source.identity {
            return Err(stale());
        }
        let fresh = open_child(&parent, &parent_identity, &source.folder).map_err(|_| stale())?;
        proof.recheck(&fresh, &files).map_err(|_| stale())
    })
    .await
    .map_err(|_| conflict())?
}

struct CentralBinding {
    folder: String,
    skill_id: String,
    identity: String,
    import_id: Option<String>,
}

struct CentralProof {
    plan: MigrationPreview,
    binding: CentralBinding,
    library_path: PathBuf,
    snapshot: StableSnapshot,
    source: VerifiedTree,
    target: VerifiedTree,
}

impl CentralProof {
    fn capture(
        plan: MigrationPreview,
        binding: CentralBinding,
        library_path: PathBuf,
    ) -> Result<Self, AppError> {
        let source_entry = plan.import.source.folder.clone();
        Self::capture_at(plan, binding, library_path, &source_entry)
    }

    fn capture_at(
        plan: MigrationPreview,
        binding: CentralBinding,
        library_path: PathBuf,
        source_entry: &str,
    ) -> Result<Self, AppError> {
        let (parent, parent_identity) = source_parent(&plan)?;
        let source_dir = open_child(parent, parent_identity, source_entry).map_err(|_| stale())?;
        let target_dir = open_child(
            &library_path,
            &plan.import.library_identity,
            &binding.folder,
        )
        .map_err(|_| stale())?;
        let files = frozen_files(&plan.import.source.files);
        let source = VerifiedTree::capture(&source_dir, &files).map_err(|_| stale())?;
        let target = VerifiedTree::capture(&target_dir, &files).map_err(|_| stale())?;
        if source.identity != plan.import.source.identity
            || target.identity != binding.identity
            || source.identity == target.identity
        {
            return Err(stale());
        }
        let snapshot = read_published_skill(&target_dir, &binding.folder)?;
        if snapshot.manifest_hash != plan.import.source.manifest_hash
            || snapshot.files != plan.import.source.files
        {
            return Err(stale());
        }
        let proof = Self {
            plan,
            binding,
            library_path,
            snapshot,
            source,
            target,
        };
        proof.recheck_at(source_entry)?;
        Ok(proof)
    }

    fn recheck(&self) -> Result<(), AppError> {
        self.recheck_at(&self.plan.import.source.folder)
    }

    fn recheck_target(&self) -> Result<(), AppError> {
        let open = || {
            open_child(
                &self.library_path,
                &self.plan.import.library_identity,
                &self.binding.folder,
            )
            .map_err(|_| stale())
        };
        let files = frozen_files(&self.plan.import.source.files);
        self.target.recheck(&open()?, &files).map_err(|_| stale())?;
        if dir_identity(&open()?).map_err(|_| stale())? != self.target.identity {
            return Err(stale());
        }
        Ok(())
    }

    fn recheck_at(&self, folder: &str) -> Result<(), AppError> {
        let (parent, parent_identity) = source_parent(&self.plan)?;
        let files = frozen_files(&self.plan.import.source.files);
        let source = open_child(parent, parent_identity, folder).map_err(|_| stale())?;
        self.source.recheck(&source, &files).map_err(|_| stale())?;
        let target = open_child(
            &self.library_path,
            &self.plan.import.library_identity,
            &self.binding.folder,
        )
        .map_err(|_| stale())?;
        self.target.recheck(&target, &files).map_err(|_| stale())?;
        let source = open_child(parent, parent_identity, folder).map_err(|_| stale())?;
        let target = open_child(
            &self.library_path,
            &self.plan.import.library_identity,
            &self.binding.folder,
        )
        .map_err(|_| stale())?;
        if dir_identity(&source).map_err(|_| stale())? != self.source.identity
            || dir_identity(&target).map_err(|_| stale())? != self.target.identity
        {
            return Err(stale());
        }
        Ok(())
    }
}

async fn record_verified_target(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    id: &str,
    approved: MigrationRow,
    plan: MigrationPreview,
    binding: CentralBinding,
) -> Result<VerifiedMigrationTarget, AppError> {
    let library = service.get_library().await?.ok_or_else(stale)?;
    if library.id != plan.import.library_id || library.identity != plan.import.library_identity {
        return Err(stale());
    }
    let proof = tokio::task::spawn_blocking(move || {
        CentralProof::capture(plan, binding, PathBuf::from(library.canonical_path))
    })
    .await
    .map_err(|_| conflict())??;
    let mut transaction = repository.pool().begin_with("BEGIN IMMEDIATE").await?;
    let current: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
    require_active(&current)?;
    if current.plan_json != approved.plan_json || decode(&current)? != proof.plan {
        return Err(conflict());
    }
    let revision_id = verify_index(&mut transaction, &proof).await?;
    let result = VerifiedMigrationTarget {
        skill_id: proof.binding.skill_id.clone(),
        revision_id,
        target_identity: proof.binding.identity.clone(),
    };
    if current.state == "central_verified" {
        if current.central_skill_id.as_ref() != Some(&result.skill_id)
            || current.central_revision_id.as_ref() != Some(&result.revision_id)
            || current.central_identity.as_ref() != Some(&result.target_identity)
        {
            return Err(conflict());
        }
    } else {
        let now = chrono::Utc::now()
            .timestamp_millis()
            .max(current.approved_at);
        let changed = sqlx::query(
            "UPDATE sh_skill_migrations SET state = 'central_verified',
             central_skill_id = ?, central_revision_id = ?, central_identity = ?, central_verified_at = ?
             WHERE id = ? AND state = 'approved'",
        )
        .bind(&result.skill_id).bind(&result.revision_id).bind(&result.target_identity)
        .bind(now).bind(id)
        .execute(&mut *transaction).await?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
    }
    tokio::task::spawn_blocking(move || proof.recheck())
        .await
        .map_err(|_| conflict())??;
    transaction.commit().await?;
    Ok(result)
}

async fn verify_index(
    connection: &mut SqliteConnection,
    proof: &CentralProof,
) -> Result<String, AppError> {
    let plan = &proof.plan.import;
    let binding = &proof.binding;
    let snapshot = &proof.snapshot;
    let metadata = snapshot.frontmatter.metadata.to_string();
    let revision: String = sqlx::query_scalar(
        "SELECT r.id FROM sh_skills s JOIN sh_libraries l ON l.id = s.library_id
         JOIN sh_skill_revisions r ON r.id = s.current_revision_id AND r.skill_id = s.id
         WHERE s.id = ? AND s.folder = ? AND s.status = 'valid'
           AND l.id = ? AND l.identity = ? AND l.canonical_path = ? AND l.active = 1
           AND s.name = ? AND s.description = ? AND s.metadata_json = ?
           AND r.manifest_hash = ? AND r.manifest_json = ? AND r.frontmatter_json = ?
           AND NOT EXISTS (SELECT 1 FROM sh_skill_restore_operations o WHERE o.skill_id = s.id AND o.state = 'prepared')",
    )
    .bind(&binding.skill_id).bind(&binding.folder)
    .bind(&plan.library_id).bind(&plan.library_identity).bind(proof.library_path.to_str().ok_or_else(conflict)?)
    .bind(&snapshot.frontmatter.name).bind(&snapshot.frontmatter.description).bind(&metadata)
    .bind(&snapshot.manifest_hash).bind(&snapshot.manifest_json).bind(&metadata)
    .fetch_optional(&mut *connection).await?.ok_or_else(stale)?;
    let files: Vec<SkillFile> = sqlx::query_as(
        "SELECT relative_path, sha256, size_bytes, executable, kind, previewable
         FROM sh_skill_files WHERE revision_id = ? ORDER BY relative_path",
    )
    .bind(&revision)
    .fetch_all(&mut *connection)
    .await?;
    if files != snapshot.files {
        return Err(stale());
    }
    if let Some(id) = &binding.import_id {
        let child = read_import_operation(&mut *connection, id)
            .await?
            .ok_or_else(conflict)?;
        check_child(&import_request(&proof.plan, id)?, &child)?;
        if child.state != ImportOperationState::CleanupDone
            || child.recovery_metadata["targetIdentity"].as_str() != Some(binding.identity.as_str())
        {
            return Err(stale());
        }
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sh_import_operation_events
             WHERE operation_id = ? AND from_state = 'db_committed' AND to_state = 'cleanup_done'
               AND code = 'IMPORT_CLEANUP_DONE' AND occurred_at = ?",
        )
        .bind(id)
        .bind(child.updated_at)
        .fetch_one(connection)
        .await?;
        if events != 1 {
            return Err(stale());
        }
    }
    Ok(revision)
}

fn conflict() -> AppError {
    AppError::skill_hub("MIGRATION_CONFLICT", "无法确认原迁移操作及其计划绑定")
}

fn stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "迁移来源或中央库已变化，请重新预览")
}

pub(crate) mod archive;

fn require_active(row: &MigrationRow) -> Result<(), AppError> {
    if row.ended_at.is_some() {
        return Err(AppError::skill_hub(
            "MIGRATION_ENDED",
            "原迁移已结束，请重新预览",
        ));
    }
    Ok(())
}

pub(crate) mod end;

pub(crate) async fn confirm_and_archive(
    service: &SkillHubService,
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
    source_path: &str,
    hash: &str,
    ownership_confirmed: bool,
) -> Result<(), AppError> {
    if !ownership_confirmed {
        return Err(AppError::skill_hub(
            "APPROVAL_REQUIRED",
            "请先确认来源目录的管理权",
        ));
    }
    if let Some(row) = sqlx::query_as::<_, MigrationRow>(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(repo.pool())
        .await?
    {
        require_active(&row)?;
        let plan = decode(&row)?;
        if plan.migration_hash != hash || plan.import.source.display_path != source_path {
            return Err(conflict());
        }
        if row.state == "central_verified" {
            // The first attempt may have moved the source before its final
            // SQLite update. Resume using the archived inode as evidence.
            return archive::archive_migration_source(repo, id).await;
        }
    }
    confirm_central_migration(service, repo, control, id, source_path, hash, true).await?;
    archive::archive_migration_source(repo, id).await
}

pub(crate) async fn resume_migration(
    service: &SkillHubService,
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<(), AppError> {
    let row: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(repo.pool())
        .await?
        .ok_or_else(conflict)?;
    let plan = decode(&row)?;
    // This resumes an existing ownership approval. It cannot create a new one.
    confirm_and_archive(
        service,
        repo,
        control,
        id,
        &plan.import.source.display_path,
        &plan.migration_hash,
        true,
    )
    .await
}
