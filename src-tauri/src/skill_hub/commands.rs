use std::path::PathBuf;

use chrono::Utc;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::{
    domain::errors::{AppError, ErrorPayload},
    state::AppState,
};

use super::{
    domain::{
        ImportClassification, ImportPreviewPlanCore, SkillDetail, SkillFilePreview, SkillLibrary,
        SkillListQuery, SkillScanReport, SkillSummary,
    },
    import_confirm::{NEW_IMPORT_SUPPORTED, confirm_new_import},
    import_recovery::{RecoveryOutcome, recover_interrupted_imports},
    repositories::SkillHubRepository,
    services::SkillHubService,
    snapshots::create_skill_snapshot,
};

type CommandResult<T> = Result<T, ErrorPayload>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillHubChangeEvent {
    action: &'static str,
    library_id: String,
    job_id: Option<String>,
}

pub(crate) fn skill_hub_change_event(
    action: &'static str,
    library_id: impl Into<String>,
    job_id: Option<String>,
) -> SkillHubChangeEvent {
    SkillHubChangeEvent {
        action,
        library_id: library_id.into(),
        job_id,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewPlanResult {
    pub plan_token: String,
    pub expires_at: i64,
    pub can_confirm: bool,
    #[serde(flatten)]
    pub plan: ImportPreviewPlanCore,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelImportPreviewResult {
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmImportResult {
    pub operation_id: String,
}

fn service(state: &AppState) -> SkillHubService {
    SkillHubService::new(state.database.pool().clone())
}

fn emit_change(app: &AppHandle, action: &'static str, library_id: String, job_id: Option<String>) {
    let _ = app.emit(
        "skill-hub:changed",
        skill_hub_change_event(action, library_id, job_id),
    );
}

pub(crate) fn start_skill_hub_recovery(
    app: AppHandle,
    state: &AppState,
    control: PathBuf,
    gate: tokio::sync::OwnedMutexGuard<()>,
) {
    if !cfg!(target_os = "macos") {
        return;
    }
    // Setup reserves the gate before exposing AppState. File verification runs
    // off the UI thread, after Prompt window settings have been loaded.
    let service = service(state);
    let repository = SkillHubRepository::new(state.database.pool().clone());
    tauri::async_runtime::spawn(async move {
        let _gate = gate;
        let imported = report_startup_recovery(
            recover_interrupted_imports(&service, &repository, &control).await,
        );
        #[cfg(target_os = "macos")]
        let restored = report_startup_recovery(
            super::snapshots::restore_apply::execution::recover_interrupted_restores(
                &repository,
                &control,
            )
            .await,
        );
        #[cfg(not(target_os = "macos"))]
        let restored = false;
        if (imported || restored)
            && let Ok(Some(library)) = service.get_library().await
        {
            emit_change(&app, "recovered", library.id, None);
        }
    });
}

fn report_startup_recovery(
    result: Result<Vec<super::import_recovery::RecoveryResult>, AppError>,
) -> bool {
    match result {
        Ok(results) => {
            for result in &results {
                if let Some(code) = result.reason {
                    // Never log operation IDs, paths or file contents.
                    eprintln!("skill_hub_startup_recovery: {code}");
                }
            }
            results
                .iter()
                .any(|result| result.outcome != RecoveryOutcome::Unchanged)
        }
        Err(error) => {
            eprintln!("skill_hub_startup_recovery: {}", error.code());
            false
        }
    }
}

#[tauri::command]
pub async fn skill_hub_get_library(
    state: State<'_, AppState>,
) -> CommandResult<Option<SkillLibrary>> {
    service(&state).get_library().await.map_err(Into::into)
}

#[tauri::command]
pub async fn skill_hub_configure_library(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> CommandResult<SkillLibrary> {
    let _gate = state.skill_hub_mutation.lock().await;
    let library = service(&state).configure_library(path).await?;
    emit_change(&app, "configured", library.id.clone(), None);
    Ok(library)
}

#[tauri::command]
pub async fn skill_hub_scan_library(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<SkillScanReport> {
    let _gate = state.skill_hub_mutation.lock().await;
    let skill_hub = service(&state);
    let report = skill_hub.scan_library().await?;
    if let Some(library) = skill_hub.get_library().await? {
        emit_change(&app, "scanned", library.id, Some(report.job_id.clone()));
    }
    Ok(report)
}

#[tauri::command]
pub async fn skill_hub_list_skills(
    state: State<'_, AppState>,
    query: Option<SkillListQuery>,
) -> CommandResult<Vec<SkillSummary>> {
    service(&state)
        .query_skills(query.unwrap_or_default())
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn skill_hub_get_skill(
    state: State<'_, AppState>,
    id: String,
) -> CommandResult<SkillDetail> {
    service(&state).get_skill(&id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn skill_hub_save_snapshot(
    window: WebviewWindow,
    state: State<'_, AppState>,
    skill_id: String,
    revision_id: String,
) -> CommandResult<()> {
    if window.label() != "main" {
        return Err(
            AppError::skill_hub("SNAPSHOT_NOT_ALLOWED", "请在主窗口保存 Skill 快照").into(),
        );
    }
    let _gate = state.skill_hub_mutation.lock().await;
    let control = state
        .database_path
        .parent()
        .ok_or_else(|| AppError::skill_hub("SNAPSHOT_IO", "无法访问应用数据目录"))?;
    let repo = SkillHubRepository::new(state.database.pool().clone());
    create_skill_snapshot(&repo, control, &skill_id, &revision_id).await?;
    Ok(())
}

#[tauri::command]
pub async fn skill_hub_preview_file(
    state: State<'_, AppState>,
    skill_id: String,
    relative_path: String,
) -> CommandResult<SkillFilePreview> {
    service(&state)
        .preview_file(&skill_id, &relative_path)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn skill_hub_preview_local_import(
    state: State<'_, AppState>,
    path: String,
) -> CommandResult<ImportPreviewPlanResult> {
    let plan = service(&state).preview_local_import(path).await?;
    let mut store = state.import_preview_plans.lock().map_err(|_| {
        crate::domain::errors::AppError::skill_hub(
            "PLAN_EXPIRED",
            "导入预览计划缓存不可用，请重新预览",
        )
    })?;
    let issued = store.insert(plan.clone());
    let remaining = issued
        .expires_at
        .saturating_duration_since(std::time::Instant::now());
    let ttl_millis = i64::try_from(remaining.as_millis()).unwrap_or(i64::MAX);
    Ok(ImportPreviewPlanResult {
        plan_token: issued.token,
        expires_at: Utc::now().timestamp_millis().saturating_add(ttl_millis),
        can_confirm: NEW_IMPORT_SUPPORTED && plan.classification == ImportClassification::New,
        plan,
    })
}

#[tauri::command]
pub async fn skill_hub_confirm_import(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    token: String,
    idempotency_key: String,
) -> CommandResult<ConfirmImportResult> {
    if window.label() != "main" {
        return Err(AppError::skill_hub("IMPORT_NOT_ALLOWED", "请在主窗口确认 Skill 导入").into());
    }
    let _gate = state.skill_hub_mutation.lock().await;
    let control = state
        .database_path
        .parent()
        .ok_or_else(|| AppError::skill_hub("IMPORT_PUBLISH_IO", "无法访问应用数据目录"))?;
    let service = service(&state);
    let repository = SkillHubRepository::new(state.database.pool().clone());
    let result = confirm_new_import(
        &state.import_preview_plans,
        &service,
        &repository,
        control,
        &token,
        &idempotency_key,
    )
    .await;
    // A late cleanup failure can still leave an already committed index.
    if let Ok(Some(library)) = service.get_library().await {
        emit_change(&app, "import-updated", library.id, None);
    }
    let operation = result?;
    Ok(ConfirmImportResult {
        operation_id: operation.id,
    })
}

#[tauri::command]
pub fn skill_hub_cancel_import_preview(
    state: State<'_, AppState>,
    token: String,
) -> CommandResult<CancelImportPreviewResult> {
    let cancelled = state
        .import_preview_plans
        .lock()
        .map_err(|_| {
            crate::domain::errors::AppError::skill_hub(
                "PLAN_EXPIRED",
                "导入预览计划缓存不可用，请重新预览",
            )
        })?
        .cancel(&token);
    Ok(CancelImportPreviewResult { cancelled })
}
