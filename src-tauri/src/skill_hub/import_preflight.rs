use std::sync::Mutex;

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
    if current_plan != stored_plan {
        return Err(AppError::skill_hub(
            "BASE_STALE",
            "导入来源或中央库事实已变化，请重新预览",
        ));
    }

    Ok(ValidatedImportPlan { plan: current_plan })
}

fn plan_expired() -> AppError {
    AppError::skill_hub("PLAN_EXPIRED", "导入预览计划已失效，请重新预览")
}
