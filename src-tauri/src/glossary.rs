use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::domain::errors::AppError;

const BUILTINS: &str = include_str!("../../src/features/workspace/terms.json");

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
pub async fn terms(c: &mut SqliteConnection) -> Result<Vec<Term>, AppError> {
    sqlx::query_scalar::<_, String>("SELECT entry FROM glossary ORDER BY rowid")
        .fetch_all(c)
        .await?
        .iter()
        .map(|s| Ok(serde_json::from_str(s)?))
        .collect()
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

async fn catalog(c: &mut SqliteConnection) -> Result<Vec<Term>, AppError> {
    let mut result: Vec<Term> = serde_json::from_str(BUILTINS)?;
    let slots: HashMap<_, _> = result
        .iter()
        .enumerate()
        .map(|(index, term)| (term.id.clone(), index))
        .collect();
    for term in terms(c).await? {
        if let Some(&index) = slots.get(&term.id) {
            result[index] = term;
        } else {
            result.push(term);
        }
    }
    Ok(result)
}

pub fn valid_role(role: &str) -> bool {
    matches!(role, "前端" | "后端" | "设计" | "产品")
}

fn normalized(s: &str) -> String {
    s.nfkc()
        .flat_map(char::to_lowercase)
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn name_key(term: &Term) -> (String, String) {
    (term.role.clone(), normalized(&term.name))
}

fn same_name(a: &Term, b: &Term) -> bool {
    a.role == b.role && normalized(&a.name) == normalized(&b.name)
}

pub async fn save_from_desktop(
    c: &mut SqliteConnection,
    term: &Term,
    previous: Option<&Term>,
) -> Result<(), AppError> {
    let current = catalog(c).await?;
    if let Some(previous) = previous {
        let saved = current.iter().find(|item| item.id == term.id);
        if saved != Some(previous) {
            return Err(AppError::Conflict(
                "术语已有新版本。请重新打开编辑窗口".into(),
            ));
        }
    }
    if current
        .iter()
        .any(|item| item.id != term.id && same_name(item, term))
    {
        return Err(AppError::Conflict("此分类已有同名术语".into()));
    }
    store_term(c, term).await
}

fn search_text(s: &str) -> String {
    normalized(s)
        .chars()
        .filter(|c| !matches!(c, '。' | '、' | ',' | '!' | '?'))
        .collect()
}

fn score(term: &Term, query: &str, pairs: &[String]) -> usize {
    let name = search_text(&term.name);
    let english = search_text(&term.en);
    if query.is_empty() || name == query || english == query {
        return 400;
    }
    if name.contains(query) || english.contains(query) {
        return 300;
    }
    if search_text(&term.keys).contains(query) {
        return 200;
    }
    let prose = search_text(
        &[
            &term.name, &term.en, &term.keys, &term.def, &term.diff, &term.line,
        ]
        .map(String::as_str)
        .join(" "),
    );
    if prose.contains(query) {
        return 100;
    }
    pairs
        .iter()
        .filter(|pair| prose.contains(pair.as_str()))
        .count()
        .min(99)
}

pub async fn search(
    c: &mut SqliteConnection,
    query: &str,
    role: Option<&str>,
) -> Result<Vec<Term>, AppError> {
    if role.is_some_and(|role| !valid_role(role)) {
        return Err(AppError::Validation(
            "分类须为后端、前端、设计或产品".into(),
        ));
    }
    let query = search_text(query);
    let pairs: Vec<String> = query
        .chars()
        .collect::<Vec<_>>()
        .windows(2)
        .filter(|pair| pair.iter().all(|c| ('\u{3400}'..='\u{9fff}').contains(c)))
        .map(|pair| pair.iter().collect())
        .collect();
    let mut matches: Vec<_> = catalog(c)
        .await?
        .into_iter()
        .filter(|term| role.is_none_or(|role| term.role == role))
        .filter_map(|term| {
            let rank = score(&term, &query, &pairs);
            (rank != 0).then_some((rank, term))
        })
        .collect();
    matches.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
    Ok(matches.into_iter().map(|(_, term)| term).collect())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTerm {
    pub role: String,
    pub name: String,
    pub def: String,
    pub line: String,
    #[serde(default)]
    pub en: String,
    #[serde(default)]
    pub keys: String,
    #[serde(default)]
    pub diff: String,
}

impl From<NewTerm> for Term {
    fn from(input: NewTerm) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            role: input.role,
            name: input.name.trim().to_owned(),
            def: input.def,
            line: input.line,
            en: input.en,
            keys: input.keys,
            diff: input.diff,
            fav: false,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedTerm {
    pub name: String,
    pub role: String,
    pub existing_id: String,
}

#[derive(Serialize)]
pub struct AddResult {
    pub added: Vec<Term>,
    pub skipped: Vec<SkippedTerm>,
}

pub async fn add_batch(
    c: &mut SqliteConnection,
    inputs: Vec<NewTerm>,
) -> Result<AddResult, AppError> {
    if inputs.is_empty() {
        return Err(AppError::Validation("批量新增至少需要一个术语".into()));
    }
    let candidates = inputs.into_iter().map(Term::from).collect::<Vec<_>>();
    for (index, candidate) in candidates.iter().enumerate() {
        candidate.validate().map_err(|error| {
            AppError::Validation(format!("第 {} 条术语无效。{error}", index + 1))
        })?;
    }
    let mut tx = c.begin_with("BEGIN IMMEDIATE").await?;
    let mut names: HashMap<_, _> = catalog(&mut tx)
        .await?
        .into_iter()
        .map(|term| (name_key(&term), term.id))
        .collect();
    let mut result = AddResult {
        added: Vec::new(),
        skipped: Vec::new(),
    };
    for term in candidates {
        let key = name_key(&term);
        if let Some(id) = names.get(&key) {
            result.skipped.push(SkippedTerm {
                name: term.name,
                role: term.role,
                existing_id: id.clone(),
            });
            continue;
        }
        store_term(&mut tx, &term).await?;
        names.insert(key, term.id.clone());
        result.added.push(term);
    }
    tx.commit().await?;
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TermPatch {
    pub role: Option<String>,
    pub name: Option<String>,
    pub en: Option<String>,
    pub keys: Option<String>,
    pub def: Option<String>,
    pub diff: Option<String>,
    pub line: Option<String>,
    pub fav: Option<bool>,
}

impl TermPatch {
    fn apply(self, term: &mut Term) -> Result<(), AppError> {
        if self.name.is_none()
            && self.role.is_none()
            && self.en.is_none()
            && self.keys.is_none()
            && self.def.is_none()
            && self.diff.is_none()
            && self.line.is_none()
            && self.fav.is_none()
        {
            return Err(AppError::Validation("至少提供一个需要修改的字段".into()));
        }
        if let Some(name) = self.name {
            term.name = name.trim().to_owned();
        }
        if let Some(role) = self.role {
            term.role = role;
        }
        if let Some(en) = self.en {
            term.en = en;
        }
        if let Some(keys) = self.keys {
            term.keys = keys;
        }
        if let Some(def) = self.def {
            term.def = def;
        }
        if let Some(diff) = self.diff {
            term.diff = diff;
        }
        if let Some(line) = self.line {
            term.line = line;
        }
        if let Some(fav) = self.fav {
            term.fav = fav;
        }
        term.validate()
    }
}

pub async fn update(
    c: &mut SqliteConnection,
    id: &str,
    patch: TermPatch,
) -> Result<Term, AppError> {
    let mut tx = c.begin_with("BEGIN IMMEDIATE").await?;
    let current = catalog(&mut tx).await?;
    let mut term = current
        .iter()
        .find(|item| item.id == id)
        .cloned()
        .ok_or(AppError::NotFound("术语"))?;
    let original = term.clone();
    patch.apply(&mut term)?;
    if !same_name(&original, &term)
        && current
            .iter()
            .any(|item| item.id != id && same_name(item, &term))
    {
        return Err(AppError::Conflict("此分类已有同名术语".into()));
    }
    if original != term {
        store_term(&mut tx, &term).await?;
    }
    tx.commit().await?;
    Ok(term)
}
