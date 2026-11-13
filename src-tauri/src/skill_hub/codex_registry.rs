use serde::Serialize;
use sqlx::SqlitePool;

use crate::domain::errors::AppError;

#[derive(Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct CodexRoot {
    pub agent_id: String,
    pub canonical_path: String,
    pub root_identity: String,
    pub status: String,
    pub evidence: String,
    pub adapter_version: i64,
    pub verified_at: i64,
}

const CODEX_ROOTS: &str = "SELECT r.agent_id, r.canonical_path, r.root_identity, r.status,
    r.evidence, r.adapter_version, r.verified_at FROM sh_agent_roots r
    JOIN sh_agents a ON a.id = r.agent_id WHERE a.kind = 'codex' AND a.platform = 'macos'";

pub async fn list(pool: &SqlitePool) -> Result<Vec<CodexRoot>, AppError> {
    Ok(sqlx::query_as(&format!(
        "{CODEX_ROOTS} ORDER BY r.verified_at DESC, r.agent_id"
    ))
    .fetch_all(pool)
    .await?)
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
    let path = path
        .into_os_string()
        .into_string()
        .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", "候选目录路径无法用 Unicode 表示"))?;
    let root = tauri::async_runtime::spawn_blocking(move || {
        super::security::validate_directory_root(path, "Codex 候选目录")
    })
    .await
    .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", "候选目录验证未完成"))??;
    let canonical_path = root.canonical_path.to_str().ok_or_else(|| {
        AppError::skill_hub("ROOT_UNVERIFIED", "候选目录的规范路径无法用 Unicode 表示")
    })?;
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
    let result = sqlx::query_as(
        "INSERT INTO sh_agent_roots (id, agent_id, display_path, canonical_path, root_identity,
            source, status, evidence, adapter_version, verified_at)
         VALUES (?, ?, ?, ?, ?, 'manual', 'candidate', 'directory_readable', ?, ?)
         ON CONFLICT (agent_id, root_identity) DO UPDATE SET
            display_path = excluded.display_path, canonical_path = excluded.canonical_path,
            status = excluded.status, evidence = excluded.evidence,
            adapter_version = excluded.adapter_version, verified_at = excluded.verified_at
         RETURNING agent_id, canonical_path, root_identity, status, evidence, adapter_version, verified_at",
    )
    .bind(Uuid::new_v4().to_string())
    .bind(&agent_id)
    .bind(&root.display_path)
    .bind(canonical_path)
    .bind(&root.identity)
    .bind(ADAPTER_VERSION)
    .bind(verified_at)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(result))
}
