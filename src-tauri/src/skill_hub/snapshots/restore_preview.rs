use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::domain::errors::AppError;

use super::{
    Artifact, Plan, SNAPSHOT_SUPPORTED, SkillHubRepository, hash, identity, invalid, io,
    open_or_create_dir, open_source_library, snapshot_root, stale, stored_record, verify_artifact,
    verify_frozen_tree,
};

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestorePreview {
    pub(crate) skill_id: String,
    pub(crate) current_revision_id: String,
    pub(crate) target_revision_id: String,
    pub(crate) current_manifest_hash: String,
    pub(crate) target_manifest_hash: String,
    pub(crate) plan_hash: String,
    pub(crate) added: Vec<String>,
    pub(crate) modified: Vec<String>,
    pub(crate) removed: Vec<String>,
}

#[derive(PartialEq, Eq, sqlx::FromRow)]
struct ActiveRevision {
    revision_id: String,
    library_id: String,
    library_identity: String,
    folder: String,
}

pub(crate) async fn preview_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    snapshot_revision: &str,
) -> Result<RestorePreview, AppError> {
    preview_skill_restore_with_hook(repo, control, skill, snapshot_revision, || {}).await
}

pub(crate) async fn preview_skill_restore_with_hook(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    snapshot_revision: &str,
    after_files: impl FnOnce(),
) -> Result<RestorePreview, AppError> {
    let (preview, _) =
        verified_restore_preview(repo, control, skill, snapshot_revision, after_files).await?;
    Ok(preview)
}

pub(super) async fn verified_restore_preview(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    snapshot_revision: &str,
    after_files: impl FnOnce(),
) -> Result<(RestorePreview, PreviewProof), AppError> {
    if !SNAPSHOT_SUPPORTED {
        return Err(AppError::skill_hub(
            "SNAPSHOT_UNSUPPORTED",
            "当前平台尚不支持恢复 Skill 快照",
        ));
    }
    let selected = active_revision(repo, skill).await?;
    if selected.revision_id == snapshot_revision {
        return Err(AppError::skill_hub(
            "RESTORE_ALREADY_CURRENT",
            "该快照已是当前修订",
        ));
    }
    let live = Plan::load(repo, skill, &selected.revision_id, true).await?;
    let historical = Plan::load(repo, skill, snapshot_revision, false).await?;
    if live.row.library_id != historical.row.library_id
        || live.row.library_identity != historical.row.library_identity
        || live.row.folder != historical.row.folder
        || live.row.library_id != selected.library_id
        || live.row.library_identity != selected.library_identity
        || live.row.folder != selected.folder
    {
        return Err(stale());
    }
    let expected = stored_record(repo, snapshot_revision)
        .await?
        .ok_or_else(invalid)?;
    let control = control.to_owned();
    let (preview, proof) = tokio::task::spawn_blocking(move || {
        let (control_id, snapshots) = snapshot_root(&control, false)?;
        let artifact =
            verify_artifact(&snapshots, &historical.revision_id, &historical, control_id)?;
        if artifact.record != expected {
            return Err(invalid());
        }

        let library = open_source_library(&live.row)?;
        let source = open_or_create_dir(&library, &live.row.folder, false).map_err(|_| stale())?;
        let live_identity = identity(&source)?;
        #[cfg(target_os = "macos")]
        let stamps = super::TreeStamps::capture(
            &source,
            live.files.iter().map(|file| file.relative_path.as_str()),
        )
        .map_err(|_| stale())?;
        verify_frozen_tree(&source, &live.files).map_err(|_| stale())?;
        let plan_hash = hash(&serde_json::to_vec(&(
            "skill-restore-v1",
            &live.skill_id,
            &live.row.library_id,
            &live.row.library_identity,
            &live.row.folder,
            &live_identity,
            &live.revision_id,
            &live.row.manifest_hash,
            &expected,
        ))?);
        let current_files = live
            .files
            .iter()
            .map(|file| (file.relative_path.as_str(), file))
            .collect::<BTreeMap<_, _>>();
        let target_files = historical
            .files
            .iter()
            .map(|file| (file.relative_path.as_str(), file))
            .collect::<BTreeMap<_, _>>();
        let mut added = Vec::new();
        let mut modified = Vec::new();
        for (path, target) in &target_files {
            match current_files.get(path) {
                None => added.push((*path).to_owned()),
                Some(current) if current != target => modified.push((*path).to_owned()),
                _ => {}
            }
        }
        let removed = current_files
            .keys()
            .filter(|path| !target_files.contains_key(*path))
            .map(|path| (*path).to_owned())
            .collect();
        let preview = RestorePreview {
            skill_id: live.skill_id,
            current_revision_id: live.revision_id,
            target_revision_id: historical.revision_id,
            current_manifest_hash: live.row.manifest_hash.clone(),
            target_manifest_hash: historical.row.manifest_hash.clone(),
            plan_hash,
            added,
            modified,
            removed,
        };
        Ok::<_, AppError>((
            preview,
            PreviewProof {
                control,
                live_row: live.row,
                historical_row: historical.row,
                live_identity,
                #[cfg(target_os = "macos")]
                live_stamps: stamps,
                artifact,
            },
        ))
    })
    .await
    .map_err(|_| io())??;
    after_files();
    let mut transaction = repo.pool().begin().await?;
    proof.check_rows(&mut transaction, &preview).await?;
    transaction.commit().await?;
    let proof = tokio::task::spawn_blocking(move || {
        proof.recheck()?;
        Ok::<_, AppError>(proof)
    })
    .await
    .map_err(|_| io())??;
    Ok((preview, proof))
}

pub(super) struct PreviewProof {
    control: PathBuf,
    pub(super) live_row: super::RevisionRow,
    pub(super) historical_row: super::RevisionRow,
    pub(super) live_identity: String,
    #[cfg(target_os = "macos")]
    live_stamps: super::TreeStamps,
    pub(super) artifact: Artifact,
}

impl PreviewProof {
    pub(super) async fn check_rows(
        &self,
        connection: &mut sqlx::SqliteConnection,
        preview: &RestorePreview,
    ) -> Result<(), AppError> {
        let checked_live = super::read_revision_row(
            &mut *connection,
            &preview.skill_id,
            &preview.current_revision_id,
            true,
        )
        .await?;
        let checked_target = super::read_revision_row(
            &mut *connection,
            &preview.skill_id,
            &preview.target_revision_id,
            false,
        )
        .await?;
        let checked_record: Option<super::SkillSnapshot> = sqlx::query_as(super::SNAPSHOT_SELECT)
            .bind(&preview.target_revision_id)
            .fetch_optional(&mut *connection)
            .await?;
        if checked_live != self.live_row
            || checked_target != self.historical_row
            || checked_record.as_ref() != Some(&self.artifact.record)
        {
            return Err(stale());
        }
        Ok(())
    }

    pub(super) fn recheck(&self) -> Result<(), AppError> {
        self.artifact.recheck(&self.control)?;
        let library = open_source_library(&self.live_row)?;
        let source =
            open_or_create_dir(&library, &self.live_row.folder, false).map_err(|_| stale())?;
        if identity(&source)? != self.live_identity {
            return Err(stale());
        }
        #[cfg(target_os = "macos")]
        self.live_stamps.recheck(&source).map_err(|_| stale())?;
        let fresh_library = open_source_library(&self.live_row)?;
        let fresh_source = open_or_create_dir(&fresh_library, &self.live_row.folder, false)
            .map_err(|_| stale())?;
        if identity(&fresh_source)? != self.live_identity {
            return Err(stale());
        }
        Ok(())
    }
}

async fn active_revision(
    repo: &SkillHubRepository,
    skill: &str,
) -> Result<ActiveRevision, AppError> {
    sqlx::query_as(
        "SELECT s.current_revision_id AS revision_id, l.id AS library_id,
                l.identity AS library_identity, s.folder
         FROM sh_skills s JOIN sh_libraries l ON s.library_id = l.id
         WHERE s.id = ? AND l.active = 1 AND s.status = 'valid'
           AND s.current_revision_id IS NOT NULL",
    )
    .bind(skill)
    .fetch_optional(repo.pool())
    .await?
    .ok_or_else(stale)
}
