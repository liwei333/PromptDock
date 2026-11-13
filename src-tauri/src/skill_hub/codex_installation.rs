use serde::Serialize;
use sqlx::SqlitePool;

use crate::domain::errors::AppError;

#[cfg(target_os = "macos")]
mod macos;

#[derive(Debug, PartialEq, Eq, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct CodexInstallation {
    pub agent_id: String,
    pub selected_path: String,
    pub canonical_path: Option<String>,
    pub bundle_identity: Option<String>,
    pub executable_identity: Option<String>,
    pub status: String,
    pub evidence: String,
    pub version: Option<String>,
    pub version_evidence: Option<String>,
    pub adapter_version: i64,
    pub verified_at: i64,
}

pub async fn list_installations(pool: &SqlitePool) -> Result<Vec<CodexInstallation>, AppError> {
    Ok(
        sqlx::query_as("SELECT * FROM sh_codex_installation_checks ORDER BY agent_id")
            .fetch_all(pool)
            .await?,
    )
}

#[cfg(target_os = "macos")]
pub async fn verify_selection(
    pool: &SqlitePool,
    agent_id: &str,
    selected: Option<std::path::PathBuf>,
) -> Result<Option<CodexInstallation>, AppError> {
    let Some(path) = selected else {
        return Ok(None);
    };
    let valid: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_agents a JOIN sh_agent_roots r ON r.agent_id = a.id
          WHERE a.id = ? AND a.kind = 'codex' AND a.platform = 'macos')",
    )
    .bind(agent_id)
    .fetch_one(pool)
    .await?;
    if !valid {
        return Err(AppError::skill_hub(
            "CODEX_AGENT_INVALID",
            "请选择已登记的 Codex 实例",
        ));
    }

    let mut check = CodexInstallation {
        agent_id: agent_id.to_owned(),
        selected_path: path.to_string_lossy().into_owned(),
        canonical_path: None,
        bundle_identity: None,
        executable_identity: None,
        status: "failed".into(),
        evidence: "probe_interrupted".into(),
        version: None,
        version_evidence: None,
        adapter_version: 1,
        verified_at: 0,
    };
    if let Ok(probe) = tauri::async_runtime::spawn_blocking(move || macos::inspect(&path)).await {
        check.canonical_path = probe.canonical_path;
        match probe.result {
            Ok(evidence) => {
                check.status = "supported".into();
                check.evidence = "apple_developer_id:com.openai.codex:2DC432GLL2".into();
                check.bundle_identity = Some(evidence.bundle_identity);
                check.executable_identity = Some(evidence.executable_identity);
                check.version_evidence = Some(
                    if evidence.version.is_some() {
                        "signed_info_plist:CFBundleShortVersionString"
                    } else {
                        "signed_info_plist:CFBundleShortVersionString_unavailable"
                    }
                    .into(),
                );
                check.version = evidence.version;
            }
            Err((status, evidence)) => {
                check.status = status.into();
                check.evidence = evidence;
            }
        }
    }
    check.verified_at = chrono::Utc::now().timestamp_millis();
    sqlx::query(
        "INSERT INTO sh_codex_installation_checks VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (agent_id) DO UPDATE SET
           selected_path = excluded.selected_path, canonical_path = excluded.canonical_path,
           bundle_identity = excluded.bundle_identity, executable_identity = excluded.executable_identity,
           status = excluded.status, evidence = excluded.evidence, version = excluded.version,
           version_evidence = excluded.version_evidence, adapter_version = excluded.adapter_version,
           verified_at = excluded.verified_at",
    )
    .bind(&check.agent_id)
    .bind(&check.selected_path)
    .bind(&check.canonical_path)
    .bind(&check.bundle_identity)
    .bind(&check.executable_identity)
    .bind(&check.status)
    .bind(&check.evidence)
    .bind(&check.version)
    .bind(&check.version_evidence)
    .bind(check.adapter_version)
    .bind(check.verified_at)
    .execute(pool)
    .await?;
    Ok(Some(check))
}
