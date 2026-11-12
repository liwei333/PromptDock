use std::{path::Path, sync::Mutex};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{ImportOperation, ImportOperationState, validate_import_idempotency_key},
    import_backup::checkpoint_import_backed_up,
    import_plans::ImportPlanStore,
    import_prepare::prepare_import_operation,
    import_publish::{commit_published_import, finalize_published_import, publish_import},
    import_stage::checkpoint_import_staged,
    import_switch::checkpoint_import_switching,
    repositories::SkillHubRepository,
    services::SkillHubService,
};

pub(crate) const NEW_IMPORT_SUPPORTED: bool = cfg!(target_os = "macos");

pub(crate) async fn confirm_new_import(
    store: &Mutex<ImportPlanStore>,
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    token: &str,
    idempotency_key: &str,
) -> Result<ImportOperation, AppError> {
    if !NEW_IMPORT_SUPPORTED {
        return Err(AppError::skill_hub(
            "IMPORT_PUBLISH_UNSUPPORTED",
            "当前平台仅支持导入预览",
        ));
    }
    validate_import_idempotency_key(idempotency_key)?;
    if !Uuid::parse_str(token).is_ok_and(|value| value.to_string() == token) {
        return Err(AppError::skill_hub(
            "PLAN_EXPIRED",
            "导入预览已失效，请重新预览",
        ));
    }
    // An expired or canceled token must not resume an operation confirmed
    // with another token. Persist only a hash of the original request pair.
    let key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            "skill-import-confirmation-v1",
            token,
            idempotency_key.trim(),
        ))?)
    );
    let operation = prepare_import_operation(store, service, repository, token, &key)
        .await?
        .operation;
    advance_import(service, repository, control, operation).await
}

pub(super) async fn advance_import(
    service: &SkillHubService,
    repository: &SkillHubRepository,
    control: &Path,
    mut operation: ImportOperation,
) -> Result<ImportOperation, AppError> {
    loop {
        let id = &operation.id;
        operation = match operation.state {
            ImportOperationState::Prepared => {
                checkpoint_import_backed_up(service, repository, control, id).await?
            }
            ImportOperationState::BackedUp => {
                checkpoint_import_staged(service, repository, control, id).await?
            }
            ImportOperationState::Staged => {
                checkpoint_import_switching(service, repository, control, id).await?
            }
            ImportOperationState::Switching => {
                publish_import(service, repository, control, id).await?
            }
            ImportOperationState::FsVerified => {
                commit_published_import(service, repository, control, id).await?
            }
            ImportOperationState::DbCommitted => {
                finalize_published_import(service, repository, control, id).await?
            }
            ImportOperationState::CleanupDone => return Ok(operation),
            _ => {
                return Err(AppError::skill_hub(
                    "IMPORT_STATE_CONFLICT",
                    "原导入操作已停止，请检查记录或重新预览",
                ));
            }
        };
    }
}
