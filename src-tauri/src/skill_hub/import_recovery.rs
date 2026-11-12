use std::path::Path;

use crate::domain::errors::AppError;

use super::{
    domain::{ImportOperationFailure, ImportOperationState},
    import_publish::{
        FILESYSTEM_IMPORT_AVAILABLE, PublishOptions, commit_published_import,
        finalize_published_import, publish_import_with_options,
    },
    repositories::SkillHubRepository,
    services::SkillHubService,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryOutcome {
    Completed,
    AwaitingConfirmation,
    NeedsReview,
    RetryLater,
    Unchanged,
}

pub(crate) struct RecoveryResult {
    #[cfg(test)]
    pub(crate) operation_id: Option<String>,
    pub(crate) outcome: RecoveryOutcome,
    pub(crate) reason: Option<&'static str>,
}

pub(crate) async fn recover_interrupted_imports(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
) -> Result<Vec<RecoveryResult>, AppError> {
    if !FILESYSTEM_IMPORT_AVAILABLE {
        return Ok(Vec::new());
    }
    let ids = repository.interrupted_import_ids().await?;
    let mut results = Vec::with_capacity(ids.len());
    for operation_id in ids {
        let (outcome, reason) = match operation_id.as_deref() {
            Some(id) => match recover_one(service, repository, control, id).await {
                Ok(result) => result,
                // One malformed operation must not skip subsequent rows.
                Err(error) => (RecoveryOutcome::RetryLater, Some(error.code())),
            },
            None => (RecoveryOutcome::RetryLater, Some("DATABASE_ERROR")),
        };
        results.push(RecoveryResult {
            #[cfg(test)]
            operation_id,
            outcome,
            reason,
        });
    }
    Ok(results)
}

async fn recover_one(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<(RecoveryOutcome, Option<&'static str>), AppError> {
    let Some(mut operation) = repository.get_import_operation(id).await? else {
        return Ok((RecoveryOutcome::Unchanged, None));
    };
    loop {
        let result = match operation.state {
            ImportOperationState::Switching => {
                publish_import_with_options(
                    service,
                    repository,
                    control,
                    id,
                    PublishOptions::default().resume_only(),
                )
                .await
            }
            ImportOperationState::FsVerified => {
                commit_published_import(service, repository, control, id).await
            }
            ImportOperationState::DbCommitted => {
                finalize_published_import(service, repository, control, id).await
            }
            ImportOperationState::CleanupDone => return Ok((RecoveryOutcome::Completed, None)),
            _ => return Ok((RecoveryOutcome::Unchanged, None)),
        };
        operation = match result {
            Ok(updated) => updated,
            Err(error) => {
                let code = error.code();
                if code == "IMPORT_AWAITING_MOVE" {
                    return Ok((RecoveryOutcome::AwaitingConfirmation, Some(code)));
                }
                if matches!(
                    code,
                    "IMPORT_PUBLISH_INVALID"
                        | "IMPORT_TARGET_CONFLICT"
                        | "IMPORT_INDEX_CONFLICT"
                        | "BASE_STALE"
                        | "PATH_ESCAPE"
                        | "SYMLINK_UNSUPPORTED"
                        | "SKILL_INVALID"
                ) && repository
                    .require_import_recovery_review(
                        &operation,
                        ImportOperationFailure {
                            code: code.into(),
                            safe_summary: "无法验证导入恢复所需的文件或索引，请人工检查".into(),
                        },
                    )
                    .await?
                {
                    return Ok((RecoveryOutcome::NeedsReview, Some(code)));
                }
                return Ok((RecoveryOutcome::RetryLater, Some(code)));
            }
        };
    }
}
