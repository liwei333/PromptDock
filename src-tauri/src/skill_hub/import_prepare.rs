use std::sync::Mutex;

use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportOperationBinding, ImportOperationCreateOutcome, ImportPreviewPlanCore,
        NewImportOperation,
    },
    import_plans::ImportPlanStore,
    import_preflight::consume_and_revalidate,
    repositories::SkillHubRepository,
    services::SkillHubService,
};

const INVALID_IDEMPOTENCY_KEY_MESSAGE: &str = "导入操作幂等键无效";

pub(crate) async fn prepare_import_operation(
    store: &Mutex<ImportPlanStore>,
    service: &SkillHubService,
    repository: &SkillHubRepository,
    token: &str,
    idempotency_key: &str,
) -> Result<ImportOperationCreateOutcome, AppError> {
    validate_idempotency_key(idempotency_key)?;

    let validated = match consume_and_revalidate(store, service, token).await {
        Ok(validated) => validated,
        Err(error) if error.code() == "PLAN_EXPIRED" => {
            return match repository
                .find_import_operation_by_idempotency_key(idempotency_key)
                .await?
            {
                Some(operation) => Ok(ImportOperationCreateOutcome {
                    operation,
                    created: false,
                }),
                None => Err(error),
            };
        }
        Err(error) => return Err(error),
    };

    let request = new_import_operation(validated.into_plan(), idempotency_key)?;
    repository.create_import_operation(request).await
}

fn validate_idempotency_key(idempotency_key: &str) -> Result<(), AppError> {
    let length = idempotency_key.trim().chars().count();
    if (1..=256).contains(&length) {
        Ok(())
    } else {
        Err(AppError::skill_hub(
            "IMPORT_OPERATION_INVALID",
            INVALID_IDEMPOTENCY_KEY_MESSAGE,
        ))
    }
}

fn new_import_operation(
    plan: ImportPreviewPlanCore,
    idempotency_key: &str,
) -> Result<NewImportOperation, AppError> {
    let baseline_identity_bytes = serde_json::to_vec(&(
        "target-absent-v1",
        &plan.library_id,
        &plan.library_identity,
        &plan.target,
    ))?;
    let baseline_identity = format!(
        "target-absent:{:x}",
        Sha256::digest(&baseline_identity_bytes)
    );
    let source_manifest = json!({
        "schemaVersion": 1,
        "canonicalPath": &plan.source.canonical_path,
        "identity": &plan.source.identity,
        "folder": &plan.source.folder,
        "manifestHash": &plan.source.manifest_hash,
        "fileCount": plan.source.file_count,
        "totalBytes": plan.source.total_bytes,
        "files": &plan.source.files,
    });
    let baseline_manifest = json!({
        "schemaVersion": 1,
        "classification": "new",
        "target": &plan.target,
        "ownership": &plan.ownership,
    });

    Ok(NewImportOperation {
        id: Uuid::new_v4().to_string(),
        idempotency_key: idempotency_key.to_string(),
        binding: ImportOperationBinding {
            plan_hash: plan.plan_hash,
            source_identity: plan.source.identity,
            source_manifest_hash: plan.source.manifest_hash,
            source_manifest,
            library_id: plan.library_id,
            library_identity: plan.library_identity,
            baseline_identity,
            baseline_hash: plan.baseline_hash,
            baseline_manifest,
        },
        recovery_metadata: json!({
            "schemaVersion": 1,
            "lastCompletedState": "prepared",
        }),
    })
}
