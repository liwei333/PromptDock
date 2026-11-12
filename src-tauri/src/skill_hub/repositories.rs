use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::domain::{
    CandidateScan, ImportBaseline, ImportBaselineSkill, ImportOperation, ImportOperationBinding,
    ImportOperationCreateOutcome, ImportOperationEvent, ImportOperationFailure,
    ImportOperationKind, ImportOperationState, ImportOperationTransition, LibraryStatus,
    NewImportOperation, PendingSkillRestore, SkillDetail, SkillFile, SkillLibrary, SkillListQuery,
    SkillRevision, SkillScanReport, SkillStatus, SkillSummary, StableSnapshot,
};

#[derive(Clone)]
pub struct SkillHubRepository {
    pool: SqlitePool,
}

impl SkillHubRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn create_import_operation(
        &self,
        request: NewImportOperation,
    ) -> Result<ImportOperationCreateOutcome, AppError> {
        self.create_import_operation_bound(request, None).await
    }

    #[cfg(target_os = "macos")]
    pub(super) async fn create_migration_import_operation(
        &self,
        request: NewImportOperation,
        migration_hash: &str,
    ) -> Result<ImportOperationCreateOutcome, AppError> {
        self.create_import_operation_bound(request, Some(migration_hash))
            .await
    }

    async fn create_import_operation_bound(
        &self,
        request: NewImportOperation,
        migration_hash: Option<&str>,
    ) -> Result<ImportOperationCreateOutcome, AppError> {
        request.validate()?;
        let now = Utc::now().timestamp_millis();
        let source_manifest_json = serde_json::to_string(&request.binding.source_manifest)?;
        let baseline_manifest_json = serde_json::to_string(&request.binding.baseline_manifest)?;
        let recovery_metadata_json = serde_json::to_string(&request.recovery_metadata)?;
        let mut transaction = if migration_hash.is_some() {
            self.pool.begin_with("BEGIN IMMEDIATE").await?
        } else {
            self.pool.begin().await?
        };
        if let Some(hash) = migration_hash {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM sh_skill_migrations
                 WHERE id = ? AND plan_hash = ? AND state = 'approved' AND ended_at IS NULL)",
            )
            .bind(&request.id)
            .bind(hash)
            .fetch_one(&mut *transaction)
            .await?;
            if !active {
                return Err(AppError::skill_hub(
                    "MIGRATION_CONFLICT",
                    "迁移批准已变化，请重新预览",
                ));
            }
        }
        let insert = sqlx::query(
            "INSERT INTO sh_import_operations (id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, created_at, updated_at) VALUES (?, 'import', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'prepared', ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(&request.id)
        .bind(&request.idempotency_key)
        .bind(&request.binding.plan_hash)
        .bind(&request.binding.source_identity)
        .bind(&request.binding.source_manifest_hash)
        .bind(source_manifest_json)
        .bind(&request.binding.library_id)
        .bind(&request.binding.library_identity)
        .bind(&request.binding.baseline_identity)
        .bind(&request.binding.baseline_hash)
        .bind(baseline_manifest_json)
        .bind(recovery_metadata_json)
        .bind(now)
        .bind(now)
        .execute(&mut *transaction)
        .await
        .map_err(|_| {
            AppError::skill_hub(
                "IMPORT_OPERATION_INVALID",
                "导入操作绑定无法持久化，请检查中央库与绑定约束",
            )
        })?;

        if insert.rows_affected() == 0 {
            let existing_row = sqlx::query(IMPORT_OPERATION_SELECT_BY_IDEMPOTENCY_KEY)
                .bind(&request.idempotency_key)
                .fetch_optional(&mut *transaction)
                .await?;
            let Some(existing_row) = existing_row else {
                return Err(AppError::skill_hub(
                    "IMPORT_OPERATION_CONFLICT",
                    "导入操作 ID 已被其他幂等请求占用",
                ));
            };
            let existing = map_import_operation(&existing_row)?;
            if existing.binding != request.binding {
                return Err(AppError::skill_hub(
                    "IMPORT_OPERATION_CONFLICT",
                    "幂等键已绑定到不同的导入计划",
                ));
            }
            if existing.id != request.id
                && sqlx::query_scalar::<_, String>(
                    "SELECT id FROM sh_import_operations WHERE id = ? LIMIT 1",
                )
                .bind(&request.id)
                .fetch_optional(&mut *transaction)
                .await?
                .is_some()
            {
                return Err(AppError::skill_hub(
                    "IMPORT_OPERATION_CONFLICT",
                    "导入操作 ID 已被其他幂等请求占用",
                ));
            }
            transaction.commit().await?;
            return Ok(ImportOperationCreateOutcome {
                operation: existing,
                created: false,
            });
        }

        insert_import_operation_event(
            &mut transaction,
            &request.id,
            0,
            None,
            ImportOperationState::Prepared,
            "IMPORT_PREPARED",
            &json!({}),
            now,
        )
        .await?;
        let operation_row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
            .bind(&request.id)
            .fetch_one(&mut *transaction)
            .await?;
        let operation = map_import_operation(&operation_row)?;
        transaction.commit().await?;
        Ok(ImportOperationCreateOutcome {
            operation,
            created: true,
        })
    }

    pub async fn get_import_operation(
        &self,
        operation_id: &str,
    ) -> Result<Option<ImportOperation>, AppError> {
        read_import_operation(&self.pool, operation_id).await
    }

    pub async fn find_import_operation_by_idempotency_key(
        &self,
        idempotency_key: &str,
    ) -> Result<Option<ImportOperation>, AppError> {
        let row = sqlx::query(IMPORT_OPERATION_SELECT_BY_IDEMPOTENCY_KEY)
            .bind(idempotency_key)
            .fetch_optional(&self.pool)
            .await?;
        row.as_ref().map(map_import_operation).transpose()
    }

    pub(crate) async fn interrupted_import_ids(&self) -> Result<Vec<Option<String>>, AppError> {
        let rows = sqlx::query(
            "SELECT id FROM sh_import_operations
             WHERE state IN ('switching', 'fs_verified', 'db_committed')
             ORDER BY created_at, id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(|row| row.try_get("id").ok()).collect())
    }

    pub(crate) async fn require_import_recovery_review(
        &self,
        observed: &ImportOperation,
        failure: ImportOperationFailure,
    ) -> Result<bool, AppError> {
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
            .bind(&observed.id)
            .fetch_optional(&mut *transaction)
            .await?;
        let current = row.as_ref().map(map_import_operation).transpose()?;
        if current.as_ref() != Some(observed) {
            return Ok(false);
        }
        transition_import_operation_in(
            &mut transaction,
            &observed.id,
            ImportOperationTransition {
                expected_state: observed.state,
                next_state: ImportOperationState::RecoveryRequired,
                recovery_metadata: observed.recovery_metadata.clone(),
                failure: Some(failure),
            },
        )
        .await?;
        transaction.commit().await?;
        Ok(true)
    }

    pub async fn transition_import_operation(
        &self,
        operation_id: &str,
        request: ImportOperationTransition,
    ) -> Result<ImportOperation, AppError> {
        let mut transaction = self.pool.begin().await?;
        let updated =
            transition_import_operation_in(&mut transaction, operation_id, request).await?;
        transaction.commit().await?;
        Ok(updated)
    }

    pub(crate) async fn verify_committed_import_index(
        &self,
        operation: &ImportOperation,
        folder: &str,
        snapshot: &StableSnapshot,
    ) -> Result<(), AppError> {
        let mut transaction = self.pool.begin().await?;
        require_committed_index(&mut transaction, operation, folder, snapshot).await?;
        transaction.commit().await?;
        Ok(())
    }

    pub(crate) async fn finalize_import_operation(
        &self,
        expected: &ImportOperation,
        folder: &str,
        snapshot: &StableSnapshot,
        recovery_metadata: Value,
        verify_unchanged: impl FnOnce() -> Result<(), AppError> + Send + 'static,
    ) -> Result<ImportOperation, AppError> {
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
            .bind(&expected.id)
            .fetch_optional(&mut *transaction)
            .await?
            .ok_or_else(import_index_conflict)?;
        let current = map_import_operation(&row)?;
        if current.binding != expected.binding || current.recovery_from_state.is_some() {
            return Err(import_index_conflict());
        }
        require_committed_index(&mut transaction, &current, folder, snapshot).await?;
        let updated = match current.state {
            ImportOperationState::DbCommitted if current == *expected => {
                transition_import_operation_in(
                    &mut transaction,
                    &expected.id,
                    ImportOperationTransition {
                        expected_state: ImportOperationState::DbCommitted,
                        next_state: ImportOperationState::CleanupDone,
                        recovery_metadata,
                        failure: None,
                    },
                )
                .await?
            }
            ImportOperationState::CleanupDone if current.recovery_metadata == recovery_metadata => {
                let count: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM sh_import_operation_events WHERE operation_id = ?
                     AND from_state = 'db_committed' AND to_state = 'cleanup_done'
                     AND code = 'IMPORT_CLEANUP_DONE' AND occurred_at = ?",
                )
                .bind(&current.id)
                .bind(current.updated_at)
                .fetch_one(&mut *transaction)
                .await?;
                if count != 1 {
                    return Err(import_index_conflict());
                }
                current
            }
            _ => return Err(import_index_conflict()),
        };
        tokio::task::spawn_blocking(verify_unchanged)
            .await
            .map_err(|_| import_index_conflict())??;
        transaction.commit().await?;
        Ok(updated)
    }

    pub(crate) async fn commit_verified_import(
        &self,
        expected: &ImportOperation,
        folder: &str,
        snapshot: &StableSnapshot,
        verify_unchanged: impl FnOnce() -> Result<(), AppError> + Send + 'static,
    ) -> Result<ImportOperation, AppError> {
        if !matches!(
            expected.state,
            ImportOperationState::FsVerified | ImportOperationState::DbCommitted
        ) || snapshot.manifest_hash != expected.binding.source_manifest_hash
        {
            return Err(import_index_conflict());
        }
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
            .bind(&expected.id)
            .fetch_optional(&mut *transaction)
            .await?
            .ok_or_else(import_index_conflict)?;
        let current = map_import_operation(&row)?;
        let library_id = &expected.binding.library_id;
        let active: Option<String> = sqlx::query_scalar(
            "SELECT id FROM sh_libraries WHERE id = ? AND identity = ? AND active = 1",
        )
        .bind(library_id)
        .bind(&expected.binding.library_identity)
        .fetch_optional(&mut *transaction)
        .await?;
        if active.is_none()
            || current.binding != expected.binding
            || current.recovery_from_state.is_some()
        {
            return Err(import_index_conflict());
        }
        let mut recovery = expected.recovery_metadata.clone();
        recovery["lastCompletedState"] = "db_committed".into();
        let skill_id = indexed_skill_id(library_id, folder);
        let frontmatter = snapshot.frontmatter.metadata.to_string();
        if current.state == ImportOperationState::DbCommitted {
            if current.recovery_metadata != recovery {
                return Err(import_index_conflict());
            }
            require_committed_index(&mut transaction, &current, folder, snapshot).await?;
            tokio::task::spawn_blocking(verify_unchanged)
                .await
                .map_err(|_| import_index_conflict())??;
            transaction.commit().await?;
            return Ok(current);
        }
        if current != *expected || current.state != ImportOperationState::FsVerified {
            return Err(import_index_conflict());
        }
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sh_skills WHERE library_id = ? AND status != 'missing' AND name IS NOT NULL",
        )
        .bind(library_id)
        .fetch_all(&mut *transaction)
        .await?;
        let name = snapshot.frontmatter.name.to_lowercase();
        if names.iter().any(|existing| existing.to_lowercase() == name) {
            return Err(import_index_conflict());
        }
        let now = Utc::now().timestamp_millis();
        let insert = sqlx::query(
            "INSERT INTO sh_skills (id, library_id, folder, name, description, metadata_json, status, first_seen_at, last_seen_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, 'valid', ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(&skill_id).bind(library_id).bind(folder)
        .bind(&snapshot.frontmatter.name).bind(&snapshot.frontmatter.description).bind(&frontmatter)
        .bind(now).bind(now).bind(now).execute(&mut *transaction).await?;
        if insert.rows_affected() != 1 {
            return Err(import_index_conflict());
        }
        let revision_id = Uuid::new_v4().to_string();
        let revision = sqlx::query(
            "INSERT INTO sh_skill_revisions (id, skill_id, manifest_hash, manifest_json, frontmatter_json, origin, created_at)
             VALUES (?, ?, ?, ?, ?, 'scan', ?)",
        )
        .bind(&revision_id).bind(&skill_id).bind(&snapshot.manifest_hash)
        .bind(&snapshot.manifest_json).bind(&frontmatter).bind(now)
        .execute(&mut *transaction).await?;
        if revision.rows_affected() != 1 {
            return Err(import_index_conflict());
        }
        for file in &snapshot.files {
            let inserted = sqlx::query("INSERT INTO sh_skill_files (revision_id, relative_path, sha256, size_bytes, executable, kind, previewable) VALUES (?, ?, ?, ?, ?, ?, ?)")
                .bind(&revision_id).bind(&file.relative_path).bind(&file.sha256).bind(file.size_bytes)
                .bind(file.executable).bind(&file.kind).bind(file.previewable)
                .execute(&mut *transaction).await?;
            if inserted.rows_affected() != 1 {
                return Err(import_index_conflict());
            }
        }
        let indexed = sqlx::query("UPDATE sh_skills SET current_revision_id = ? WHERE id = ?")
            .bind(&revision_id)
            .bind(&skill_id)
            .execute(&mut *transaction)
            .await?;
        if indexed.rows_affected() != 1 {
            return Err(import_index_conflict());
        }
        let updated = transition_import_operation_in(
            &mut transaction,
            &expected.id,
            ImportOperationTransition {
                expected_state: ImportOperationState::FsVerified,
                next_state: ImportOperationState::DbCommitted,
                recovery_metadata: recovery,
                failure: None,
            },
        )
        .await?;
        // Full content hashing ran before the transaction. Only recheck the
        // captured metadata now, after acquiring the SQLite writer lock.
        tokio::task::spawn_blocking(verify_unchanged)
            .await
            .map_err(|_| import_index_conflict())??;
        transaction.commit().await?;
        Ok(updated)
    }

    pub async fn list_import_operation_events(
        &self,
        operation_id: &str,
    ) -> Result<Vec<ImportOperationEvent>, AppError> {
        let rows = sqlx::query(
            "SELECT id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at FROM sh_import_operation_events WHERE operation_id = ? ORDER BY sequence ASC",
        )
        .bind(operation_id)
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(map_import_operation_event).collect()
    }

    pub async fn get_library(&self) -> Result<Option<SkillLibrary>, AppError> {
        let row = sqlx::query(
            "SELECT id, display_path, canonical_path, identity, status, error_code, error_message, validated_at, last_successful_scan_at, updated_at FROM sh_libraries WHERE active = 1 LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        row.as_ref().map(map_library).transpose()
    }

    pub(crate) async fn import_baseline(&self) -> Result<ImportBaseline, AppError> {
        let mut transaction = self.pool.begin().await?;
        let library_row = sqlx::query(
            "SELECT id, display_path, canonical_path, identity, status, error_code, error_message, validated_at, last_successful_scan_at, updated_at FROM sh_libraries WHERE active = 1 LIMIT 1",
        )
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or_else(|| AppError::skill_hub("ROOT_UNVERIFIED", "尚未配置中央库"))?;
        let library = map_library(&library_row)?;
        let rows = sqlx::query(
            "SELECT s.id, s.folder, s.name, r.manifest_hash, f.relative_path, f.sha256, f.size_bytes, f.executable, f.kind, f.previewable FROM sh_skills s LEFT JOIN sh_skill_revisions r ON r.id = s.current_revision_id LEFT JOIN sh_skill_files f ON f.revision_id = s.current_revision_id WHERE s.library_id = ? ORDER BY s.id, f.relative_path",
        )
        .bind(&library.id)
        .fetch_all(&mut *transaction)
        .await?;
        transaction.commit().await?;

        let mut skills = BTreeMap::<String, ImportBaselineSkill>::new();
        for row in rows {
            let id: String = row.get("id");
            if !skills.contains_key(&id) {
                skills.insert(
                    id.clone(),
                    ImportBaselineSkill {
                        id: id.clone(),
                        folder: row.get("folder"),
                        name: row.get("name"),
                        manifest_hash: row.get("manifest_hash"),
                        files: Vec::new(),
                    },
                );
            }
            if let Some(relative_path) = row.get::<Option<String>, _>("relative_path") {
                skills
                    .get_mut(&id)
                    .expect("baseline skill inserted")
                    .files
                    .push(SkillFile {
                        relative_path,
                        sha256: row.get("sha256"),
                        size_bytes: row.get("size_bytes"),
                        executable: row.get("executable"),
                        kind: row.get("kind"),
                        previewable: row.get("previewable"),
                    });
            }
        }
        Ok(ImportBaseline {
            library,
            skills: skills.into_values().collect(),
        })
    }

    pub async fn configure_library(
        &self,
        display_path: &str,
        canonical_path: &str,
        identity: &str,
    ) -> Result<SkillLibrary, AppError> {
        let now = Utc::now().timestamp_millis();
        let existing_id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM sh_libraries WHERE canonical_path = ? OR identity = ? LIMIT 1",
        )
        .bind(canonical_path)
        .bind(identity)
        .fetch_optional(&self.pool)
        .await?;
        let id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE sh_libraries SET active = 0, updated_at = ? WHERE active = 1")
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        sqlx::query(
            "INSERT INTO sh_libraries (id, display_path, canonical_path, identity, active, status, error_code, error_message, validated_at, created_at, updated_at) VALUES (?, ?, ?, ?, 1, 'ready', NULL, NULL, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET display_path = excluded.display_path, canonical_path = excluded.canonical_path, identity = excluded.identity, active = 1, status = 'ready', error_code = NULL, error_message = NULL, validated_at = excluded.validated_at, updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(display_path)
        .bind(canonical_path)
        .bind(identity)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        self.get_library()
            .await?
            .ok_or_else(|| AppError::skill_hub("DATABASE_ERROR", "中央库配置未能持久化"))
    }

    pub async fn set_library_status(
        &self,
        library_id: &str,
        status: LibraryStatus,
        error: Option<(&'static str, &str)>,
    ) -> Result<(), AppError> {
        let (code, message) = error
            .map(|(code, message)| (Some(code), Some(message)))
            .unwrap_or((None, None));
        sqlx::query(
            "UPDATE sh_libraries SET status = ?, error_code = ?, error_message = ?, updated_at = ? WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(code)
        .bind(message)
        .bind(Utc::now().timestamp_millis())
        .bind(library_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn start_configure_job(&self, input_hash: &str) -> Result<String, AppError> {
        self.start_operation_job(
            "configure",
            input_hash,
            "CONFIGURE_STARTED",
            "开始验证中央库",
        )
        .await
    }

    pub async fn complete_configure_job(&self, job_id: &str) -> Result<(), AppError> {
        let now = Utc::now().timestamp_millis();
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE sh_operation_jobs SET state = 'completed', finished_at = ?, safe_summary = ? WHERE id = ?")
            .bind(now)
            .bind(json!({"configured": true}).to_string())
            .bind(job_id)
            .execute(&mut *transaction)
            .await?;
        insert_log(
            &mut transaction,
            job_id,
            1,
            "CONFIGURE_COMPLETED",
            "中央库配置完成",
            now,
        )
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn fail_configure_job(
        &self,
        job_id: &str,
        code: &'static str,
    ) -> Result<(), AppError> {
        let now = Utc::now().timestamp_millis();
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE sh_operation_jobs SET state = 'failed', finished_at = ?, safe_summary = ? WHERE id = ?")
            .bind(now)
            .bind(json!({"errorCode": code}).to_string())
            .bind(job_id)
            .execute(&mut *transaction)
            .await?;
        insert_log(&mut transaction, job_id, 1, code, "中央库配置验证失败", now).await?;
        transaction.commit().await?;
        Ok(())
    }

    async fn start_operation_job(
        &self,
        kind: &'static str,
        input_hash: &str,
        code: &'static str,
        detail: &'static str,
    ) -> Result<String, AppError> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp_millis();
        let mut transaction = self.pool.begin().await?;
        sqlx::query("INSERT INTO sh_operation_jobs (id, kind, state, input_hash, idempotency_key, started_at, safe_summary) VALUES (?, ?, 'running', ?, ?, ?, '{}')")
            .bind(&id)
            .bind(kind)
            .bind(input_hash)
            .bind(Uuid::new_v4().to_string())
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        insert_log(&mut transaction, &id, 0, code, detail, now).await?;
        transaction.commit().await?;
        Ok(id)
    }

    pub async fn start_scan_job(&self, input_hash: &str) -> Result<String, AppError> {
        self.start_operation_job("scan", input_hash, "SCAN_STARTED", "开始扫描中央库")
            .await
    }

    pub async fn fail_scan_job(
        &self,
        library_id: &str,
        job_id: &str,
        code: &'static str,
        message: &str,
    ) -> Result<(), AppError> {
        let now = Utc::now().timestamp_millis();
        let library_status = match code {
            "ENTRY_MISSING" => LibraryStatus::Missing,
            "PERMISSION_DENIED" => LibraryStatus::PermissionDenied,
            _ => LibraryStatus::Error,
        };
        let mut transaction = self.pool.begin().await?;
        sqlx::query("UPDATE sh_libraries SET status = ?, error_code = ?, error_message = ?, updated_at = ? WHERE id = ?")
            .bind(library_status.as_str())
            .bind(code)
            .bind(message)
            .bind(now)
            .bind(library_id)
            .execute(&mut *transaction)
            .await?;
        if code == "ENTRY_MISSING" {
            sqlx::query("UPDATE sh_skills SET status = 'missing', error_code = 'ENTRY_MISSING', error_message = 'Skill 或中央库目录已丢失', updated_at = ? WHERE library_id = ?")
                .bind(now)
                .bind(library_id)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("UPDATE sh_operation_jobs SET state = 'failed', finished_at = ?, safe_summary = ? WHERE id = ?")
            .bind(now)
            .bind(json!({"errorCode": code}).to_string())
            .bind(job_id)
            .execute(&mut *transaction)
            .await?;
        insert_log(&mut transaction, job_id, 1, code, message, now).await?;
        transaction.commit().await?;
        Ok(())
    }

    pub(crate) async fn commit_scan(
        &self,
        library_id: &str,
        job_id: &str,
        mut candidates: Vec<CandidateScan>,
        root_excluded_count: usize,
    ) -> Result<SkillScanReport, AppError> {
        let now = Utc::now().timestamp_millis();
        let mut transaction = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let pending = sqlx::query(
            "SELECT s.folder, s.name,
                    json_extract(o.intent_json, '$.liveIdentity') AS original_identity,
                    json_extract(o.intent_json, '$.candidateIdentity') AS candidate_identity
             FROM sh_skills s JOIN sh_skill_restore_operations o ON o.skill_id = s.id
             WHERE s.library_id = ? AND o.state = 'prepared'",
        )
        .bind(library_id)
        .fetch_all(&mut *transaction)
        .await?;
        let mut protected = HashMap::new();
        let mut protected_identities = HashSet::new();
        for row in pending {
            let folder: String = row.try_get("folder")?;
            let name: Option<String> = row.try_get("name")?;
            protected.insert(folder, name);
            // Broken intent rows still protect the indexed folder. A valid directory
            // identity additionally catches an owned directory renamed within the library.
            for column in ["original_identity", "candidate_identity"] {
                if let Ok(Some(identity)) = row.try_get::<Option<String>, _>(column) {
                    protected_identities.insert(identity);
                }
            }
        }
        candidates.retain(|candidate| {
            !protected.contains_key(&candidate.folder)
                && !candidate
                    .directory_identity
                    .as_ref()
                    .is_some_and(|identity| protected_identities.contains(identity))
        });
        mark_name_conflicts(&mut candidates, protected.values().flatten());
        let existing_rows = sqlx::query(
            "SELECT s.id, s.folder, s.current_revision_id, r.manifest_hash FROM sh_skills s LEFT JOIN sh_skill_revisions r ON r.id = s.current_revision_id WHERE s.library_id = ?",
        )
        .bind(library_id)
        .fetch_all(&mut *transaction)
        .await?;
        let mut existing = HashMap::new();
        for row in existing_rows {
            existing.insert(
                row.get::<String, _>("folder"),
                (
                    row.get::<String, _>("id"),
                    row.get::<Option<String>, _>("current_revision_id"),
                    row.get::<Option<String>, _>("manifest_hash"),
                ),
            );
        }
        let present: HashSet<&str> = candidates.iter().map(|item| item.folder.as_str()).collect();
        let mut missing_count = 0;
        for (folder, (id, _, _)) in &existing {
            if !protected.contains_key(folder) && !present.contains(folder.as_str()) {
                missing_count += 1;
                sqlx::query("UPDATE sh_skills SET status = 'missing', error_code = 'ENTRY_MISSING', error_message = 'Skill 目录已丢失', updated_at = ? WHERE id = ?")
                    .bind(now)
                    .bind(id)
                    .execute(&mut *transaction)
                    .await?;
            }
        }

        let mut valid_count = 0;
        let mut invalid_count = 0;
        let mut conflict_count = 0;
        let mut updating_count = protected.len();
        let mut changed_count = 0;
        let mut unchanged_count = 0;
        let mut excluded_count = root_excluded_count;

        for candidate in candidates {
            match candidate.status {
                SkillStatus::Valid => valid_count += 1,
                SkillStatus::Invalid => invalid_count += 1,
                SkillStatus::Conflict => conflict_count += 1,
                SkillStatus::Updating => updating_count += 1,
                SkillStatus::Missing => missing_count += 1,
            }
            let (skill_id, current_revision_id, current_hash) = existing
                .get(&candidate.folder)
                .cloned()
                .unwrap_or_else(|| (indexed_skill_id(library_id, &candidate.folder), None, None));
            let parsed = candidate
                .parsed
                .as_ref()
                .or_else(|| candidate.snapshot.as_ref().map(|value| &value.frontmatter));
            let metadata_json = parsed
                .map(|value| value.metadata.to_string())
                .unwrap_or_else(|| "{}".to_string());
            let error_code = candidate.error_code;
            let error_message = candidate.error_message.as_deref();
            sqlx::query(
                "INSERT INTO sh_skills (id, library_id, folder, name, description, metadata_json, current_revision_id, status, error_code, error_message, first_seen_at, last_seen_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(library_id, folder) DO UPDATE SET name = COALESCE(excluded.name, sh_skills.name), description = COALESCE(excluded.description, sh_skills.description), metadata_json = CASE WHEN excluded.name IS NULL THEN sh_skills.metadata_json ELSE excluded.metadata_json END, status = excluded.status, error_code = excluded.error_code, error_message = excluded.error_message, last_seen_at = excluded.last_seen_at, updated_at = excluded.updated_at",
            )
            .bind(&skill_id)
            .bind(library_id)
            .bind(&candidate.folder)
            .bind(parsed.map(|value| &value.name))
            .bind(parsed.map(|value| &value.description))
            .bind(&metadata_json)
            .bind(&current_revision_id)
            .bind(candidate.status.as_str())
            .bind(error_code)
            .bind(error_message)
            .bind(now)
            .bind(now)
            .bind(now)
            .execute(&mut *transaction)
            .await?;

            if let Some(snapshot) = candidate.snapshot {
                excluded_count += snapshot.excluded_count;
                if current_hash.as_deref() == Some(&snapshot.manifest_hash) {
                    unchanged_count += 1;
                } else {
                    changed_count += 1;
                    let revision_id: String = match sqlx::query_scalar(
                        "SELECT id FROM sh_skill_revisions WHERE skill_id = ? AND manifest_hash = ?",
                    )
                    .bind(&skill_id)
                    .bind(&snapshot.manifest_hash)
                    .fetch_optional(&mut *transaction)
                    .await?
                    {
                        Some(id) => id,
                        None => {
                            let id = Uuid::new_v4().to_string();
                            sqlx::query("INSERT INTO sh_skill_revisions (id, skill_id, manifest_hash, manifest_json, frontmatter_json, origin, created_at) VALUES (?, ?, ?, ?, ?, 'scan', ?)")
                                .bind(&id)
                                .bind(&skill_id)
                                .bind(&snapshot.manifest_hash)
                                .bind(&snapshot.manifest_json)
                                .bind(snapshot.frontmatter.metadata.to_string())
                                .bind(now)
                                .execute(&mut *transaction)
                                .await?;
                            for file in snapshot.files {
                                sqlx::query("INSERT INTO sh_skill_files (revision_id, relative_path, sha256, size_bytes, executable, kind, previewable) VALUES (?, ?, ?, ?, ?, ?, ?)")
                                    .bind(&id)
                                    .bind(file.relative_path)
                                    .bind(file.sha256)
                                    .bind(file.size_bytes)
                                    .bind(file.executable)
                                    .bind(file.kind)
                                    .bind(file.previewable)
                                    .execute(&mut *transaction)
                                    .await?;
                            }
                            id
                        }
                    };
                    sqlx::query("UPDATE sh_skills SET current_revision_id = ? WHERE id = ?")
                        .bind(&revision_id)
                        .bind(&skill_id)
                        .execute(&mut *transaction)
                        .await?;
                }
            }
        }

        let report = SkillScanReport {
            job_id: job_id.to_string(),
            valid_count,
            invalid_count,
            conflict_count,
            missing_count,
            updating_count,
            excluded_count,
            changed_count,
            unchanged_count,
            scanned_at: now,
        };
        sqlx::query("UPDATE sh_libraries SET status = 'ready', error_code = NULL, error_message = NULL, last_successful_scan_at = ?, updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(now)
            .bind(library_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query("UPDATE sh_operation_jobs SET state = 'completed', finished_at = ?, safe_summary = ? WHERE id = ?")
            .bind(now)
            .bind(serde_json::to_string(&report)?)
            .bind(job_id)
            .execute(&mut *transaction)
            .await?;
        insert_log(
            &mut transaction,
            job_id,
            1,
            "SCAN_COMPLETED",
            "中央库扫描完成",
            now,
        )
        .await?;
        transaction.commit().await?;
        Ok(report)
    }

    pub async fn list_skills(&self, query: &SkillListQuery) -> Result<Vec<SkillSummary>, AppError> {
        let mut builder = QueryBuilder::<Sqlite>::new(
            "SELECT s.id, s.folder, s.name, s.description, s.status, s.error_code, s.error_message, s.current_revision_id, s.updated_at FROM sh_skills s JOIN sh_libraries l ON l.id = s.library_id WHERE l.active = 1",
        );
        if let Some(keyword) = query
            .keyword
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let pattern = format!("%{}%", escape_like(keyword));
            builder
                .push(" AND (COALESCE(s.name, '') LIKE ")
                .push_bind(pattern.clone())
                .push(" ESCAPE '\\' COLLATE NOCASE OR COALESCE(s.description, '') LIKE ")
                .push_bind(pattern)
                .push(" ESCAPE '\\' COLLATE NOCASE)");
        }
        if let Some(statuses) = query.statuses.as_ref().filter(|items| !items.is_empty()) {
            builder.push(" AND s.status IN (");
            let mut separated = builder.separated(", ");
            for status in statuses {
                separated.push_bind(status.as_str());
            }
            separated.push_unseparated(")");
        }
        builder.push(
            " ORDER BY COALESCE(s.name, s.folder) COLLATE NOCASE, s.folder COLLATE NOCASE, s.id",
        );
        let rows = builder.build().fetch_all(&self.pool).await?;
        rows.iter().map(map_skill_summary).collect()
    }

    pub async fn get_skill(&self, id: &str) -> Result<SkillDetail, AppError> {
        let row = sqlx::query(
            "SELECT s.id, s.library_id, s.folder, s.name, s.description, s.metadata_json, s.status, s.error_code, s.error_message, s.current_revision_id, r.manifest_hash, s.first_seen_at, s.last_seen_at, s.updated_at,
                    o.id AS restore_id, o.before_revision_id AS restore_before, o.target_revision_id AS restore_target, o.rollback_requested
             FROM sh_skills s JOIN sh_libraries l ON l.id = s.library_id
             LEFT JOIN sh_skill_revisions r ON r.id = s.current_revision_id
             LEFT JOIN sh_skill_restore_operations o ON o.skill_id = s.id AND o.state = 'prepared'
             WHERE s.id = ? AND l.active = 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AppError::NotFound("Skill"))?;
        let current_revision_id: Option<String> = row.get("current_revision_id");
        let revisions = sqlx::query(
            "SELECT r.id, r.manifest_hash, r.origin, r.created_at, snapshot.created_at AS snapshot_created_at
             FROM sh_skill_revisions r LEFT JOIN sh_skill_snapshots snapshot ON snapshot.revision_id = r.id
             WHERE r.skill_id = ? ORDER BY r.created_at ASC, r.id ASC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| {
            Ok(SkillRevision {
                id: row.try_get("id")?,
                manifest_hash: row.try_get("manifest_hash")?,
                origin: row.try_get("origin")?,
                created_at: row.try_get("created_at")?,
                snapshot_created_at: row.try_get("snapshot_created_at")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        let current_files = if let Some(revision_id) = &current_revision_id {
            self.files_for_revision(revision_id).await?
        } else {
            Vec::new()
        };
        let metadata_json: String = row.get("metadata_json");
        let metadata = serde_json::from_str::<Value>(&metadata_json)
            .map_err(|_| AppError::skill_hub("DATABASE_ERROR", "Skill 元数据索引无效"))?;
        let pending_restore =
            if let Some(operation_id) = row.try_get::<Option<String>, _>("restore_id")? {
                Some(PendingSkillRestore {
                    operation_id,
                    before_revision_id: row.try_get("restore_before")?,
                    target_revision_id: row.try_get("restore_target")?,
                    rollback_requested: row.try_get("rollback_requested")?,
                })
            } else {
                None
            };
        Ok(SkillDetail {
            id: row.get("id"),
            library_id: row.get("library_id"),
            folder: row.get("folder"),
            name: row.get("name"),
            description: row.get("description"),
            metadata,
            status: SkillStatus::parse(row.get::<String, _>("status").as_str())?,
            error_code: row.get("error_code"),
            error_message: row.get("error_message"),
            current_revision_id,
            current_manifest_hash: row.get("manifest_hash"),
            current_files,
            can_create_snapshot: super::snapshots::SNAPSHOT_SUPPORTED,
            pending_restore,
            revisions,
            first_seen_at: row.get("first_seen_at"),
            last_seen_at: row.get("last_seen_at"),
            updated_at: row.get("updated_at"),
        })
    }

    async fn files_for_revision(&self, revision_id: &str) -> Result<Vec<SkillFile>, AppError> {
        let rows = sqlx::query("SELECT relative_path, sha256, size_bytes, executable, kind, previewable FROM sh_skill_files WHERE revision_id = ? ORDER BY relative_path")
            .bind(revision_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| SkillFile {
                relative_path: row.get("relative_path"),
                sha256: row.get("sha256"),
                size_bytes: row.get("size_bytes"),
                executable: row.get("executable"),
                kind: row.get("kind"),
                previewable: row.get("previewable"),
            })
            .collect())
    }

    pub async fn indexed_file(
        &self,
        skill_id: &str,
        relative_path: &str,
    ) -> Result<(SkillLibrary, SkillSummary, SkillFile), AppError> {
        let library = self
            .get_library()
            .await?
            .ok_or_else(|| AppError::skill_hub("ROOT_UNVERIFIED", "尚未配置中央库"))?;
        let row = sqlx::query(
            "SELECT s.id, s.folder, s.name, s.description, s.status, s.error_code, s.error_message, s.current_revision_id, s.updated_at, f.relative_path, f.sha256, f.size_bytes, f.executable, f.kind, f.previewable FROM sh_skills s JOIN sh_skill_files f ON f.revision_id = s.current_revision_id WHERE s.id = ? AND s.library_id = ? AND f.relative_path = ?",
        )
        .bind(skill_id)
        .bind(&library.id)
        .bind(relative_path)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AppError::NotFound("已索引文件"))?;
        let summary = map_skill_summary(&row)?;
        let file = SkillFile {
            relative_path: row.get("relative_path"),
            sha256: row.get("sha256"),
            size_bytes: row.get("size_bytes"),
            executable: row.get("executable"),
            kind: row.get("kind"),
            previewable: row.get("previewable"),
        };
        Ok((library, summary, file))
    }
}

fn map_library(row: &sqlx::sqlite::SqliteRow) -> Result<SkillLibrary, AppError> {
    Ok(SkillLibrary {
        id: row.try_get("id")?,
        display_path: row.try_get("display_path")?,
        canonical_path: row.try_get("canonical_path")?,
        identity: row.try_get("identity")?,
        status: LibraryStatus::parse(row.try_get::<String, _>("status")?.as_str())?,
        error_code: row.try_get("error_code")?,
        error_message: row.try_get("error_message")?,
        validated_at: row.try_get("validated_at")?,
        last_successful_scan_at: row.try_get("last_successful_scan_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn map_skill_summary(row: &sqlx::sqlite::SqliteRow) -> Result<SkillSummary, AppError> {
    Ok(SkillSummary {
        id: row.get("id"),
        folder: row.get("folder"),
        name: row.get("name"),
        description: row.get("description"),
        status: SkillStatus::parse(row.get::<String, _>("status").as_str())?,
        error_code: row.get("error_code"),
        error_message: row.get("error_message"),
        current_revision_id: row.get("current_revision_id"),
        updated_at: row.get("updated_at"),
    })
}

fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

const IMPORT_OPERATION_SELECT_BY_ID: &str = "SELECT id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, recovery_from_state, error_code, error_summary, created_at, updated_at, finished_at FROM sh_import_operations WHERE id = ? LIMIT 1";
const IMPORT_OPERATION_SELECT_BY_IDEMPOTENCY_KEY: &str = "SELECT id, kind, idempotency_key, plan_hash, source_identity, source_manifest_hash, source_manifest_json, library_id, library_identity, baseline_identity, baseline_hash, baseline_manifest_json, recovery_metadata_json, state, recovery_from_state, error_code, error_summary, created_at, updated_at, finished_at FROM sh_import_operations WHERE idempotency_key = ? LIMIT 1";

pub(super) async fn read_import_operation<'e>(
    executor: impl sqlx::Executor<'e, Database = Sqlite>,
    operation_id: &str,
) -> Result<Option<ImportOperation>, AppError> {
    let row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
        .bind(operation_id)
        .fetch_optional(executor)
        .await?;
    row.as_ref().map(map_import_operation).transpose()
}

async fn require_committed_index(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
    current: &ImportOperation,
    folder: &str,
    snapshot: &StableSnapshot,
) -> Result<(), AppError> {
    let committed_at = match current.state {
        ImportOperationState::DbCommitted => Some(current.updated_at),
        ImportOperationState::CleanupDone => None,
        _ => return Err(import_index_conflict()),
    };
    if snapshot.manifest_hash != current.binding.source_manifest_hash {
        return Err(import_index_conflict());
    }
    let library_id = &current.binding.library_id;
    let active: Option<String> = sqlx::query_scalar(
        "SELECT id FROM sh_libraries WHERE id = ? AND identity = ? AND active = 1",
    )
    .bind(library_id)
    .bind(&current.binding.library_identity)
    .fetch_optional(&mut **transaction)
    .await?;
    if active.is_none() {
        return Err(import_index_conflict());
    }
    let skill_id = indexed_skill_id(library_id, folder);
    let frontmatter = snapshot.frontmatter.metadata.to_string();
    let revision: Option<String> = sqlx::query_scalar(
                "SELECT r.id FROM sh_skills s JOIN sh_skill_revisions r ON r.id = s.current_revision_id AND r.skill_id = s.id
                 WHERE s.id = ? AND s.library_id = ? AND s.folder = ? AND s.name = ? AND s.description = ?
                 AND s.metadata_json = ? AND s.status = 'valid' AND r.manifest_hash = ?
                 AND r.manifest_json = ? AND r.frontmatter_json = ?",
            )
            .bind(skill_id).bind(library_id).bind(folder)
            .bind(&snapshot.frontmatter.name).bind(&snapshot.frontmatter.description).bind(&frontmatter)
            .bind(&snapshot.manifest_hash).bind(&snapshot.manifest_json).bind(&frontmatter)
            .fetch_optional(&mut **transaction).await?;
    let revision = revision.ok_or_else(import_index_conflict)?;
    type IndexedFile = (String, String, i64, bool, String, bool);
    let files = sqlx::query_as::<_, IndexedFile>(
        "SELECT relative_path, sha256, size_bytes, executable, kind, previewable
         FROM sh_skill_files WHERE revision_id = ? ORDER BY relative_path",
    )
    .bind(&revision)
    .fetch_all(&mut **transaction)
    .await?;
    if files.len() != snapshot.files.len()
        || files.iter().zip(&snapshot.files).any(
            |((path, hash, size, executable, kind, previewable), file)| {
                path != &file.relative_path
                    || hash != &file.sha256
                    || *size != file.size_bytes
                    || *executable != file.executable
                    || kind != &file.kind
                    || *previewable != file.previewable
            },
        )
    {
        return Err(import_index_conflict());
    }
    let event: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sh_import_operation_events WHERE operation_id = ? AND
                 from_state = 'fs_verified' AND to_state = 'db_committed' AND
                 code = 'IMPORT_DB_COMMITTED' AND (? IS NULL OR occurred_at = ?)",
    )
    .bind(&current.id)
    .bind(committed_at)
    .bind(committed_at)
    .fetch_one(&mut **transaction)
    .await?;
    if event != 1 {
        return Err(import_index_conflict());
    }
    Ok(())
}

pub(super) fn indexed_skill_id(library_id: &str, folder: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("promptdock-skill:{library_id}:{folder}").as_bytes(),
    )
    .to_string()
}

fn import_index_conflict() -> AppError {
    AppError::skill_hub("IMPORT_INDEX_CONFLICT", "导入操作或 Skill 索引已发生变化")
}

pub(super) async fn transition_import_operation_in(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
    operation_id: &str,
    request: ImportOperationTransition,
) -> Result<ImportOperation, AppError> {
    request.validate()?;
    let recovery_metadata_json = serde_json::to_string(&request.recovery_metadata)?;
    let current_row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
        .bind(operation_id)
        .fetch_optional(&mut **transaction)
        .await?
        .ok_or(AppError::NotFound("导入操作"))?;
    let current = map_import_operation(&current_row)?;
    if current.state != request.expected_state
        || !current
            .state
            .permits(request.next_state, current.recovery_from_state)
    {
        return Err(AppError::skill_hub(
            "IMPORT_STATE_CONFLICT",
            "导入操作状态已变化或目标跳转不合法",
        ));
    }

    let now = Utc::now()
        .timestamp_millis()
        .max(current.updated_at.saturating_add(1));
    let recovery_from_state = if request.next_state == ImportOperationState::RecoveryRequired {
        Some(current.state.as_str())
    } else {
        None
    };
    let (error_code, error_summary) = request
        .failure
        .as_ref()
        .map(|failure| {
            (
                Some(failure.code.as_str()),
                Some(failure.safe_summary.as_str()),
            )
        })
        .unwrap_or((None, None));
    let finished_at = request.next_state.is_terminal().then_some(now);
    let update = sqlx::query(
            "UPDATE sh_import_operations SET state = ?, recovery_from_state = ?, recovery_metadata_json = ?, error_code = ?, error_summary = ?, updated_at = ?, finished_at = ? WHERE id = ? AND state = ?",
        )
        .bind(request.next_state.as_str())
        .bind(recovery_from_state)
        .bind(recovery_metadata_json)
        .bind(error_code)
        .bind(error_summary)
        .bind(now)
        .bind(finished_at)
        .bind(operation_id)
        .bind(current.state.as_str())
        .execute(&mut **transaction)
        .await?;
    if update.rows_affected() != 1 {
        return Err(AppError::skill_hub(
            "IMPORT_STATE_CONFLICT",
            "导入操作状态已被并发更新",
        ));
    }

    let sequence: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(sequence), -1) + 1 FROM sh_import_operation_events WHERE operation_id = ?",
        )
        .bind(operation_id)
        .fetch_one(&mut **transaction)
        .await?;
    let safe_detail = request
        .failure
        .as_ref()
        .map(|failure| json!({"errorCode": failure.code}))
        .unwrap_or_else(|| json!({}));
    insert_import_operation_event(
        transaction,
        operation_id,
        sequence,
        Some(current.state),
        request.next_state,
        import_transition_event_code(current.state, request.next_state),
        &safe_detail,
        now,
    )
    .await?;

    let updated_row = sqlx::query(IMPORT_OPERATION_SELECT_BY_ID)
        .bind(operation_id)
        .fetch_one(&mut **transaction)
        .await?;
    let updated = map_import_operation(&updated_row)?;
    Ok(updated)
}

fn map_import_operation(row: &sqlx::sqlite::SqliteRow) -> Result<ImportOperation, AppError> {
    let source_manifest_json: String = row.try_get("source_manifest_json")?;
    let baseline_manifest_json: String = row.try_get("baseline_manifest_json")?;
    let recovery_metadata_json: String = row.try_get("recovery_metadata_json")?;
    let recovery_from_state = row
        .try_get::<Option<String>, _>("recovery_from_state")?
        .as_deref()
        .map(ImportOperationState::parse)
        .transpose()?;
    Ok(ImportOperation {
        id: row.try_get("id")?,
        kind: ImportOperationKind::parse(row.try_get::<String, _>("kind")?.as_str())?,
        idempotency_key: row.try_get("idempotency_key")?,
        binding: ImportOperationBinding {
            plan_hash: row.try_get("plan_hash")?,
            source_identity: row.try_get("source_identity")?,
            source_manifest_hash: row.try_get("source_manifest_hash")?,
            source_manifest: parse_json_object(&source_manifest_json, "来源 manifest")?,
            library_id: row.try_get("library_id")?,
            library_identity: row.try_get("library_identity")?,
            baseline_identity: row.try_get("baseline_identity")?,
            baseline_hash: row.try_get("baseline_hash")?,
            baseline_manifest: parse_json_object(&baseline_manifest_json, "基线 manifest")?,
        },
        recovery_metadata: parse_json_object(&recovery_metadata_json, "恢复元数据")?,
        state: ImportOperationState::parse(row.try_get::<String, _>("state")?.as_str())?,
        recovery_from_state,
        error_code: row.try_get("error_code")?,
        error_summary: row.try_get("error_summary")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
        finished_at: row.try_get("finished_at")?,
    })
}

fn map_import_operation_event(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ImportOperationEvent, AppError> {
    let from_state = row
        .get::<Option<String>, _>("from_state")
        .as_deref()
        .map(ImportOperationState::parse)
        .transpose()?;
    let safe_detail_json: String = row.get("safe_detail_json");
    Ok(ImportOperationEvent {
        id: row.get("id"),
        operation_id: row.get("operation_id"),
        sequence: row.get("sequence"),
        from_state,
        to_state: ImportOperationState::parse(row.get::<String, _>("to_state").as_str())?,
        code: row.get("code"),
        safe_detail: parse_json_object(&safe_detail_json, "导入操作事件")?,
        occurred_at: row.get("occurred_at"),
    })
}

fn parse_json_object(value: &str, label: &str) -> Result<Value, AppError> {
    let value: Value = serde_json::from_str(value)
        .map_err(|_| AppError::skill_hub("DATABASE_ERROR", format!("{label}索引无效")))?;
    if !value.is_object() {
        return Err(AppError::skill_hub(
            "DATABASE_ERROR",
            format!("{label}索引不是对象"),
        ));
    }
    Ok(value)
}

fn import_transition_event_code(
    from_state: ImportOperationState,
    to_state: ImportOperationState,
) -> &'static str {
    if from_state == ImportOperationState::RecoveryRequired {
        return match to_state {
            ImportOperationState::Failed => "IMPORT_FAILED",
            ImportOperationState::Cancelled => "IMPORT_CANCELLED",
            _ => "IMPORT_RECOVERY_RESUMED",
        };
    }
    match to_state {
        ImportOperationState::Prepared => "IMPORT_PREPARED",
        ImportOperationState::BackedUp => "IMPORT_BACKED_UP",
        ImportOperationState::Staged => "IMPORT_STAGED",
        ImportOperationState::Switching => "IMPORT_SWITCHING",
        ImportOperationState::FsVerified => "IMPORT_FS_VERIFIED",
        ImportOperationState::DbCommitted => "IMPORT_DB_COMMITTED",
        ImportOperationState::CleanupDone => "IMPORT_CLEANUP_DONE",
        ImportOperationState::RecoveryRequired => "IMPORT_RECOVERY_REQUIRED",
        ImportOperationState::Failed => "IMPORT_FAILED",
        ImportOperationState::Cancelled => "IMPORT_CANCELLED",
    }
}

#[allow(clippy::too_many_arguments)]
async fn insert_import_operation_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    operation_id: &str,
    sequence: i64,
    from_state: Option<ImportOperationState>,
    to_state: ImportOperationState,
    code: &str,
    safe_detail: &Value,
    occurred_at: i64,
) -> Result<(), AppError> {
    let inserted = sqlx::query("INSERT INTO sh_import_operation_events (id, operation_id, sequence, from_state, to_state, code, safe_detail_json, occurred_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(operation_id)
        .bind(sequence)
        .bind(from_state.map(ImportOperationState::as_str))
        .bind(to_state.as_str())
        .bind(code)
        .bind(serde_json::to_string(safe_detail)?)
        .bind(occurred_at)
        .execute(&mut **transaction)
        .await?;
    if inserted.rows_affected() != 1 {
        return Err(AppError::skill_hub(
            "IMPORT_STATE_CONFLICT",
            "导入事件未写入",
        ));
    }
    Ok(())
}

async fn insert_log(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    job_id: &str,
    sequence: i64,
    code: &str,
    safe_detail: &str,
    occurred_at: i64,
) -> Result<(), AppError> {
    sqlx::query("INSERT INTO sh_operation_logs (id, job_id, sequence, code, safe_detail, occurred_at) VALUES (?, ?, ?, ?, ?, ?)")
        .bind(Uuid::new_v4().to_string())
        .bind(job_id)
        .bind(sequence)
        .bind(code)
        .bind(safe_detail)
        .bind(occurred_at)
        .execute(&mut **transaction)
        .await?;
    Ok(())
}

fn mark_name_conflicts<'a>(
    candidates: &mut [CandidateScan],
    protected_names: impl Iterator<Item = &'a String>,
) {
    let mut names: HashMap<String, usize> = HashMap::new();
    for name in protected_names {
        *names.entry(name.to_lowercase()).or_default() += 1;
    }
    for candidate in candidates.iter() {
        if let Some(parsed) = &candidate.parsed {
            *names.entry(parsed.name.to_lowercase()).or_default() += 1;
        }
    }
    for candidate in candidates.iter_mut() {
        let conflict = candidate
            .parsed
            .as_ref()
            .is_some_and(|parsed| names.get(&parsed.name.to_lowercase()).copied().unwrap_or(0) > 1);
        if conflict {
            candidate.status = SkillStatus::Conflict;
            candidate.error_code = Some("SKILL_NAME_CONFLICT");
            candidate.error_message = Some("不同目录声明了相同的 Skill 名称".to_string());
        }
    }
}
