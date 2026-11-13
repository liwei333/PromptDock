use serde::Serialize;
use sqlx::SqlitePool;

use crate::domain::errors::AppError;

#[cfg(target_os = "macos")]
const GLOBAL_WORKSPACE: &str = "global";

#[derive(Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct CodexRoot {
    pub id: String,
    pub workspace_id: String,
    pub agent_id: String,
    pub canonical_path: String,
    pub root_identity: String,
    pub status: String,
    pub evidence: String,
    pub adapter_version: i64,
    pub verified_at: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct CodexWorkspace {
    pub id: String,
    pub canonical_path: Option<String>,
    pub identity: Option<String>,
}

pub async fn list(pool: &SqlitePool) -> Result<Vec<CodexRoot>, AppError> {
    Ok(sqlx::query_as(
        "SELECT r.id, rw.workspace_id, r.agent_id, r.canonical_path, r.root_identity,
            r.status, r.evidence, r.adapter_version, r.verified_at
         FROM sh_agent_roots r
         JOIN sh_agents a ON a.id = r.agent_id
         JOIN sh_agent_root_workspaces rw ON rw.root_id = r.id
         WHERE a.kind = 'codex' AND a.platform = 'macos'
         ORDER BY r.verified_at DESC, r.id, rw.workspace_id",
    )
    .fetch_all(pool)
    .await?)
}

pub async fn list_workspaces(pool: &SqlitePool) -> Result<Vec<CodexWorkspace>, AppError> {
    Ok(sqlx::query_as(
        "SELECT id, canonical_path, identity FROM sh_workspaces ORDER BY kind, canonical_path, id",
    )
    .fetch_all(pool)
    .await?)
}

#[cfg(target_os = "macos")]
async fn validate_selection(
    path: std::path::PathBuf,
    context: &'static str,
) -> Result<super::security::ValidatedRoot, AppError> {
    let path = path.into_os_string().into_string().map_err(|_| {
        AppError::skill_hub(
            "ROOT_UNVERIFIED",
            format!("{context}路径无法用 Unicode 表示"),
        )
    })?;
    tauri::async_runtime::spawn_blocking(move || {
        super::security::validate_directory_root(path, context)
    })
    .await
    .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", format!("{context}验证未完成")))?
}

#[cfg(target_os = "macos")]
fn canonical_text(root: &super::security::ValidatedRoot) -> Result<&str, AppError> {
    root.canonical_path
        .to_str()
        .ok_or_else(|| AppError::skill_hub("ROOT_UNVERIFIED", "规范路径无法用 Unicode 表示"))
}

#[cfg(target_os = "macos")]
pub async fn register_workspace(
    pool: &SqlitePool,
    selected: Option<std::path::PathBuf>,
) -> Result<Option<CodexWorkspace>, AppError> {
    let Some(path) = selected else {
        return Ok(None);
    };
    let workspace = validate_selection(path, "项目工作区").await?;
    Ok(Some(
        sqlx::query_as(
            "INSERT INTO sh_workspaces (id, kind, display_path, canonical_path, identity)
         VALUES (?, 'project', ?, ?, ?)
         ON CONFLICT (identity) DO UPDATE SET display_path = excluded.display_path,
             canonical_path = excluded.canonical_path
         RETURNING id, canonical_path, identity",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(&workspace.display_path)
        .bind(canonical_text(&workspace)?)
        .bind(&workspace.identity)
        .fetch_one(pool)
        .await?,
    ))
}

#[cfg(target_os = "macos")]
pub async fn associate(
    pool: &SqlitePool,
    workspace_id: &str,
    root_id: &str,
) -> Result<(), AppError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let valid: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_workspaces WHERE id = ? AND kind = 'project')
            AND EXISTS(SELECT 1 FROM sh_agent_roots r
                JOIN sh_agents a ON a.id = r.agent_id
                JOIN sh_agent_root_workspaces rw ON rw.root_id = r.id
                WHERE r.id = ? AND a.kind = 'codex' AND a.platform = 'macos'
                    AND rw.workspace_id = 'global')",
    )
    .bind(workspace_id)
    .bind(root_id)
    .fetch_one(&mut *tx)
    .await?;
    if !valid {
        return Err(AppError::skill_hub(
            "CODEX_ASSOCIATION_INVALID",
            "请选择已登记的项目工作区和 Codex 候选目录",
        ));
    }
    insert_association(&mut tx, workspace_id, root_id).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(target_os = "macos")]
async fn insert_association(
    connection: &mut sqlx::SqliteConnection,
    workspace_id: &str,
    root_id: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO sh_agent_root_workspaces (root_id, workspace_id) VALUES (?, ?)
         ON CONFLICT (root_id, workspace_id) DO NOTHING",
    )
    .bind(root_id)
    .bind(workspace_id)
    .execute(connection)
    .await?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub async fn register_selection(
    pool: &SqlitePool,
    selected: Option<std::path::PathBuf>,
) -> Result<Option<CodexRoot>, AppError> {
    use chrono::Utc;
    use uuid::Uuid;

    const ADAPTER_VERSION: i64 = 1;

    let Some(path) = selected else {
        return Ok(None);
    };
    let root = validate_selection(path, "Codex 候选目录").await?;
    let canonical_path = canonical_text(&root)?;
    let verified_at = Utc::now().timestamp_millis();

    // Serialize identity lookup and insertion, including concurrent app connections.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT r.agent_id FROM sh_agent_roots r JOIN sh_agents a ON a.id = r.agent_id
         WHERE a.kind = 'codex' AND a.platform = 'macos'
           AND r.root_identity = ? AND r.source = 'manual'",
    )
    .bind(&root.identity)
    .fetch_optional(&mut *tx)
    .await?;
    let agent_id = if let Some(id) = existing {
        id
    } else {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO sh_agents (id, kind, platform, detection_status)
             VALUES (?, 'codex', 'macos', 'unknown')",
        )
        .bind(&id)
        .execute(&mut *tx)
        .await?;
        id
    };
    let result: CodexRoot = sqlx::query_as(
        "INSERT INTO sh_agent_roots (id, agent_id, display_path, canonical_path, root_identity,
            source, status, evidence, adapter_version, verified_at)
         VALUES (?, ?, ?, ?, ?, 'manual', 'candidate', 'directory_readable', ?, ?)
         ON CONFLICT (agent_id, root_identity) DO UPDATE SET
            display_path = excluded.display_path, canonical_path = excluded.canonical_path,
            status = excluded.status, evidence = excluded.evidence,
            adapter_version = excluded.adapter_version, verified_at = excluded.verified_at
         RETURNING id, ? AS workspace_id, agent_id, canonical_path, root_identity, status, evidence, adapter_version, verified_at",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&agent_id)
    .bind(&root.display_path)
    .bind(canonical_path)
    .bind(&root.identity)
    .bind(ADAPTER_VERSION)
    .bind(verified_at)
    .bind(GLOBAL_WORKSPACE)
    .fetch_one(&mut *tx)
    .await?;
    insert_association(&mut tx, GLOBAL_WORKSPACE, &result.id).await?;
    tx.commit().await?;
    Ok(Some(result))
}
