use std::path::Path;

use super::{
    AppError, ImportOperationState, MIGRATION_ROW, MigrationAction, MigrationRow,
    SkillHubRepository, SkillHubService, Uuid, check_child, conflict, decode, dir_identity,
    import_request, open_child, read_import_operation, source_parent, stale,
};
use crate::skill_hub::{
    domain::ImportOperationTransition, import_publish::unpublished_migration_guard,
    repositories::transition_import_operation_in,
};

pub(crate) async fn end_migration(
    service: &SkillHubService,
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<(), AppError> {
    if !Uuid::parse_str(id).is_ok_and(|value| value.to_string() == id) {
        return Err(conflict());
    }
    let observed: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(repo.pool())
        .await?
        .ok_or_else(conflict)?;
    let plan = decode(&observed)?;
    if observed.ended_at.is_some() {
        return Ok(());
    }
    let child = if plan.action == MigrationAction::PublishNew {
        repo.get_import_operation(id).await?
    } else {
        None
    };
    let guard = if let Some(child) = &child {
        check_child(&import_request(&plan, id)?, child)?;
        match child.recovery_from_state.unwrap_or(child.state) {
            ImportOperationState::Switching => {
                Some(unpublished_migration_guard(service, control, child.clone()).await?)
            }
            ImportOperationState::FsVerified | ImportOperationState::DbCommitted => {
                return Err(recovery_required());
            }
            _ => None,
        }
    } else {
        None
    };

    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let current: MigrationRow = sqlx::query_as(MIGRATION_ROW)
        .bind(id)
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(conflict)?;
    if current.plan_json != observed.plan_json || current.state != observed.state {
        return Err(conflict());
    }
    if current.ended_at.is_some() {
        return Ok(());
    }
    if let Some(archive) = super::archive::load_archive(&mut transaction, id).await? {
        super::archive::check_archive(&archive, &current, &format!(".promptdock-migrated-{id}"))?;
        if !matches!(archive.state.as_str(), "prepared" | "restored") {
            return Err(recovery_required());
        }
    }

    if plan.action == MigrationAction::PublishNew {
        let found = read_import_operation(&mut *transaction, id).await?;
        if found != child {
            return Err(conflict());
        }
        if let Some(child) = child
            && !child.state.is_terminal()
        {
            if let Some(guard) = &guard {
                guard()?;
            }
            transition_import_operation_in(
                &mut transaction,
                id,
                ImportOperationTransition {
                    expected_state: child.state,
                    next_state: ImportOperationState::Cancelled,
                    recovery_metadata: child.recovery_metadata,
                    failure: None,
                },
            )
            .await?;
        }
    }
    let changed = sqlx::query(
        "UPDATE sh_skill_migrations SET ended_at = MAX(approved_at, ?)
         WHERE id = ? AND ended_at IS NULL",
    )
    .bind(chrono::Utc::now().timestamp_millis())
    .bind(id)
    .execute(&mut *transaction)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(conflict());
    }
    if let Some(guard) = &guard {
        guard()?;
    }
    // No source bytes are touched. The original inode must still be reachable;
    // external edits to that directory do not prevent ending the operation.
    let (parent, identity) = source_parent(&plan)?;
    let dir = open_child(parent, identity, &plan.import.source.folder)
        .map_err(|_| recovery_required())?;
    if dir_identity(&dir).map_err(|_| stale())? != plan.import.source.identity {
        return Err(recovery_required());
    }
    transaction.commit().await?;
    Ok(())
}

fn recovery_required() -> AppError {
    AppError::skill_hub(
        "MIGRATION_RECOVERY_REQUIRED",
        "请先完成恢复或核对已经移动的目录",
    )
}
