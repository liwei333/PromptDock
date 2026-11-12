use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::domain::errors::AppError;

use super::{
    domain::{ImportClassification, ImportPreviewPlanCore},
    import_plans::ImportPlanStore,
    services::SkillHubService,
};

#[derive(Debug)]
pub(crate) struct ValidatedImportPlan {
    plan: ImportPreviewPlanCore,
}

impl ValidatedImportPlan {
    pub(crate) fn plan(&self) -> &ImportPreviewPlanCore {
        &self.plan
    }

    pub(crate) fn into_plan(self) -> ImportPreviewPlanCore {
        self.plan
    }
}

pub(crate) async fn consume_and_revalidate(
    store: &Mutex<ImportPlanStore>,
    service: &SkillHubService,
    token: &str,
) -> Result<ValidatedImportPlan, AppError> {
    let stored_plan = {
        let mut store = store.lock().map_err(|_| plan_expired())?;
        store.take(token).ok_or_else(plan_expired)?.plan
    };

    if stored_plan.classification != ImportClassification::New {
        return Err(AppError::skill_hub(
            "APPROVAL_REQUIRED",
            "该导入分类需要新的明确选择与确认",
        ));
    }

    let current_plan = service
        .preview_local_import(stored_plan.source.canonical_path.clone())
        .await?;
    if !plans_match_for_revalidation(&stored_plan, &current_plan) {
        return Err(AppError::skill_hub(
            "BASE_STALE",
            "导入来源或中央库事实已变化，请重新预览",
        ));
    }

    Ok(ValidatedImportPlan { plan: stored_plan })
}

fn plans_match_for_revalidation(
    stored_plan: &ImportPreviewPlanCore,
    current_plan: &ImportPreviewPlanCore,
) -> bool {
    if stored_plan.source.display_path == current_plan.source.display_path {
        return stored_plan == current_plan;
    }

    if !plan_hash_is_valid(stored_plan) || !plan_hash_is_valid(current_plan) {
        return false;
    }

    let mut normalized_current = current_plan.clone();
    normalized_current
        .source
        .display_path
        .clone_from(&stored_plan.source.display_path);
    normalized_current
        .plan_hash
        .clone_from(&stored_plan.plan_hash);
    &normalized_current == stored_plan
}

pub(super) fn plan_hash_is_valid(plan: &ImportPreviewPlanCore) -> bool {
    let Ok(plan_bytes) = serde_json::to_vec(&(
        &plan.source,
        plan.classification,
        &plan.target,
        &plan.ownership,
        &plan.diff,
        &plan.warnings,
        &plan.library_id,
        &plan.library_identity,
        &plan.baseline_hash,
    )) else {
        return false;
    };
    format!("{:x}", Sha256::digest(&plan_bytes)) == plan.plan_hash
}

fn plan_expired() -> AppError {
    AppError::skill_hub("PLAN_EXPIRED", "导入预览计划已失效，请重新预览")
}
