use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

use crate::domain::{
    errors::AppError,
    models::PromptInput,
    validation::{normalize_category_name, normalize_prompt_input, validate_uuid},
};

pub const MAX_BACKUP_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_BACKUP_PROMPTS: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCategory {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub color: String,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct BackupPrompt {
    pub id: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub category_id: String,
    pub tags: Vec<String>,
    pub is_favorite: bool,
    pub is_pinned: bool,
    pub pin_order: Option<i64>,
    pub copy_count: i64,
    pub last_copied_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupDocument {
    pub app: String,
    pub version: u32,
    pub exported_at: String,
    pub categories: Vec<BackupCategory>,
    pub prompts: Vec<BackupPrompt>,
    pub workspace: Option<WorkspaceBackup>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImportMode {
    Merge,
    Replace,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreviewSummary {
    pub prompt_count: usize,
    pub category_count: usize,
    pub id_conflicts: i64,
    pub categories_added: usize,
    pub invalid_records: usize,
    pub source_version: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported: usize,
    pub skipped: usize,
    pub duplicated: usize,
    pub categories_added: usize,
    pub safety_backup_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupEnvelope {
    app: String,
    version: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyBackup {
    app: String,
    version: u32,
    #[serde(default)]
    exported_at: Option<String>,
    categories: Vec<String>,
    prompts: Vec<LegacyPrompt>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyPrompt {
    id: String,
    title: String,
    body: String,
    #[serde(default)]
    description: String,
    category: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    favorite: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    uses: i64,
    #[serde(default)]
    created_at: i64,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    last_used: Option<i64>,
}

#[derive(Debug, FromRow)]
struct ExportPromptRow {
    id: String,
    title: String,
    description: String,
    body: String,
    category_id: String,
    tags_json: String,
    is_favorite: bool,
    is_pinned: bool,
    pin_order: Option<i64>,
    copy_count: i64,
    last_copied_at: Option<i64>,
    created_at: i64,
    updated_at: i64,
}

pub fn parse_backup_bytes(bytes: &[u8]) -> Result<BackupDocument, AppError> {
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(AppError::Validation("备份文件不能超过 10 MiB".to_string()));
    }
    let envelope: BackupEnvelope = serde_json::from_slice(bytes)?;
    if envelope.app != "PromptDock" {
        return Err(AppError::Validation("不是 PromptDock 备份文件".to_string()));
    }
    let document = match envelope.version {
        2 | 3 => serde_json::from_slice(bytes)?,
        1 => convert_legacy(serde_json::from_slice(bytes)?)?,
        version => {
            return Err(AppError::Validation(format!("不支持的备份版本：{version}")));
        }
    };
    validate_document(document)
}

fn convert_legacy(legacy: LegacyBackup) -> Result<BackupDocument, AppError> {
    if legacy.app != "PromptDock" || legacy.version != 1 {
        return Err(AppError::Validation("旧版备份标识无效".to_string()));
    }
    let now = Utc::now().timestamp_millis();
    let mut categories = Vec::new();
    let mut category_ids = HashMap::new();
    for (index, name) in legacy.categories.iter().enumerate() {
        let name = normalize_category_name(name)?;
        let id = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("legacy-category:{name}").as_bytes(),
        )
        .to_string();
        category_ids.insert(name.to_lowercase(), id.clone());
        categories.push(BackupCategory {
            id,
            name,
            icon: "folder".to_string(),
            color: "#64748B".to_string(),
            sort_order: index as i64,
            created_at: now,
            updated_at: now,
        });
    }
    let mut next_pin = 1;
    let mut prompts = Vec::with_capacity(legacy.prompts.len());
    for prompt in legacy.prompts {
        let category_name = normalize_category_name(&prompt.category)?;
        let category_id = if let Some(id) = category_ids.get(&category_name.to_lowercase()) {
            id.clone()
        } else {
            let id = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("legacy-category:{category_name}").as_bytes(),
            )
            .to_string();
            category_ids.insert(category_name.to_lowercase(), id.clone());
            categories.push(BackupCategory {
                id: id.clone(),
                name: category_name,
                icon: "folder".to_string(),
                color: "#64748B".to_string(),
                sort_order: categories.len() as i64,
                created_at: now,
                updated_at: now,
            });
            id
        };
        let id = Uuid::parse_str(&prompt.id)
            .unwrap_or_else(|_| {
                Uuid::new_v5(
                    &Uuid::NAMESPACE_URL,
                    format!("legacy-prompt:{}", prompt.id).as_bytes(),
                )
            })
            .to_string();
        let pin_order = if prompt.pinned {
            let current = next_pin;
            next_pin += 1;
            Some(current)
        } else {
            None
        };
        prompts.push(BackupPrompt {
            id,
            title: prompt.title,
            description: prompt.description,
            body: prompt.body,
            category_id,
            tags: prompt.tags,
            is_favorite: prompt.favorite,
            is_pinned: prompt.pinned,
            pin_order,
            copy_count: prompt.uses.max(0),
            last_copied_at: prompt.last_used,
            created_at: if prompt.created_at > 0 {
                prompt.created_at
            } else {
                now
            },
            updated_at: if prompt.updated_at > 0 {
                prompt.updated_at
            } else {
                now
            },
        });
    }
    Ok(BackupDocument {
        app: legacy.app,
        version: legacy.version,
        workspace: None,
        exported_at: legacy
            .exported_at
            .unwrap_or_else(|| Utc::now().to_rfc3339()),
        categories,
        prompts,
    })
}

fn validate_document(mut document: BackupDocument) -> Result<BackupDocument, AppError> {
    if document.prompts.len() > MAX_BACKUP_PROMPTS {
        return Err(AppError::Validation(
            "备份最多包含 10000 条提示词".to_string(),
        ));
    }
    let mut category_ids = HashSet::new();
    let mut category_names = HashSet::new();
    for category in &mut document.categories {
        validate_uuid(&category.id, "分类 ID")?;
        category.name = normalize_category_name(&category.name)?;
        if !category_ids.insert(category.id.clone())
            || !category_names.insert(category.name.to_lowercase())
        {
            return Err(AppError::Conflict("备份中存在重复分类".to_string()));
        }
    }
    let mut prompt_ids = HashSet::new();
    let mut pin_orders = HashSet::new();
    for prompt in &mut document.prompts {
        validate_uuid(&prompt.id, "提示词 ID")?;
        if !prompt_ids.insert(prompt.id.clone()) {
            return Err(AppError::Conflict("备份中存在重复提示词 ID".to_string()));
        }
        if !category_ids.contains(&prompt.category_id) {
            return Err(AppError::CategoryNotFound);
        }
        let normalized = normalize_prompt_input(PromptInput {
            title: prompt.title.clone(),
            description: prompt.description.clone(),
            body: prompt.body.clone(),
            category_id: prompt.category_id.clone(),
            tags: prompt.tags.clone(),
            is_favorite: prompt.is_favorite,
            is_pinned: prompt.is_pinned,
        })?;
        if document.version < 3 {
            prompt.title = normalized.title;
            prompt.description = normalized.description;
            prompt.tags = normalized.tags;
            prompt.copy_count = prompt.copy_count.max(0);
        } else if prompt.copy_count < 0 {
            return Err(AppError::Validation("累计次数不能为负".into()));
        }
        if let Some(order) = prompt.pin_order
            && (!prompt.is_pinned || order <= 0 || !pin_orders.insert(order))
        {
            return Err(AppError::Conflict("备份中的便签顺序无效".to_string()));
        }
    }
    match (&document.workspace, document.version) {
        (Some(w), 3) => w.validate(&document.prompts)?,
        (None, 1 | 2) => {}
        _ => return Err(AppError::Validation("工作台备份版本或字段不完整".into())),
    }
    Ok(document)
}

pub async fn export_document(pool: &SqlitePool) -> Result<BackupDocument, AppError> {
    let mut tx = pool.begin().await?;
    snapshot(&mut tx).await
}
async fn snapshot(tx: &mut sqlx::SqliteConnection) -> Result<BackupDocument, AppError> {
    let categories = sqlx::query_as::<_, (String, String, String, String, i64, i64, i64)>(
        "SELECT id, name, icon, color, sort_order, created_at, updated_at FROM categories ORDER BY sort_order, name COLLATE NOCASE",
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(
        |(id, name, icon, color, sort_order, created_at, updated_at)| BackupCategory {
            id,
            name,
            icon,
            color,
            sort_order,
            created_at,
            updated_at,
        },
    )
    .collect();
    let rows = sqlx::query_as::<_, ExportPromptRow>(
        "SELECT id, title, description, body, category_id, tags_json, is_favorite, is_pinned, pin_order, copy_count, last_copied_at, created_at, updated_at FROM prompts ORDER BY created_at, id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let prompts = rows
        .into_iter()
        .map(|row| {
            Ok(BackupPrompt {
                id: row.id,
                title: row.title,
                description: row.description,
                body: row.body,
                category_id: row.category_id,
                tags: serde_json::from_str(&row.tags_json)?,
                is_favorite: row.is_favorite,
                is_pinned: row.is_pinned,
                pin_order: row.pin_order,
                copy_count: row.copy_count,
                last_copied_at: row.last_copied_at,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    Ok(BackupDocument {
        app: "PromptDock".to_string(),
        version: 3,
        workspace: Some(WorkspaceBackup {
            history: History::read(tx).await?,
            terms: workspace::terms(tx).await?,
            rules: sqlx::query_scalar("SELECT text FROM rules ORDER BY rowid")
                .fetch_all(&mut *tx)
                .await?,
            links: sqlx::query_as("SELECT prompt_id,rule FROM prompt_rules ORDER BY rowid")
                .fetch_all(tx)
                .await?,
        }),
        exported_at: Utc::now().to_rfc3339(),
        categories,
        prompts,
    })
}

pub fn write_document_atomic(path: &Path, document: &BackupDocument) -> Result<(), AppError> {
    let parent = path
        .parent()
        .ok_or_else(|| AppError::Validation("导出路径无效".to_string()))?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".promptdock-{}.tmp", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(document)?;
    parse_backup_bytes(&bytes)?;
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&temporary)?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    drop(f);
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

pub async fn preview_summary(
    pool: &SqlitePool,
    document: &BackupDocument,
) -> Result<ImportPreviewSummary, AppError> {
    let mut conflicts = 0;
    for prompt in &document.prompts {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM prompts WHERE id = ?)")
            .bind(&prompt.id)
            .fetch_one(pool)
            .await?;
        conflicts += i64::from(exists);
    }
    let existing_names: HashSet<String> =
        sqlx::query_scalar::<_, String>("SELECT lower(name) FROM categories")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    Ok(ImportPreviewSummary {
        prompt_count: document.prompts.len(),
        category_count: document.categories.len(),
        id_conflicts: conflicts,
        categories_added: document
            .categories
            .iter()
            .filter(|category| !existing_names.contains(&category.name.to_lowercase()))
            .count(),
        invalid_records: 0,
        source_version: document.version,
    })
}

fn duplicate_title(title: &str) -> String {
    let suffix = "（导入副本）";
    let keep = 80usize.saturating_sub(suffix.chars().count());
    format!("{}{}", title.chars().take(keep).collect::<String>(), suffix)
}

async fn insert_categories(
    transaction: &mut Transaction<'_, Sqlite>,
    document: &BackupDocument,
    replace: bool,
) -> Result<(HashMap<String, String>, usize), AppError> {
    let mut mapping = HashMap::new();
    let mut added = 0;
    for category in &document.categories {
        if !replace
            && let Some(existing_id) = sqlx::query_scalar::<_, String>(
                "SELECT id FROM categories WHERE name = ? COLLATE NOCASE",
            )
            .bind(&category.name)
            .fetch_optional(&mut **transaction)
            .await?
        {
            mapping.insert(category.id.clone(), existing_id);
            continue;
        }
        let id_in_use: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM categories WHERE id = ?)")
                .bind(&category.id)
                .fetch_one(&mut **transaction)
                .await?;
        let id = if id_in_use {
            Uuid::new_v4().to_string()
        } else {
            category.id.clone()
        };
        sqlx::query("INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
            .bind(&id)
            .bind(&category.name)
            .bind(&category.icon)
            .bind(&category.color)
            .bind(category.sort_order)
            .bind(category.created_at)
            .bind(category.updated_at)
            .execute(&mut **transaction)
            .await?;
        mapping.insert(category.id.clone(), id);
        added += 1;
    }
    Ok((mapping, added))
}

pub async fn commit_import(
    pool: &SqlitePool,
    document: &BackupDocument,
    mode: ImportMode,
) -> Result<ImportResult, AppError> {
    import_with_backup(pool, document, mode, None).await
}
async fn import_with_backup(
    pool: &SqlitePool,
    document: &BackupDocument,
    mode: ImportMode,
    backup: Option<&Path>,
) -> Result<ImportResult, AppError> {
    let replace = matches!(mode, ImportMode::Replace);
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(path) = backup {
        write_document_atomic(path, &snapshot(&mut transaction).await?)?;
    }
    let mut mapping = HashMap::new();
    let mut existing_ids = HashSet::new();
    if replace && document.workspace.is_none() {
        sqlx::query("DELETE FROM copy_events")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM daily_copy_stats")
            .execute(&mut *transaction)
            .await?;

        sqlx::query("UPDATE usage_start SET started_at=?,local_date=?")
            .bind(Utc::now().timestamp_millis())
            .bind(chrono::Local::now().format("%Y-%m-%d").to_string())
            .execute(&mut *transaction)
            .await?;
    }
    if replace {
        sqlx::query("DELETE FROM prompts")
            .execute(&mut *transaction)
            .await?;
        sqlx::query("DELETE FROM categories")
            .execute(&mut *transaction)
            .await?;
    }
    let (category_mapping, categories_added) =
        insert_categories(&mut transaction, document, replace).await?;
    let mut next_pin_order: i64 =
        sqlx::query_scalar("SELECT COALESCE(MAX(pin_order), 0) + 1 FROM prompts")
            .fetch_one(&mut *transaction)
            .await?;
    let mut prompts: Vec<_> = document.prompts.iter().collect();
    prompts.sort_by_key(|prompt| (prompt.pin_order.is_none(), prompt.pin_order));
    let mut imported = 0;
    let mut skipped = 0;
    let mut duplicated = 0;
    for prompt in prompts {
        let category_id = category_mapping
            .get(&prompt.category_id)
            .ok_or(AppError::CategoryNotFound)?;
        let existing: Option<(String, String, String, String, bool, bool, i64)> = sqlx::query_as(
            "SELECT title, description, body, tags_json, is_favorite, is_pinned, copy_count FROM prompts WHERE id = ?",
        )
        .bind(&prompt.id)
        .fetch_optional(&mut *transaction)
        .await?;
        let tags_json = serde_json::to_string(&prompt.tags)?;
        let mut id = prompt.id.clone();
        let mut title = prompt.title.clone();
        if let Some((
            old_title,
            old_description,
            old_body,
            old_tags,
            old_favorite,
            old_pinned,
            _old_count,
        )) = existing
        {
            existing_ids.insert(prompt.id.clone());
            if document.workspace.is_none() {
                sqlx::query("UPDATE prompts SET copy_count=max(copy_count,?),last_copied_at=CASE WHEN last_copied_at IS NULL OR last_copied_at<? THEN ? ELSE last_copied_at END WHERE id=?").bind(prompt.copy_count).bind(prompt.last_copied_at).bind(prompt.last_copied_at).bind(&prompt.id).execute(&mut *transaction).await?;
            }

            if old_title == prompt.title
                && old_description == prompt.description
                && old_body == prompt.body
                && old_tags == tags_json
                && old_favorite == prompt.is_favorite
                && old_pinned == prompt.is_pinned
            {
                skipped += 1;
                continue;
            }
            id = Uuid::new_v4().to_string();
            mapping.insert(prompt.id.clone(), id.clone());
            title = duplicate_title(&title);
            duplicated += 1;
        }
        let pin_order = if prompt.is_pinned {
            let order = if replace {
                prompt.pin_order.unwrap_or(next_pin_order)
            } else {
                next_pin_order
            };
            next_pin_order = order
                .checked_add(1)
                .ok_or_else(|| AppError::Validation("便签顺序超出范围".into()))?;
            Some(order)
        } else {
            None
        };
        sqlx::query("INSERT INTO prompts (id, title, description, body, category_id, tags_json, is_favorite, is_pinned, pin_order, copy_count, last_copied_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
            .bind(id)
            .bind(title)
            .bind(&prompt.description)
            .bind(&prompt.body)
            .bind(category_id)
            .bind(tags_json)
            .bind(prompt.is_favorite)
            .bind(prompt.is_pinned)
            .bind(pin_order)
            .bind(if mapping.contains_key(&prompt.id){0}else{prompt.copy_count})
            .bind(if mapping.contains_key(&prompt.id){None}else{prompt.last_copied_at})
            .bind(prompt.created_at)
            .bind(prompt.updated_at)
            .execute(&mut *transaction)
            .await?;
        imported += 1;
    }
    if let Some(w) = &document.workspace {
        w.apply(
            &mut transaction,
            replace,
            &existing_ids,
            &document.prompts,
            &mapping,
        )
        .await?;
    }
    transaction.commit().await?;
    Ok(ImportResult {
        imported,
        skipped,
        duplicated,
        categories_added,
        safety_backup_path: None,
    })
}

pub async fn commit_replace_with_safety_backup(
    pool: &SqlitePool,
    document: &BackupDocument,
    safety_backup_path: &Path,
) -> Result<ImportResult, AppError> {
    let mut result = import_with_backup(
        pool,
        document,
        ImportMode::Replace,
        Some(safety_backup_path),
    )
    .await?;
    result.safety_backup_path = Some(safety_backup_path.to_string_lossy().into_owned());
    Ok(result)
}

use crate::workspace::{self, History, Term};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceBackup {
    pub history: History,
    pub terms: Vec<Term>,
    pub rules: Vec<String>,
    pub links: Vec<(String, String)>,
}
impl WorkspaceBackup {
    fn validate(&self, prompts: &[BackupPrompt]) -> Result<(), AppError> {
        let invalid = || AppError::Validation("备份中的统计、规则或术语数据无效".into());
        let date =
            |s: &str| s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok();
        if !date(&self.history.local_date) || self.history.started_at <= 0 {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        for t in &self.terms {
            t.validate()?;
            if !ids.insert(&t.id) {
                return Err(invalid());
            }
        }
        let rules: HashSet<_> = self.rules.iter().collect();
        if rules.len() != self.rules.len()
            || self
                .rules
                .iter()
                .any(|r| r.trim().is_empty() || r.chars().count() > 800)
        {
            return Err(invalid());
        }
        let mut totals: HashMap<_, _> = prompts.iter().map(|p| (&p.id, p.copy_count)).collect();
        if self
            .links
            .iter()
            .any(|(id, r)| !totals.contains_key(id) || !rules.contains(r))
        {
            return Err(invalid());
        }
        let mut daily = HashMap::new();
        for (day, n) in &self.history.daily {
            if !date(day) || *n < 0 || daily.insert(day, *n).is_some() {
                return Err(invalid());
            }
        }
        ids.clear();
        for e in &self.history.events {
            validate_uuid(&e.id, "复制事件")?;
            validate_uuid(&e.prompt_id, "提示词")?;
            if !ids.insert(&e.id)
                || e.copied_at <= 0
                || !matches!(e.source.as_str(), "main" | "sticky" | "quick")
            {
                return Err(invalid());
            }
            let d = daily.get_mut(&e.copy_date).ok_or_else(invalid)?;
            if *d <= 0 {
                return Err(invalid());
            }
            *d -= 1;
            if let Some(n) = totals.get_mut(&e.prompt_id) {
                if *n <= 0 {
                    return Err(invalid());
                }
                *n -= 1;
            }
        }
        Ok(())
    }

    async fn apply(
        &self,
        tx: &mut sqlx::SqliteConnection,
        replace: bool,
        existing: &HashSet<String>,
        prompts: &[BackupPrompt],
        mapping: &HashMap<String, String>,
    ) -> Result<(), AppError> {
        if replace {
            sqlx::query("DELETE FROM glossary")
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM rules").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM copy_events")
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM daily_copy_stats")
                .execute(&mut *tx)
                .await?;
        }
        for term in &self.terms {
            sqlx::query("INSERT OR IGNORE INTO glossary VALUES(?,?)")
                .bind(&term.id)
                .bind(serde_json::to_string(term)?)
                .execute(&mut *tx)
                .await?;
        }
        for rule in &self.rules {
            sqlx::query("INSERT OR IGNORE INTO rules VALUES(?)")
                .bind(rule)
                .execute(&mut *tx)
                .await?;
        }
        for (id, rule) in &self.links {
            workspace::change_rule(tx, mapping.get(id).unwrap_or(id), rule, true).await?;
        }
        let h = &self.history;
        sqlx::query("UPDATE usage_start SET started_at=?,local_date=? WHERE ? OR started_at>?")
            .bind(h.started_at)
            .bind(&h.local_date)
            .bind(replace)
            .bind(h.started_at)
            .execute(&mut *tx)
            .await?;

        // Event IDs can be unioned. Aggregates before event recording have no
        // identity, so retain the larger baseline, never add overlapping totals.
        let mut dates = HashMap::<_, i64>::new();
        let mut counts = HashMap::<_, i64>::new();
        for e in &h.events {
            *dates.entry(&e.copy_date).or_default() += 1;
            *counts.entry(&e.prompt_id).or_default() += 1;
        }
        for (day, n) in &h.daily {
            sqlx::query("INSERT INTO daily_copy_stats VALUES(?,?) ON CONFLICT(copy_date) DO UPDATE SET copy_count=max(copy_count,excluded.copy_count+(SELECT count(*) FROM copy_events WHERE copy_date=?))")
            .bind(day).bind(n-dates.get(day).copied().unwrap_or(0)).bind(day).execute(&mut *tx).await?;
        }
        for p in prompts.iter().filter(|p| existing.contains(&p.id)) {
            sqlx::query("UPDATE prompts SET copy_count=max(copy_count,?+(SELECT count(*) FROM copy_events WHERE prompt_id=?)),last_copied_at=CASE WHEN last_copied_at IS NULL OR last_copied_at<? THEN ? ELSE last_copied_at END WHERE id=?")
            .bind(p.copy_count-counts.get(&p.id).copied().unwrap_or(0)).bind(&p.id).bind(p.last_copied_at).bind(p.last_copied_at).bind(&p.id).execute(&mut *tx).await?;
        }
        for e in &h.events {
            let inserted = sqlx::query("INSERT OR IGNORE INTO copy_events VALUES(?,?,?,?,?)")
                .bind(&e.id)
                .bind(&e.prompt_id)
                .bind(e.copied_at)
                .bind(&e.copy_date)
                .bind(&e.source)
                .execute(&mut *tx)
                .await?
                .rows_affected();
            if inserted == 0 {
                if sqlx::query_as::<_, workspace::Event>("SELECT * FROM copy_events WHERE id=?")
                    .bind(&e.id)
                    .fetch_one(&mut *tx)
                    .await?
                    != *e
                {
                    return Err(AppError::Conflict("事件 ID 冲突".into()));
                }
                continue;
            }
            sqlx::query("UPDATE daily_copy_stats SET copy_count=copy_count+1 WHERE copy_date=?")
                .bind(&e.copy_date)
                .execute(&mut *tx)
                .await?;
            if existing.contains(&e.prompt_id) {
                sqlx::query("UPDATE prompts SET copy_count=copy_count+1 WHERE id=?")
                    .bind(&e.prompt_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        Ok(())
    }
}
