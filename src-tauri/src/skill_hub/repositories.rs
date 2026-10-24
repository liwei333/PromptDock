use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::Utc;
use serde_json::{Value, json};
use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::domain::errors::AppError;

use super::domain::{
    CandidateScan, ImportBaseline, ImportBaselineSkill, LibraryStatus, SkillDetail, SkillFile,
    SkillLibrary, SkillListQuery, SkillRevision, SkillScanReport, SkillStatus, SkillSummary,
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
        candidates: Vec<CandidateScan>,
        root_excluded_count: usize,
    ) -> Result<SkillScanReport, AppError> {
        let now = Utc::now().timestamp_millis();
        let mut transaction = self.pool.begin().await?;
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
            if !present.contains(folder.as_str()) {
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
        let mut updating_count = 0;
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
            let (skill_id, current_revision_id, current_hash) =
                existing.get(&candidate.folder).cloned().unwrap_or_else(|| {
                    (
                        Uuid::new_v5(
                            &Uuid::NAMESPACE_URL,
                            format!("promptdock-skill:{library_id}:{}", candidate.folder)
                                .as_bytes(),
                        )
                        .to_string(),
                        None,
                        None,
                    )
                });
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
            "SELECT s.id, s.library_id, s.folder, s.name, s.description, s.metadata_json, s.status, s.error_code, s.error_message, s.current_revision_id, r.manifest_hash, s.first_seen_at, s.last_seen_at, s.updated_at FROM sh_skills s JOIN sh_libraries l ON l.id = s.library_id LEFT JOIN sh_skill_revisions r ON r.id = s.current_revision_id WHERE s.id = ? AND l.active = 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or(AppError::NotFound("Skill"))?;
        let current_revision_id: Option<String> = row.get("current_revision_id");
        let revisions = sqlx::query(
            "SELECT id, manifest_hash, origin, created_at FROM sh_skill_revisions WHERE skill_id = ? ORDER BY created_at ASC, id ASC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|row| SkillRevision {
            id: row.get("id"),
            manifest_hash: row.get("manifest_hash"),
            origin: row.get("origin"),
            created_at: row.get("created_at"),
        })
        .collect();
        let current_files = if let Some(revision_id) = &current_revision_id {
            self.files_for_revision(revision_id).await?
        } else {
            Vec::new()
        };
        let metadata_json: String = row.get("metadata_json");
        let metadata = serde_json::from_str::<Value>(&metadata_json)
            .map_err(|_| AppError::skill_hub("DATABASE_ERROR", "Skill 元数据索引无效"))?;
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
        id: row.get("id"),
        display_path: row.get("display_path"),
        canonical_path: row.get("canonical_path"),
        identity: row.get("identity"),
        status: LibraryStatus::parse(row.get::<String, _>("status").as_str())?,
        error_code: row.get("error_code"),
        error_message: row.get("error_message"),
        validated_at: row.get("validated_at"),
        last_successful_scan_at: row.get("last_successful_scan_at"),
        updated_at: row.get("updated_at"),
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
