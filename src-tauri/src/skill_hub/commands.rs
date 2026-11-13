use std::path::PathBuf;

use chrono::Utc;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::{
    domain::errors::{AppError, ErrorPayload},
    state::AppState,
};

use super::{
    codex_installation::{self, CodexInstallation},
    codex_registry::{self, CodexRoot, CodexWorkspace},
    domain::{
        ImportClassification, ImportPreviewPlanCore, RelocationPlan, RelocationStatus, Settlement,
        SkillDetail, SkillFilePreview, SkillLibrary, SkillListQuery, SkillScanReport, SkillSummary,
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
        #[cfg(target_os = "macos")]
        let relocated = match super::library_relocation::recover(&repository, &control).await {
            Ok(relocated) => relocated,
            Err(error) => {
                eprintln!("skill_hub_startup_relocation: {}", error.code());
                false
            }
        };
        #[cfg(not(target_os = "macos"))]
        let relocated = false;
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
        #[cfg(target_os = "macos")]
        let migrated = report_startup_recovery(
            super::migration_confirm::archive::recover_migration_archives(&repository).await,
        );
        #[cfg(not(target_os = "macos"))]
        let migrated = false;
        if (relocated || imported || restored || migrated)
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexRegistry {
    registration_supported: bool,
    roots: Vec<CodexRoot>,
    workspaces: Vec<CodexWorkspace>,
    installations: Vec<CodexInstallation>,
}

fn require_agent_registry_main(window: &WebviewWindow) -> CommandResult<()> {
    if window.label() != "main" {
        return Err(
            AppError::skill_hub("AGENT_REGISTRY_NOT_ALLOWED", "请在主窗口使用 Agent 登记").into(),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn skill_hub_list_codex_roots(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> CommandResult<CodexRegistry> {
    require_agent_registry_main(&window)?;
    Ok(CodexRegistry {
        registration_supported: cfg!(target_os = "macos"),
        roots: codex_registry::list(state.database.pool()).await?,
        workspaces: codex_registry::list_workspaces(state.database.pool()).await?,
        installations: codex_installation::list_installations(state.database.pool()).await?,
    })
}

#[tauri::command]
pub async fn skill_hub_register_codex_root(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> CommandResult<Option<CodexRoot>> {
    require_agent_registry_main(&window)?;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = state;
        Err(AppError::skill_hub(
            "AGENT_REGISTRY_UNSUPPORTED",
            "当前仅可在 macOS 登记 Codex 候选目录",
        )
        .into())
    }
    #[cfg(target_os = "macos")]
    {
        let path = pick_codex_directory(&window, "选择 Codex 候选 Skill 根目录").await?;
        Ok(codex_registry::register_selection(state.database.pool(), path).await?)
    }
}

#[tauri::command]
pub async fn skill_hub_register_codex_workspace(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> CommandResult<Option<CodexWorkspace>> {
    require_agent_registry_main(&window)?;
    #[cfg(target_os = "macos")]
    {
        let path = pick_codex_directory(&window, "选择 Codex 项目工作区").await?;
        Ok(codex_registry::register_workspace(state.database.pool(), path).await?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = state;
        Err(AppError::skill_hub(
            "AGENT_REGISTRY_UNSUPPORTED",
            "当前仅可在 macOS 登记 Codex 工作区",
        )
        .into())
    }
}

#[tauri::command]
pub async fn skill_hub_associate_codex_root(
    window: WebviewWindow,
    state: State<'_, AppState>,
    workspace_id: String,
    root_id: String,
) -> CommandResult<()> {
    require_agent_registry_main(&window)?;
    #[cfg(target_os = "macos")]
    {
        Ok(codex_registry::associate(state.database.pool(), &workspace_id, &root_id).await?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, workspace_id, root_id);
        Err(AppError::skill_hub(
            "AGENT_REGISTRY_UNSUPPORTED",
            "当前仅可在 macOS 关联 Codex 工作区",
        )
        .into())
    }
}

#[tauri::command]
pub async fn skill_hub_verify_codex_installation(
    window: WebviewWindow,
    state: State<'_, AppState>,
    agent_id: String,
) -> CommandResult<Option<CodexInstallation>> {
    require_agent_registry_main(&window)?;
    #[cfg(target_os = "macos")]
    {
        use tauri_plugin_dialog::DialogExt;

        let (send, receive) = tokio::sync::oneshot::channel();
        window
            .dialog()
            .file()
            .set_title("选择 Codex 桌面应用（.app）")
            .set_can_create_directories(false)
            .add_filter("macOS 应用", &["app"])
            .pick_file(move |selected| {
                let _ = send.send(selected);
            });
        let path = receive
            .await
            .map_err(|_| AppError::skill_hub("AGENT_PICKER_FAILED", "应用选择器未返回结果"))?
            .map(|selection| selection.into_path())
            .transpose()
            .map_err(|_| AppError::skill_hub("AGENT_PICKER_FAILED", "请选择本机应用"))?;
        Ok(codex_installation::verify_selection(state.database.pool(), &agent_id, path).await?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, agent_id);
        Err(AppError::skill_hub(
            "AGENT_REGISTRY_UNSUPPORTED",
            "当前仅可验证 macOS Codex 桌面应用",
        )
        .into())
    }
}

#[cfg(target_os = "macos")]
async fn pick_codex_directory(
    window: &WebviewWindow,
    title: &str,
) -> Result<Option<PathBuf>, AppError> {
    use tauri_plugin_dialog::DialogExt;

    let (send, receive) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_title(title)
        .set_can_create_directories(false)
        .pick_folder(move |selected| {
            let _ = send.send(selected);
        });
    receive
        .await
        .map_err(|_| AppError::skill_hub("AGENT_PICKER_FAILED", "目录选择器未返回结果"))?
        .map(|selection| selection.into_path())
        .transpose()
        .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", "请选择本机目录"))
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
    #[cfg(target_os = "macos")]
    super::library_relocation::require_idle(state.database.pool()).await?;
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
    #[cfg(target_os = "macos")]
    super::library_relocation::require_idle(state.database.pool()).await?;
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

fn restore_control<'a>(
    window: &WebviewWindow,
    state: &'a AppState,
) -> Result<&'a std::path::Path, AppError> {
    if window.label() != "main" {
        return Err(AppError::skill_hub(
            "RESTORE_NOT_ALLOWED",
            "请在主窗口管理 Skill 恢复",
        ));
    }
    if !super::snapshots::SNAPSHOT_SUPPORTED {
        return Err(AppError::skill_hub(
            "SNAPSHOT_UNSUPPORTED",
            "当前平台尚不支持恢复 Skill 快照",
        ));
    }
    state
        .database_path
        .parent()
        .ok_or_else(|| AppError::skill_hub("SNAPSHOT_IO", "无法访问应用数据目录"))
}

#[tauri::command]
pub(crate) async fn skill_hub_preview_restore(
    window: WebviewWindow,
    state: State<'_, AppState>,
    skill_id: String,
    revision_id: String,
) -> CommandResult<super::snapshots::restore_preview::RestorePreview> {
    let control = restore_control(&window, &state)?;
    let _gate = state.skill_hub_mutation.lock().await;
    let repo = SkillHubRepository::new(state.database.pool().clone());
    super::snapshots::restore_preview::preview_skill_restore(
        &repo,
        control,
        &skill_id,
        &revision_id,
    )
    .await
    .map_err(Into::into)
}

#[tauri::command]
pub async fn skill_hub_confirm_restore(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    skill_id: String,
    revision_id: String,
    plan_hash: String,
    operation_id: String,
) -> CommandResult<()> {
    let control = restore_control(&window, &state)?;
    #[cfg(target_os = "macos")]
    {
        let _gate = state.skill_hub_mutation.lock().await;
        let repo = SkillHubRepository::new(state.database.pool().clone());
        let result = super::snapshots::restore_apply::execution::confirm_skill_restore(
            &repo,
            control,
            &skill_id,
            &revision_id,
            &plan_hash,
            &operation_id,
        )
        .await;
        if let Ok(Some(library)) = service(&state).get_library().await {
            emit_change(&app, "restore-updated", library.id, None);
        }
        result.map_err(Into::into)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, control, skill_id, revision_id, plan_hash, operation_id);
        Err(AppError::skill_hub("SNAPSHOT_UNSUPPORTED", "当前平台尚不支持恢复 Skill 快照").into())
    }
}

#[tauri::command]
pub async fn skill_hub_settle_restore(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    skill_id: String,
    operation_id: String,
    rollback: bool,
) -> CommandResult<()> {
    let control = restore_control(&window, &state)?;
    #[cfg(target_os = "macos")]
    {
        let _gate = state.skill_hub_mutation.lock().await;
        let repo = SkillHubRepository::new(state.database.pool().clone());
        let result = super::snapshots::restore_apply::execution::settle_skill_restore(
            &repo,
            control,
            &skill_id,
            &operation_id,
            rollback,
        )
        .await;
        if let Ok(Some(library)) = service(&state).get_library().await {
            emit_change(&app, "restore-updated", library.id, None);
        }
        result.map_err(Into::into)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, control, skill_id, operation_id, rollback);
        Err(AppError::skill_hub("SNAPSHOT_UNSUPPORTED", "当前平台尚不支持恢复 Skill 快照").into())
    }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MigrationPreviewResult {
    can_confirm_migration: bool,
    #[serde(flatten)]
    preview: super::migration_preview::MigrationPreview,
}

#[derive(Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillMigrationSummary {
    id: String,
    source_path: Option<String>,
    archive_path: Option<String>,
    state: String,
    current_library: bool,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SkillMigrationAction {
    Resume,
    Restore,
    End,
}

#[tauri::command]
pub(crate) async fn skill_hub_list_migrations(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> CommandResult<Vec<SkillMigrationSummary>> {
    require_migration_window(&window)?;
    if !NEW_IMPORT_SUPPORTED {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT m.id, json_extract(m.plan_json, '$.source.displayPath') AS source_path,
                CASE WHEN a.state IN ('archived', 'restoring')
                     THEN json_extract(m.plan_json, '$.sourceParentPath') || '/' || a.archive_name
                END AS archive_path,
                COALESCE(a.state, m.state) AS state, l.active AS current_library
         FROM sh_skill_migrations m
         JOIN sh_libraries l ON l.id = m.library_id
         LEFT JOIN sh_skill_migration_archives a ON a.migration_id = m.id
         WHERE m.ended_at IS NULL ORDER BY m.approved_at DESC, m.id",
    )
    .fetch_all(state.database.pool())
    .await
    .map_err(AppError::from)
    .map_err(Into::into)
}

fn require_migration_window(window: &WebviewWindow) -> Result<(), AppError> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err(AppError::skill_hub(
            "IMPORT_NOT_ALLOWED",
            "请在主窗口管理 Skill 迁移",
        ))
    }
}

#[cfg(target_os = "macos")]
async fn run_skill_mutation<F, Fut>(
    app: AppHandle,
    state: &AppState,
    event: &'static str,
    action: F,
) -> CommandResult<()>
where
    F: FnOnce(SkillHubService, SkillHubRepository, PathBuf) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), AppError>> + Send + 'static,
{
    let control = state
        .database_path
        .parent()
        .ok_or_else(|| AppError::skill_hub("MIGRATION_IO", "无法访问应用数据目录"))?
        .to_owned();
    let gate = state.skill_hub_mutation.clone();
    let service = service(state);
    let repository = SkillHubRepository::new(state.database.pool().clone());
    // The task owns the mutation gate through filesystem and SQLite writes,
    // including when the invoking webview stops waiting for the receipt.
    tauri::async_runtime::spawn(async move {
        let _gate = gate.lock_owned().await;
        let result = action(service.clone(), repository, control).await;
        if let Ok(Some(library)) = service.get_library().await {
            emit_change(&app, event, library.id, None);
        }
        result
    })
    .await
    .map_err(|_| AppError::skill_hub("MIGRATION_IO", "迁移任务中断"))?
    .map_err(Into::into)
}

#[tauri::command]
pub(crate) async fn skill_hub_confirm_migration(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    path: String,
    plan_hash: String,
    ownership_confirmed: bool,
) -> CommandResult<()> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    return run_skill_mutation(
        app,
        &state,
        "migration-updated",
        move |service, repo, control| async move {
            super::migration_confirm::confirm_and_archive(
                &service,
                &repo,
                &control,
                &id,
                &path,
                &plan_hash,
                ownership_confirmed,
            )
            .await
        },
    )
    .await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, id, path, plan_hash, ownership_confirmed);
        Err(AppError::skill_hub("MIGRATION_UNSUPPORTED", "当前平台仅支持迁移预览").into())
    }
}

#[tauri::command]
pub(crate) async fn skill_hub_manage_migration(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    action: SkillMigrationAction,
) -> CommandResult<()> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    return run_skill_mutation(
        app,
        &state,
        "migration-updated",
        move |service, repo, control| async move {
            use super::migration_confirm::{
                archive::restore_migration_source, end::end_migration, resume_migration,
            };
            match action {
                SkillMigrationAction::Resume => {
                    resume_migration(&service, &repo, &control, &id).await
                }
                SkillMigrationAction::Restore => restore_migration_source(&repo, &id).await,
                SkillMigrationAction::End => end_migration(&service, &repo, &control, &id).await,
            }
        },
    )
    .await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, id, action);
        Err(AppError::skill_hub("MIGRATION_UNSUPPORTED", "当前平台仅支持迁移预览").into())
    }
}

#[tauri::command]
pub(crate) async fn skill_hub_preview_local_migration(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: String,
) -> CommandResult<MigrationPreviewResult> {
    require_migration_window(&window)?;
    let _gate = state.skill_hub_mutation.lock().await;
    let control = state
        .database_path
        .parent()
        .ok_or_else(|| AppError::skill_hub("IMPORT_PUBLISH_IO", "无法访问应用数据目录"))?;
    let preview = service(&state)
        .preview_local_migration(path, control)
        .await?;
    Ok(MigrationPreviewResult {
        can_confirm_migration: NEW_IMPORT_SUPPORTED
            && preview.action != super::migration_preview::MigrationAction::Blocked,
        preview,
    })
}

#[tauri::command]
pub(crate) async fn skill_hub_library_relocation_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> CommandResult<RelocationStatus> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    {
        let _gate = state.skill_hub_mutation.lock().await;
        let repo = SkillHubRepository::new(state.database.pool().clone());
        Ok(RelocationStatus {
            supported: true,
            pending: super::library_relocation::pending(&repo).await?,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = state;
        Ok(RelocationStatus {
            supported: false,
            pending: None,
        })
    }
}

#[tauri::command]
pub(crate) async fn skill_hub_preview_library_relocation(
    window: WebviewWindow,
    state: State<'_, AppState>,
    destination: String,
) -> CommandResult<RelocationPlan> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    {
        let _gate = state.skill_hub_mutation.lock().await;
        let control = state
            .database_path
            .parent()
            .ok_or_else(|| AppError::skill_hub("LIBRARY_RELOCATION_IO", "无法访问应用数据目录"))?;
        let repo = SkillHubRepository::new(state.database.pool().clone());
        Ok(super::library_relocation::preview(&repo, control, &destination).await?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, destination);
        Err(relocation_unsupported())
    }
}

#[tauri::command]
pub(crate) async fn skill_hub_confirm_library_relocation(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    destination: String,
    plan_hash: String,
) -> CommandResult<()> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    return run_skill_mutation(
        app,
        &state,
        "library-relocated",
        move |_, repo, control| async move {
            super::library_relocation::confirm(&repo, &control, &destination, &plan_hash).await
        },
    )
    .await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, destination, plan_hash);
        Err(relocation_unsupported())
    }
}

#[tauri::command]
pub(crate) async fn skill_hub_settle_library_relocation(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    action: Settlement,
) -> CommandResult<()> {
    require_migration_window(&window)?;
    #[cfg(target_os = "macos")]
    return run_skill_mutation(
        app,
        &state,
        "library-relocated",
        move |_, repo, control| async move {
            super::library_relocation::settle(&repo, &control, &id, action).await
        },
    )
    .await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, state, id, action);
        Err(relocation_unsupported())
    }
}

#[cfg(not(target_os = "macos"))]
fn relocation_unsupported() -> ErrorPayload {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_UNSUPPORTED",
        "当前平台尚不支持移动中央库",
    )
    .into()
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
