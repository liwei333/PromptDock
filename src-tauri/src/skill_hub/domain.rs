use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::errors::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryStatus {
    Ready,
    Missing,
    PermissionDenied,
    Error,
    Scanning,
}

impl LibraryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Missing => "missing",
            Self::PermissionDenied => "permission_denied",
            Self::Error => "error",
            Self::Scanning => "scanning",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "ready" => Ok(Self::Ready),
            "missing" => Ok(Self::Missing),
            "permission_denied" => Ok(Self::PermissionDenied),
            "error" => Ok(Self::Error),
            "scanning" => Ok(Self::Scanning),
            _ => Err(AppError::skill_hub(
                "DATABASE_ERROR",
                "中央库状态索引包含未知值",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillStatus {
    Valid,
    Invalid,
    Conflict,
    Missing,
    Updating,
}

impl SkillStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::Conflict => "conflict",
            Self::Missing => "missing",
            Self::Updating => "updating",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "valid" => Ok(Self::Valid),
            "invalid" => Ok(Self::Invalid),
            "conflict" => Ok(Self::Conflict),
            "missing" => Ok(Self::Missing),
            "updating" => Ok(Self::Updating),
            _ => Err(AppError::skill_hub(
                "DATABASE_ERROR",
                "Skill 状态索引包含未知值",
            )),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillListQuery {
    pub keyword: Option<String>,
    pub statuses: Option<Vec<SkillStatus>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillLibrary {
    pub id: String,
    pub display_path: String,
    pub canonical_path: String,
    pub identity: String,
    pub status: LibraryStatus,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub validated_at: i64,
    pub last_successful_scan_at: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub id: String,
    pub folder: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: SkillStatus,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub current_revision_id: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRevision {
    pub id: String,
    pub manifest_hash: String,
    pub origin: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFile {
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub executable: bool,
    pub kind: String,
    pub previewable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDetail {
    pub id: String,
    pub library_id: String,
    pub folder: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub metadata: Value,
    pub status: SkillStatus,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub current_revision_id: Option<String>,
    pub current_manifest_hash: Option<String>,
    pub current_files: Vec<SkillFile>,
    pub revisions: Vec<SkillRevision>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillScanReport {
    pub job_id: String,
    pub valid_count: usize,
    pub invalid_count: usize,
    pub conflict_count: usize,
    pub missing_count: usize,
    pub updating_count: usize,
    pub excluded_count: usize,
    pub changed_count: usize,
    pub unchanged_count: usize,
    pub scanned_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFilePreview {
    pub skill_id: String,
    pub relative_path: String,
    pub sha256: String,
    pub size_bytes: i64,
    pub content: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedFrontmatter {
    pub name: String,
    pub description: String,
    pub metadata: Value,
}

#[derive(Debug, Clone)]
pub(crate) struct StableSnapshot {
    pub frontmatter: ParsedFrontmatter,
    pub manifest_hash: String,
    pub manifest_json: String,
    pub files: Vec<SkillFile>,
    pub excluded_count: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct CandidateScan {
    pub folder: String,
    pub snapshot: Option<StableSnapshot>,
    pub parsed: Option<ParsedFrontmatter>,
    pub status: SkillStatus,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}
