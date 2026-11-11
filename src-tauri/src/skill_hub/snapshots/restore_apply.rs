use std::path::Path;

use cap_std::fs::{Dir, MetadataExt, PermissionsExt};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    Artifact, FileStamp, ImmutablePublishFault, Plan, SNAPSHOT_SELECT, SkillHubRepository,
    SkillSnapshot, TreeStamps, copy_frozen_tree, create_private_dir, create_skill_snapshot,
    identity, invalid, io, open_control_root, open_or_create_dir, open_source_library,
    publish_directory, publish_immutable_file, read_immutable_file,
    restore_preview::{PreviewProof, RestorePreview, verified_restore_preview},
    snapshot_root, stale, sync_dir, verify_artifact, verify_frozen_tree,
};
use crate::domain::errors::AppError;

const INTENT_FILE: &str = "intent.json";
const INTENT_LIMIT: u64 = 16 * 1024;
const CANDIDATE: &str = "candidate";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RestoreIntent {
    version: u32,
    operation_id: String,
    skill_id: String,
    library_id: String,
    library_identity: String,
    folder: String,
    plan_hash: String,
    before: SkillSnapshot,
    target: SkillSnapshot,
    live_identity: String,
    live_mode: u32,
    control_identity: String,
    restores_identity: String,
    operation_identity: String,
    candidate_identity: String,
    created_at: i64,
}

pub(crate) async fn prepare_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    target_revision: &str,
    operation_id: &str,
    approved_hash: &str,
) -> Result<RestoreIntent, AppError> {
    if !Uuid::parse_str(operation_id).is_ok_and(|id| id.to_string() == operation_id) {
        return Err(invalid());
    }
    let (preview, live_proof) =
        verified_restore_preview(repo, control, skill, target_revision, || {}).await?;
    if preview.plan_hash != approved_hash {
        return Err(stale());
    }

    let current_backup =
        create_skill_snapshot(repo, control, skill, &preview.current_revision_id).await?;
    let live = Plan::load(repo, skill, &preview.current_revision_id, true).await?;
    let target = Plan::load(repo, skill, target_revision, false).await?;
    if live.row != live_proof.live_row || target.row != live_proof.historical_row {
        return Err(stale());
    }
    let path = control.to_owned();
    let operation_id = operation_id.to_owned();
    let (preview, live_proof, backup, staged) = tokio::task::spawn_blocking(move || {
        let (control_identity, snapshots) = snapshot_root(&path, false)?;
        let backup = verify_artifact(&snapshots, &live.revision_id, &live, control_identity)?;
        if backup.record != current_backup {
            return Err(invalid());
        }
        live_proof.recheck()?;
        let staged = prepare_directory(
            &path,
            &operation_id,
            &preview,
            &live_proof,
            &backup,
            &target,
        )?;
        Ok::<_, AppError>((preview, live_proof, backup, staged))
    })
    .await
    .map_err(|_| io())??;

    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    live_proof.check_rows(&mut transaction, &preview).await?;
    let checked_backup: Option<SkillSnapshot> = sqlx::query_as(SNAPSHOT_SELECT)
        .bind(&preview.current_revision_id)
        .fetch_optional(&mut *transaction)
        .await?;
    if checked_backup.as_ref() != Some(&backup.record) {
        return Err(stale());
    }
    let intent = &staged.intent;
    let bytes = serde_json::to_string(intent)?;
    let inserted = sqlx::query(
        "INSERT INTO sh_skill_restore_operations
            (id, skill_id, before_revision_id, target_revision_id, plan_hash, intent_json, state, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 'prepared', ?) ON CONFLICT DO NOTHING",
    )
    .bind(&intent.operation_id)
    .bind(&intent.skill_id)
    .bind(&intent.before.revision_id)
    .bind(&intent.target.revision_id)
    .bind(&intent.plan_hash)
    .bind(&bytes)
    .bind(intent.created_at)
    .execute(&mut *transaction)
    .await?;
    if inserted.rows_affected() == 0 {
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT intent_json FROM sh_skill_restore_operations
             WHERE id = ? AND state = 'prepared' AND skill_id = ?
               AND before_revision_id = ? AND target_revision_id = ? AND plan_hash = ?",
        )
        .bind(&intent.operation_id)
        .bind(&intent.skill_id)
        .bind(&intent.before.revision_id)
        .bind(&intent.target.revision_id)
        .bind(&intent.plan_hash)
        .fetch_optional(&mut *transaction)
        .await?;
        if existing.as_ref() != Some(&bytes) {
            return Err(AppError::skill_hub(
                "RESTORE_CONFLICT",
                "此 Skill 已有待处理的恢复操作",
            ));
        }
    }
    let path = control.to_owned();
    let intent = tokio::task::spawn_blocking(move || {
        backup.recheck(&path)?;
        live_proof.recheck()?;
        staged.recheck(&path, &staged.intent.operation_id)?;
        Ok::<_, AppError>(staged.intent)
    })
    .await
    .map_err(|_| io())??;
    transaction.commit().await?;
    Ok(intent)
}

fn prepare_directory(
    control: &Path,
    operation_id: &str,
    preview: &RestorePreview,
    live: &PreviewProof,
    backup: &Artifact,
    target: &Plan,
) -> Result<StagedRestore, AppError> {
    let library_path = Path::new(&live.live_row.canonical_path);
    let control_path = control.canonicalize().map_err(|_| io())?;
    if control_path.starts_with(library_path)
        || library_path.starts_with(control_path.join("skill_hub"))
    {
        return Err(invalid());
    }
    let library = open_source_library(&live.live_row)?;
    let source = open_or_create_dir(&library, &live.live_row.folder, false).map_err(|_| stale())?;
    let source_metadata = source.dir_metadata().map_err(|_| stale())?;
    if identity(&source)? != live.live_identity {
        return Err(stale());
    }

    let (control_identity, restores) = restore_root(control, true)?;
    if restores.dir_metadata().map_err(|_| io())?.dev() != source_metadata.dev()
        || library.dir_metadata().map_err(|_| stale())?.dev() != source_metadata.dev()
    {
        return Err(AppError::skill_hub(
            "RESTORE_CROSS_DEVICE",
            "中央 Skill 库和恢复工作目录必须在同一卷",
        ));
    }
    let restores_identity = identity(&restores)?;
    let live_mode = source_metadata.mode() & 0o777;
    let expected = |operation: &Dir, candidate: &Dir, created_at| {
        Ok::<_, AppError>(RestoreIntent {
            version: 1,
            operation_id: operation_id.to_owned(),
            skill_id: preview.skill_id.clone(),
            library_id: live.live_row.library_id.clone(),
            library_identity: live.live_row.library_identity.clone(),
            folder: live.live_row.folder.clone(),
            plan_hash: preview.plan_hash.clone(),
            before: backup.record.clone(),
            target: live.artifact.record.clone(),
            live_identity: live.live_identity.clone(),
            live_mode,
            control_identity: control_identity.clone(),
            restores_identity: restores_identity.clone(),
            operation_identity: identity(operation)?,
            candidate_identity: identity(candidate)?,
            created_at,
        })
    };
    let published = match restores.symlink_metadata(operation_id) {
        Ok(_) => None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let attempt = format!(".staging-{}", Uuid::new_v4());
            create_private_dir(&restores, &attempt)?;
            let operation =
                open_or_create_dir(&restores, &attempt, false).map_err(|_| invalid())?;
            let candidate = open_or_create_dir(&operation, CANDIDATE, true).map_err(|_| io())?;
            let (_, snapshots) = snapshot_root(control, false)?;
            let snapshot = open_or_create_dir(&snapshots, &target.revision_id, false)
                .map_err(|_| invalid())?;
            let payload = open_or_create_dir(&snapshot, "files", false).map_err(|_| invalid())?;
            if identity(&snapshot)? != live.artifact.record.directory_identity
                || identity(&payload)? != live.artifact.record.payload_identity
            {
                return Err(invalid());
            }
            copy_frozen_tree(&payload, &candidate, &target.files)?;
            candidate
                .set_permissions(".", cap_std::fs::Permissions::from_mode(live_mode))
                .map_err(|_| io())?;
            sync_dir(&candidate).map_err(|_| io())?;
            let intent = expected(
                &operation,
                &candidate,
                chrono::Utc::now().timestamp_millis(),
            )?;
            let bytes = serde_json::to_vec(&intent)?;
            let publication = publish_immutable_file(
                &operation,
                INTENT_FILE,
                ".intent-",
                &bytes,
                INTENT_LIMIT,
                ImmutablePublishFault::None,
                || Ok(()),
            )
            .map_err(|_| io())?;
            if publication.bytes != bytes {
                return Err(invalid());
            }
            let staged = StagedRestore::verify(&operation, &candidate, &target.files, intent)?;
            live.recheck()?;
            staged.recheck(control, &attempt)?;
            let moved = publish_directory(&restores, &attempt, operation_id)?;
            moved.then_some(staged.intent)
        }
        Err(_) => return Err(io()),
    };

    sync_dir(&restores).map_err(|_| io())?;
    let operation = open_or_create_dir(&restores, operation_id, false).map_err(|_| invalid())?;
    let candidate = open_or_create_dir(&operation, CANDIDATE, false).map_err(|_| invalid())?;
    let bytes = read_immutable_file(&operation, INTENT_FILE, INTENT_LIMIT)
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let intent: RestoreIntent = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if intent.created_at < 0
        || published.is_some_and(|published| published != intent)
        || intent != expected(&operation, &candidate, intent.created_at)?
    {
        return Err(invalid());
    }
    let staged = StagedRestore::verify(&operation, &candidate, &target.files, intent)?;
    staged.recheck(control, operation_id)?;
    Ok(staged)
}

struct StagedRestore {
    intent: RestoreIntent,
    tree: TreeStamps,
    marker: FileStamp,
}

impl StagedRestore {
    fn verify(
        operation: &Dir,
        candidate: &Dir,
        files: &[super::FrozenSkillFile],
        intent: RestoreIntent,
    ) -> Result<Self, AppError> {
        let tree = TreeStamps::capture(
            candidate,
            files.iter().map(|file| file.relative_path.as_str()),
        )
        .map_err(|_| invalid())?;
        let marker = operation
            .symlink_metadata(INTENT_FILE)
            .map_err(|_| invalid())?
            .into();
        verify_frozen_tree(candidate, files).map_err(|_| invalid())?;
        let staged = Self {
            intent,
            tree,
            marker,
        };
        staged.recheck_entry(operation, candidate)?;
        Ok(staged)
    }

    fn recheck(&self, control: &Path, entry: &str) -> Result<(), AppError> {
        let (operation, candidate) = self.open_entry(control, entry)?;
        self.recheck_entry(&operation, &candidate)?;
        let (fresh_operation, fresh_candidate) = self.open_entry(control, entry)?;
        self.check_identity(&fresh_operation, &fresh_candidate)
    }

    fn open_entry(&self, control: &Path, entry: &str) -> Result<(Dir, Dir), AppError> {
        let (control_identity, restores) = restore_root(control, false)?;
        if control_identity != self.intent.control_identity
            || identity(&restores)? != self.intent.restores_identity
        {
            return Err(invalid());
        }
        let operation = open_or_create_dir(&restores, entry, false).map_err(|_| invalid())?;
        let candidate = open_or_create_dir(&operation, CANDIDATE, false).map_err(|_| invalid())?;
        Ok((operation, candidate))
    }

    fn check_identity(&self, operation: &Dir, candidate: &Dir) -> Result<(), AppError> {
        let mode = operation.dir_metadata().map_err(|_| invalid())?.mode();
        if mode & 0o777 != 0o700
            || identity(operation)? != self.intent.operation_identity
            || identity(candidate)? != self.intent.candidate_identity
            || candidate.dir_metadata().map_err(|_| invalid())?.mode() & 0o777
                != self.intent.live_mode
            || FileStamp::from(
                operation
                    .symlink_metadata(INTENT_FILE)
                    .map_err(|_| invalid())?,
            ) != self.marker
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn recheck_entry(&self, operation: &Dir, candidate: &Dir) -> Result<(), AppError> {
        let before = FileStamp::from(operation.dir_metadata().map_err(|_| invalid())?);
        self.check_identity(operation, candidate)?;
        let mut entries = operation
            .entries()
            .map_err(|_| invalid())?
            .take(3)
            .map(|entry| Ok(entry.map_err(|_| invalid())?.file_name()))
            .collect::<Result<Vec<_>, AppError>>()?;
        entries.sort();
        if entries != [CANDIDATE, INTENT_FILE] {
            return Err(invalid());
        }
        let bytes = read_immutable_file(operation, INTENT_FILE, INTENT_LIMIT)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        if bytes != serde_json::to_vec(&self.intent)? {
            return Err(invalid());
        }
        self.tree.recheck(candidate).map_err(|_| invalid())?;
        if before != FileStamp::from(operation.dir_metadata().map_err(|_| invalid())?) {
            return Err(invalid());
        }
        Ok(())
    }
}

fn restore_root(control: &Path, create: bool) -> Result<(String, Dir), AppError> {
    let root = open_control_root(control).map_err(|_| invalid())?;
    let hub = open_or_create_dir(&root, "skill_hub", create).map_err(|_| invalid())?;
    let restores = open_or_create_dir(&hub, "restores", create).map_err(|_| invalid())?;
    Ok((identity(&root)?, restores))
}

pub(crate) mod execution;
