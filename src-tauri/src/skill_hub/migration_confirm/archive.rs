use cap_std::fs::Dir;

use super::{
    AppError, CentralBinding, CentralProof, MIGRATION_ROW, MigrationAction, MigrationPreview,
    MigrationRow, PathBuf, SkillHubRepository, Uuid, VerifiedTree, conflict, decode, frozen_files,
    open_child, source_parent, stale, verify_index,
};
use crate::skill_hub::{
    import_persistence::sync_dir,
    import_recovery::{RecoveryOutcome, RecoveryResult},
    security::{cap_identity, open_verified_root, verify_stored_root},
};

#[derive(sqlx::FromRow)]
pub(super) struct ArchiveRow {
    plan_hash: String,
    archive_name: String,
    pub(super) state: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Archive,
    Restore,
}

pub(crate) async fn archive_migration_source(
    repo: &SkillHubRepository,
    id: &str,
) -> Result<(), AppError> {
    move_source(repo, id, Direction::Archive, false, || {})
        .await
        .map(|_| ())
}

#[cfg(test)]
pub(crate) async fn archive_migration_source_with_hook(
    repo: &SkillHubRepository,
    id: &str,
    after_central_recheck: impl FnOnce(),
) -> Result<(), AppError> {
    move_source(repo, id, Direction::Archive, false, after_central_recheck)
        .await
        .map(|_| ())
}

pub(crate) async fn restore_migration_source(
    repo: &SkillHubRepository,
    id: &str,
) -> Result<(), AppError> {
    move_source(repo, id, Direction::Restore, false, || {})
        .await
        .map(|_| ())
}

pub(crate) async fn recover_migration_archives(
    repo: &SkillHubRepository,
) -> Result<Vec<RecoveryResult>, AppError> {
    use sqlx::Row;
    let rows = sqlx::query(
        "SELECT a.migration_id, a.state FROM sh_skill_migration_archives a
         JOIN sh_skill_migrations m ON m.id = a.migration_id
         WHERE m.ended_at IS NULL AND a.state IN ('prepared', 'restoring')
         ORDER BY a.prepared_at, a.migration_id",
    )
    .fetch_all(repo.pool())
    .await?;
    let mut results = Vec::with_capacity(rows.len());
    for row in rows {
        let id = row.try_get::<String, _>("migration_id").ok();
        let result = match (id.as_deref(), row.try_get::<String, _>("state").as_deref()) {
            (Some(id), Ok("prepared")) => {
                move_source(repo, id, Direction::Archive, true, || {}).await
            }
            (Some(id), Ok("restoring")) => {
                move_source(repo, id, Direction::Restore, true, || {}).await
            }
            _ => Err(conflict()),
        };
        let (outcome, reason) = match result {
            Ok(outcome) => (outcome, None),
            Err(error) => {
                let code = error.code();
                let outcome = if matches!(code, "DATABASE_ERROR" | "MIGRATION_IO") {
                    RecoveryOutcome::RetryLater
                } else {
                    RecoveryOutcome::NeedsReview
                };
                (outcome, Some(code))
            }
        };
        results.push(RecoveryResult {
            #[cfg(test)]
            operation_id: id,
            outcome,
            reason,
        });
    }
    Ok(results)
}

async fn move_source(
    repo: &SkillHubRepository,
    id: &str,
    direction: Direction,
    resume_only: bool,
    after_central_recheck: impl FnOnce(),
) -> Result<RecoveryOutcome, AppError> {
    if !Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id) {
        return Err(conflict());
    }
    let archive_name = format!(".promptdock-migrated-{id}");
    if !resume_only {
        persist_direction(repo, id, &archive_name, direction).await?;
    }

    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let row: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_one(&mut *transaction)
        .await?;
    super::require_active(&row)?;
    let plan = decode(&row)?;
    let archive = load_archive(&mut transaction, id)
        .await?
        .ok_or_else(conflict)?;
    check_archive(&archive, &row, &archive_name)?;
    let (in_progress, finished) = match direction {
        Direction::Archive => ("prepared", "archived"),
        Direction::Restore => ("restoring", "restored"),
    };
    if archive.state != in_progress && archive.state != finished {
        return Err(conflict());
    }
    let source = SourceLocation::from_plan(&plan, archive_name)?;
    let desired = direction == Direction::Archive;
    let (entry, already_archived) = source.inspect()?;
    if resume_only
        && direction == Direction::Archive
        && !already_archived
        && archive.state == in_progress
    {
        return Ok(RecoveryOutcome::AwaitingConfirmation);
    }
    if archive.state == finished && already_archived != desired {
        return Err(conflict());
    }

    let proof =
        if direction == Direction::Archive {
            let library_path: String = sqlx::query_scalar(
            "SELECT canonical_path FROM sh_libraries WHERE id = ? AND active = 1 AND identity = ?",
        ).bind(&row.library_id).bind(&plan.import.library_identity)
        .fetch_optional(&mut *transaction).await?.ok_or_else(stale)?;
            let binding = central_binding(id, &row, &plan)?;
            let entry = entry.to_owned();
            let proof = tokio::task::spawn_blocking(move || {
                CentralProof::capture_at(plan, binding, PathBuf::from(library_path), &entry)
            })
            .await
            .map_err(|_| conflict())??;
            if Some(verify_index(&mut transaction, &proof).await?) != row.central_revision_id {
                return Err(stale());
            }
            MoveProof::Central(Box::new(proof))
        } else {
            let files = source.files.clone();
            let dir =
                open_child(&source.parent, &source.parent_identity, entry).map_err(|_| stale())?;
            let proof = tokio::task::spawn_blocking(move || VerifiedTree::capture(&dir, &files))
                .await
                .map_err(|_| conflict())?
                .map_err(|_| stale())?;
            if proof.identity != source.identity {
                return Err(stale());
            }
            MoveProof::Source(proof)
        };

    if let MoveProof::Central(proof) = &proof {
        proof.recheck_target()?;
    }
    after_central_recheck();
    proof.recheck_source(&source, entry)?;
    let (parent, observed) = source.open_layout()?;
    if observed != already_archived {
        return Err(conflict());
    }
    let destination = if desired {
        &source.archive
    } else {
        &source.original
    };
    if already_archived != desired {
        // Keep the writer lock through the syscall. A cancelled async task must
        // not leave a detached worker able to move the directory.
        let handle = parent.try_clone().map_err(|_| io())?.into_std_file();
        rustix::fs::renameat_with(
            &handle,
            entry,
            &handle,
            destination,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|error| {
            if error == rustix::io::Errno::EXIST {
                conflict()
            } else {
                io()
            }
        })?;
    }
    sync_dir(&parent).map_err(|_| io())?;

    // A rename changes the directory stamp. Establish fresh evidence at the
    // destination and preserve both paths if any evidence diverges.
    let (entry, archived) = source.inspect()?;
    if archived != desired {
        return Err(conflict());
    }
    let post_source =
        open_child(&source.parent, &source.parent_identity, entry).map_err(|_| stale())?;
    let files = source.files.clone();
    let moved = tokio::task::spawn_blocking(move || VerifiedTree::capture(&post_source, &files))
        .await
        .map_err(|_| conflict())?
        .map_err(|_| stale())?;
    if moved.identity != source.identity {
        return Err(stale());
    }
    if archive.state != finished {
        let changed = sqlx::query(
            "UPDATE sh_skill_migration_archives SET state = ?, updated_at = MAX(updated_at, ?)
             WHERE migration_id = ? AND state = ?",
        )
        .bind(finished)
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(id)
        .bind(in_progress)
        .execute(&mut *transaction)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
    }
    let current = load_archive(&mut transaction, id)
        .await?
        .ok_or_else(conflict)?;
    check_archive(&current, &row, &source.archive)?;
    if current.state != finished {
        return Err(conflict());
    }
    let entry = entry.to_owned();
    tokio::task::spawn_blocking(move || {
        if let MoveProof::Central(proof) = proof {
            proof.recheck_target()?;
        }
        let fresh =
            open_child(&source.parent, &source.parent_identity, &entry).map_err(|_| stale())?;
        moved.recheck(&fresh, &source.files).map_err(|_| stale())?;
        if source.open_layout()?.1 != desired {
            return Err(conflict());
        }
        Ok::<_, AppError>(())
    })
    .await
    .map_err(|_| conflict())??;
    transaction.commit().await?;
    Ok(RecoveryOutcome::Completed)
}

async fn persist_direction(
    repo: &SkillHubRepository,
    id: &str,
    name: &str,
    direction: Direction,
) -> Result<(), AppError> {
    let mut tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let row: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(conflict)?;
    super::require_active(&row)?;
    decode(&row)?;
    if row.state != "central_verified" {
        return Err(conflict());
    }
    let now = chrono::Utc::now().timestamp_millis();
    match (load_archive(&mut tx, id).await?, direction) {
        (None, Direction::Archive) => {
            let inserted = sqlx::query(
                "INSERT INTO sh_skill_migration_archives
                 (migration_id, plan_hash, archive_name, state, prepared_at, updated_at)
                 VALUES (?, ?, ?, 'prepared', ?, ?)",
            )
            .bind(id)
            .bind(&row.plan_hash)
            .bind(name)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            if inserted.rows_affected() != 1 {
                return Err(conflict());
            }
        }
        (None, Direction::Restore) => return Err(conflict()),
        (Some(archive), direction) => {
            check_archive(&archive, &row, name)?;
            match (direction, archive.state.as_str()) {
                (Direction::Archive, "prepared" | "archived")
                | (Direction::Restore, "restoring" | "restored") => {}
                (Direction::Restore, "prepared" | "archived") => {
                    let updated = sqlx::query(
                        "UPDATE sh_skill_migration_archives
                         SET state = 'restoring', updated_at = MAX(updated_at, ?)
                         WHERE migration_id = ? AND state = ?",
                    )
                    .bind(now)
                    .bind(id)
                    .bind(&archive.state)
                    .execute(&mut *tx)
                    .await?;
                    if updated.rows_affected() != 1 {
                        return Err(conflict());
                    }
                }
                _ => return Err(conflict()),
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn load_archive(
    conn: &mut sqlx::SqliteConnection,
    id: &str,
) -> Result<Option<ArchiveRow>, AppError> {
    Ok(sqlx::query_as("SELECT plan_hash, archive_name, state FROM sh_skill_migration_archives WHERE migration_id = ?")
        .bind(id).fetch_optional(conn).await?)
}

pub(super) fn check_archive(
    archive: &ArchiveRow,
    row: &MigrationRow,
    name: &str,
) -> Result<(), AppError> {
    if row.state != "central_verified"
        || archive.plan_hash != row.plan_hash
        || archive.archive_name != name
    {
        return Err(conflict());
    }
    Ok(())
}

fn central_binding(
    id: &str,
    row: &MigrationRow,
    plan: &MigrationPreview,
) -> Result<CentralBinding, AppError> {
    let new = plan.action == MigrationAction::PublishNew;
    let folder = if new {
        plan.import.target.proposed_folder.clone()
    } else {
        plan.import
            .target
            .existing_folder
            .clone()
            .ok_or_else(conflict)?
    };
    Ok(CentralBinding {
        folder,
        skill_id: row.central_skill_id.clone().ok_or_else(conflict)?,
        identity: row.central_identity.clone().ok_or_else(conflict)?,
        import_id: new.then(|| id.to_owned()),
    })
}

struct SourceLocation {
    parent: PathBuf,
    parent_identity: String,
    original: String,
    archive: String,
    identity: String,
    files: Vec<crate::skill_hub::import_backup::FrozenSkillFile>,
}

impl SourceLocation {
    fn from_plan(plan: &MigrationPreview, archive: String) -> Result<Self, AppError> {
        let (parent, parent_identity) = source_parent(plan)?;
        Ok(Self {
            parent: parent.to_owned(),
            parent_identity: parent_identity.to_owned(),
            original: plan.import.source.folder.clone(),
            archive,
            identity: plan.import.source.identity.clone(),
            files: frozen_files(&plan.import.source.files),
        })
    }

    fn open_layout(&self) -> Result<(Dir, bool), AppError> {
        if verify_stored_root(&self.parent, &self.parent_identity)? != self.parent {
            return Err(stale());
        }
        let parent = open_verified_root(&self.parent, &self.parent_identity)?;
        let entry = |name: &str| match parent.symlink_metadata(name) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                Ok(Some(cap_identity(&metadata)))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(conflict()),
        };
        let archived = match (entry(&self.original)?, entry(&self.archive)?) {
            (Some(identity), None) if identity == self.identity => false,
            (None, Some(identity)) if identity == self.identity => true,
            _ => return Err(conflict()),
        };
        Ok((parent, archived))
    }

    fn inspect(&self) -> Result<(&str, bool), AppError> {
        let (_, archived) = self.open_layout()?;
        Ok((
            if archived {
                &self.archive
            } else {
                &self.original
            },
            archived,
        ))
    }
}

enum MoveProof {
    Central(Box<CentralProof>),
    Source(VerifiedTree),
}

impl MoveProof {
    fn recheck_source(&self, source: &SourceLocation, entry: &str) -> Result<(), AppError> {
        let proof = match self {
            Self::Central(proof) => &proof.source,
            Self::Source(proof) => proof,
        };
        let fresh =
            open_child(&source.parent, &source.parent_identity, entry).map_err(|_| stale())?;
        proof.recheck(&fresh, &source.files).map_err(|_| stale())
    }
}

fn io() -> AppError {
    AppError::skill_hub("MIGRATION_IO", "无法安全移动迁移来源目录")
}
