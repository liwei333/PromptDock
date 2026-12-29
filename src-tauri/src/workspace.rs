use crate::{
    domain::errors::{AppError, ErrorPayload},
    state::AppState,
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqliteConnection};
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Term {
    pub id: String,
    pub role: String,
    pub name: String,
    pub en: String,
    pub keys: String,
    pub def: String,
    pub diff: String,
    pub line: String,
    pub fav: bool,
}
impl Term {
    pub fn validate(&self) -> Result<(), AppError> {
        if !matches!(self.role.as_str(), "前端" | "后端" | "设计" | "产品")
            || [&self.id, &self.name, &self.def, &self.line]
                .iter()
                .any(|v| v.trim().is_empty())
            || self.name.chars().count() > 80
            || self.id.len() > 100
            || serde_json::to_vec(self)?.len() > 64000
        {
            return Err(AppError::Validation(
                "请检查术语名称、分类、释义和例句".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, FromRow, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub prompt_id: String,
    pub copied_at: i64,
    pub copy_date: String,
    pub source: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub started_at: i64,
    pub local_date: String,
    pub daily: Vec<(String, i64)>,
    pub events: Vec<Event>,
}
impl History {
    pub async fn read(c: &mut SqliteConnection) -> Result<Self, AppError> {
        let (started_at, local_date) =
            sqlx::query_as("SELECT started_at,local_date FROM usage_start")
                .fetch_one(&mut *c)
                .await?;
        let daily =
            sqlx::query_as("SELECT copy_date,copy_count FROM daily_copy_stats ORDER BY copy_date")
                .fetch_all(&mut *c)
                .await?;
        let events = sqlx::query_as("SELECT * FROM copy_events ORDER BY copied_at DESC,id")
            .fetch_all(c)
            .await?;
        Ok(Self {
            started_at,
            local_date,
            daily,
            events,
        })
    }
}
pub async fn terms(c: &mut SqliteConnection) -> Result<Vec<Term>, AppError> {
    sqlx::query_scalar::<_, String>("SELECT entry FROM glossary ORDER BY rowid")
        .fetch_all(c)
        .await?
        .iter()
        .map(|s| Ok(serde_json::from_str(s)?))
        .collect()
}
#[tauri::command]
pub async fn list_terms(state: State<'_, AppState>) -> Result<Vec<Term>, ErrorPayload> {
    let mut c = state
        .database
        .pool()
        .acquire()
        .await
        .map_err(AppError::from)?;
    Ok(terms(&mut c).await?)
}
pub async fn store_term(c: &mut SqliteConnection, term: &Term) -> Result<(), AppError> {
    term.validate()?;
    sqlx::query(
        "INSERT INTO glossary VALUES(?,?) ON CONFLICT(id) DO UPDATE SET entry=excluded.entry",
    )
    .bind(&term.id)
    .bind(serde_json::to_string(term)?)
    .execute(c)
    .await?;
    Ok(())
}
#[tauri::command]
pub async fn save_term(
    app: AppHandle,
    state: State<'_, AppState>,
    term: Term,
) -> Result<(), ErrorPayload> {
    let mut c = state
        .database
        .pool()
        .acquire()
        .await
        .map_err(AppError::from)?;
    store_term(&mut c, &term).await?;
    let _ = app.emit("terms-changed", ());
    Ok(())
}
#[tauri::command]
pub async fn list_rules(state: State<'_, AppState>) -> Result<Vec<String>, ErrorPayload> {
    Ok(
        sqlx::query_scalar("SELECT text FROM rules ORDER BY rowid DESC")
            .fetch_all(state.database.pool())
            .await
            .map_err(AppError::from)?,
    )
}
pub async fn change_rule(
    c: &mut SqliteConnection,
    id: &str,
    rule: &str,
    enabled: bool,
) -> Result<(), AppError> {
    if rule.trim().is_empty() || rule.chars().count() > 800 {
        return Err(AppError::Validation("规则长度须为 1 到 800 字".into()));
    }
    if enabled {
        sqlx::query("INSERT OR IGNORE INTO rules VALUES(?)")
            .bind(rule)
            .execute(&mut *c)
            .await?;
        sqlx::query("INSERT OR IGNORE INTO prompt_rules VALUES(?,?)")
            .bind(id)
            .bind(rule)
            .execute(c)
            .await?;
    } else {
        sqlx::query("DELETE FROM prompt_rules WHERE prompt_id=? AND rule=?")
            .bind(id)
            .bind(rule)
            .execute(c)
            .await?;
    }
    Ok(())
}
#[tauri::command]
pub async fn set_rule(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    rule: String,
    enabled: bool,
) -> Result<(), ErrorPayload> {
    let mut tx = state
        .database
        .pool()
        .begin()
        .await
        .map_err(AppError::from)?;
    change_rule(&mut tx, &id, rule.trim(), enabled).await?;
    tx.commit().await.map_err(AppError::from)?;
    let _ = app.emit("prompts-changed", ());
    Ok(())
}

#[derive(Serialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    id: String,
    title: String,
    copy_count: i64,
    last_copied_at: Option<i64>,
}
#[tauri::command]
pub async fn usage_report(
    state: State<'_, AppState>,
) -> Result<(History, Vec<UsageRow>), ErrorPayload> {
    let mut tx = state
        .database
        .pool()
        .begin()
        .await
        .map_err(AppError::from)?;
    let history = History::read(&mut tx).await?;
    let rows =
        sqlx::query_as("SELECT id,title,copy_count,last_copied_at FROM prompts ORDER BY title,id")
            .fetch_all(&mut *tx)
            .await
            .map_err(AppError::from)?;
    Ok((history, rows))
}
