use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::{domain::errors::ErrorPayload, state::AppState};

use super::{
    domain::{
        SkillDetail, SkillFilePreview, SkillLibrary, SkillListQuery, SkillScanReport, SkillSummary,
    },
    services::SkillHubService,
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

fn service(state: &AppState) -> SkillHubService {
    SkillHubService::new(state.database.pool().clone())
}

fn emit_change(app: &AppHandle, action: &'static str, library_id: String, job_id: Option<String>) {
    let _ = app.emit(
        "skill-hub:changed",
        skill_hub_change_event(action, library_id, job_id),
    );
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
    let library = service(&state).configure_library(path).await?;
    emit_change(&app, "configured", library.id.clone(), None);
    Ok(library)
}

#[tauri::command]
pub async fn skill_hub_scan_library(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CommandResult<SkillScanReport> {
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
