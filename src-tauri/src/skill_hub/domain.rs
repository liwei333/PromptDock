use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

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
    pub snapshot_created_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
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
pub struct PendingSkillRestore {
    pub operation_id: String,
    pub before_revision_id: String,
    pub target_revision_id: String,
    pub rollback_requested: bool,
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
    pub can_create_snapshot: bool,
    pub pending_restore: Option<PendingSkillRestore>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportClassification {
    New,
    DuplicateContent,
    NameConflict,
    FolderConflict,
    AlreadyManaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSourceSummary {
    pub display_path: String,
    pub canonical_path: String,
    pub identity: String,
    pub folder: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub manifest_hash: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub files: Vec<SkillFile>,
    pub metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportTargetSummary {
    pub proposed_folder: String,
    pub existing_skill_id: Option<String>,
    pub existing_folder: Option<String>,
    pub existing_manifest_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOwnership {
    pub source: String,
    pub target: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDiffEntry {
    pub relative_path: String,
    pub source_sha256: Option<String>,
    pub target_sha256: Option<String>,
    pub source_size_bytes: Option<i64>,
    pub target_size_bytes: Option<i64>,
    pub source_executable: Option<bool>,
    pub target_executable: Option<bool>,
    pub source_kind: Option<String>,
    pub target_kind: Option<String>,
    pub source_previewable: Option<bool>,
    pub target_previewable: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDiff {
    pub added: Vec<ImportDiffEntry>,
    pub modified: Vec<ImportDiffEntry>,
    pub removed: Vec<ImportDiffEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewPlanCore {
    pub plan_hash: String,
    pub source: ImportSourceSummary,
    pub classification: ImportClassification,
    pub target: ImportTargetSummary,
    pub ownership: ImportOwnership,
    pub diff: ImportDiff,
    pub warnings: Vec<String>,
    pub library_id: String,
    pub library_identity: String,
    pub baseline_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportOperationKind {
    Import,
}

impl ImportOperationKind {
    pub fn as_str(self) -> &'static str {
        "import"
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "import" => Ok(Self::Import),
            _ => Err(AppError::skill_hub(
                "DATABASE_ERROR",
                "导入操作索引包含未知类型",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportOperationState {
    Prepared,
    BackedUp,
    Staged,
    Switching,
    FsVerified,
    DbCommitted,
    CleanupDone,
    RecoveryRequired,
    Failed,
    Cancelled,
}

impl ImportOperationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::BackedUp => "backed_up",
            Self::Staged => "staged",
            Self::Switching => "switching",
            Self::FsVerified => "fs_verified",
            Self::DbCommitted => "db_committed",
            Self::CleanupDone => "cleanup_done",
            Self::RecoveryRequired => "recovery_required",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Result<Self, AppError> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "backed_up" => Ok(Self::BackedUp),
            "staged" => Ok(Self::Staged),
            "switching" => Ok(Self::Switching),
            "fs_verified" => Ok(Self::FsVerified),
            "db_committed" => Ok(Self::DbCommitted),
            "cleanup_done" => Ok(Self::CleanupDone),
            "recovery_required" => Ok(Self::RecoveryRequired),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(AppError::skill_hub(
                "DATABASE_ERROR",
                "导入操作索引包含未知状态",
            )),
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::CleanupDone | Self::Failed | Self::Cancelled)
    }

    pub(crate) fn permits(self, next: Self, recovery_from_state: Option<Self>) -> bool {
        if matches!(next, Self::Failed | Self::Cancelled) {
            return !self.is_terminal();
        }
        if next == Self::RecoveryRequired {
            return matches!(
                self,
                Self::Prepared
                    | Self::BackedUp
                    | Self::Staged
                    | Self::Switching
                    | Self::FsVerified
                    | Self::DbCommitted
            );
        }
        match self {
            Self::Prepared => next == Self::BackedUp,
            Self::BackedUp => next == Self::Staged,
            Self::Staged => next == Self::Switching,
            Self::Switching => next == Self::FsVerified,
            Self::FsVerified => next == Self::DbCommitted,
            Self::DbCommitted => next == Self::CleanupDone,
            Self::RecoveryRequired => recovery_from_state == Some(next),
            Self::CleanupDone | Self::Failed | Self::Cancelled => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationBinding {
    pub plan_hash: String,
    pub source_identity: String,
    pub source_manifest_hash: String,
    pub source_manifest: Value,
    pub library_id: String,
    pub library_identity: String,
    pub baseline_identity: String,
    pub baseline_hash: String,
    pub baseline_manifest: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewImportOperation {
    pub id: String,
    pub idempotency_key: String,
    pub binding: ImportOperationBinding,
    pub recovery_metadata: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationFailure {
    pub code: String,
    pub safe_summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationTransition {
    pub expected_state: ImportOperationState,
    pub next_state: ImportOperationState,
    pub recovery_metadata: Value,
    pub failure: Option<ImportOperationFailure>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperation {
    pub id: String,
    pub kind: ImportOperationKind,
    pub idempotency_key: String,
    pub binding: ImportOperationBinding,
    pub recovery_metadata: Value,
    pub state: ImportOperationState,
    pub recovery_from_state: Option<ImportOperationState>,
    pub error_code: Option<String>,
    pub error_summary: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationCreateOutcome {
    pub operation: ImportOperation,
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOperationEvent {
    pub id: String,
    pub operation_id: String,
    pub sequence: i64,
    pub from_state: Option<ImportOperationState>,
    pub to_state: ImportOperationState,
    pub code: String,
    pub safe_detail: Value,
    pub occurred_at: i64,
}

impl NewImportOperation {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        if Uuid::parse_str(&self.id).is_err() {
            return Err(invalid_import_operation("导入操作 ID 无效"));
        }
        validate_import_idempotency_key(&self.idempotency_key)?;
        self.binding.validate()?;
        validate_json_object(&self.recovery_metadata, "恢复元数据")
    }
}

impl ImportOperationBinding {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        validate_sha256(&self.plan_hash, "预览计划哈希")?;
        validate_non_empty(&self.source_identity, 512, "来源身份")?;
        validate_sha256(&self.source_manifest_hash, "来源 manifest 哈希")?;
        validate_json_object(&self.source_manifest, "来源 manifest")?;
        validate_non_empty(&self.library_id, 256, "中央库 ID")?;
        validate_non_empty(&self.library_identity, 512, "中央库身份")?;
        validate_non_empty(&self.baseline_identity, 512, "基线身份")?;
        validate_sha256(&self.baseline_hash, "基线哈希")?;
        validate_json_object(&self.baseline_manifest, "基线 manifest")
    }
}

impl ImportOperationFailure {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        if self.code.is_empty()
            || self.code.len() > 64
            || !self
                .code
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(invalid_import_operation("错误码无效"));
        }
        validate_non_empty(&self.safe_summary, 512, "安全错误摘要")?;
        if contains_sensitive_absolute_path(&self.safe_summary) {
            return Err(invalid_import_operation("安全错误摘要不得包含绝对路径"));
        }
        Ok(())
    }
}

impl ImportOperationTransition {
    pub(crate) fn validate(&self) -> Result<(), AppError> {
        validate_json_object(&self.recovery_metadata, "恢复元数据")?;
        let requires_failure = matches!(
            self.next_state,
            ImportOperationState::RecoveryRequired | ImportOperationState::Failed
        );
        match (&self.failure, requires_failure) {
            (Some(failure), true) => failure.validate(),
            (None, false) => Ok(()),
            (None, true) => Err(invalid_import_operation("目标状态缺少安全错误摘要")),
            (Some(_), false) => Err(invalid_import_operation("目标状态不接受错误摘要")),
        }
    }
}

fn validate_sha256(value: &str, label: &str) -> Result<(), AppError> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(invalid_import_operation(format!("{label}无效")))
    }
}

fn validate_non_empty(value: &str, max_len: usize, label: &str) -> Result<(), AppError> {
    let length = value.trim().chars().count();
    if (1..=max_len).contains(&length) {
        Ok(())
    } else {
        Err(invalid_import_operation(format!("{label}无效")))
    }
}

pub(crate) fn validate_import_idempotency_key(value: &str) -> Result<(), AppError> {
    let length = value.trim().chars().count();
    if !value.contains('\0') && (1..=256).contains(&length) {
        Ok(())
    } else {
        Err(invalid_import_operation("导入操作幂等键无效"))
    }
}

fn validate_json_object(value: &Value, label: &str) -> Result<(), AppError> {
    if !value.is_object() {
        return Err(invalid_import_operation(format!("{label}必须是 JSON 对象")));
    }
    let size = serde_json::to_vec(value)?.len();
    if size > 1_048_576 {
        return Err(invalid_import_operation(format!("{label}超过大小限制")));
    }
    Ok(())
}

fn contains_sensitive_absolute_path(value: &str) -> bool {
    value.contains('/') || value.contains('\\')
}

fn invalid_import_operation(message: impl Into<String>) -> AppError {
    AppError::skill_hub("IMPORT_OPERATION_INVALID", message)
}

#[derive(Debug, Clone)]
pub(crate) struct ImportBaselineSkill {
    pub id: String,
    pub folder: String,
    pub name: Option<String>,
    pub manifest_hash: Option<String>,
    pub files: Vec<SkillFile>,
}

#[derive(Debug, Clone)]
pub(crate) struct ImportBaseline {
    pub library: SkillLibrary,
    pub skills: Vec<ImportBaselineSkill>,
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
    pub directory_identity: Option<String>,
    pub snapshot: Option<StableSnapshot>,
    pub parsed: Option<ParsedFrontmatter>,
    pub status: SkillStatus,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelocationPlan {
    pub library_id: String,
    pub original_path: String,
    pub destination_parent: String,
    pub destination_path: String,
    pub plan_hash: String,
    pub(super) identity: String,
    pub(super) original_parent_identity: String,
    pub(super) destination_parent_identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cross_volume: Option<CrossVolumeRelocation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CrossVolumeRelocation {
    pub(super) file_count: u64,
    pub(super) directory_count: u64,
    pub(super) total_bytes: u64,
    pub(super) content_sha256: String,
    pub(super) source_sha256: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingRelocation {
    pub id: String,
    pub rollback_requested: bool,
    #[serde(flatten)]
    pub plan: RelocationPlan,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Settlement {
    Resume,
    Cancel,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelocationStatus {
    pub supported: bool,
    pub pending: Option<PendingRelocation>,
}
