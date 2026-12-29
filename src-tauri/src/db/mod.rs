mod legacy_upgrade;
use std::{path::Path, time::Duration};

use chrono::Utc;
use sqlx::{
    Connection, SqliteConnection, SqlitePool,
    migrate::Migrator,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::domain::errors::AppError;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

pub async fn open_existing_glossary(
    path: &Path,
    read_only: bool,
) -> Result<SqliteConnection, AppError> {
    if !path.is_file() {
        return Err(AppError::Validation(
            "找不到 PromptDock 数据库。请先打开桌面应用，或用 --db 指定现有数据库".into(),
        ));
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(read_only)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5));
    let mut connection = SqliteConnection::connect_with(&options).await?;
    let migrated: bool = sqlx::query_scalar(
        "SELECT count(*) = 2 FROM sqlite_schema WHERE type='table' AND name IN ('_sqlx_migrations','glossary')",
    )
    .fetch_one(&mut connection)
    .await?;
    let migration = MIGRATOR.iter().find(|migration| migration.version == 20);
    if migrated && let Some(migration) = migration {
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM _sqlx_migrations WHERE version = 20 AND success AND checksum = ?)",
        )
        .bind(migration.checksum.as_ref())
        .fetch_one(&mut connection)
        .await?;
        if valid {
            return Ok(connection);
        }
    }
    Err(AppError::Validation(
        "数据库没有兼容的术语表。请先用 PromptDock V2 打开并升级数据库".into(),
    ))
}

const DEFAULT_CATEGORIES: [(&str, &str, &str, &str); 6] = [
    (
        "10000000-0000-4000-8000-000000000001",
        "技术研发",
        "code",
        "#5776CF",
    ),
    (
        "10000000-0000-4000-8000-000000000002",
        "投资研究",
        "chart",
        "#478CA2",
    ),
    (
        "10000000-0000-4000-8000-000000000003",
        "产品规划",
        "layers",
        "#9A70C0",
    ),
    (
        "10000000-0000-4000-8000-000000000004",
        "内容创作",
        "video",
        "#CF855B",
    ),
    (
        "10000000-0000-4000-8000-000000000005",
        "商业运营",
        "bag",
        "#B28C49",
    ),
    (
        "10000000-0000-4000-8000-000000000006",
        "通用效率",
        "sparkles",
        "#6687AE",
    ),
];

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    pub async fn connect_path(path: impl AsRef<Path>) -> Result<Self, AppError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;

        legacy_upgrade::run(&pool, path, &MIGRATOR).await?;
        seed_default_categories(&pool).await?;

        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub async fn close(self) {
        self.pool.close().await;
    }
}

async fn seed_default_categories(pool: &SqlitePool) -> Result<(), AppError> {
    let mut transaction = pool.begin().await?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM categories")
        .fetch_one(&mut *transaction)
        .await?;
    if count == 0 {
        let now = Utc::now().timestamp_millis();
        for (sort_order, (id, name, icon, color)) in DEFAULT_CATEGORIES.iter().enumerate() {
            sqlx::query(
                "INSERT INTO categories (id, name, icon, color, sort_order, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(name)
            .bind(icon)
            .bind(color)
            .bind(sort_order as i64)
            .bind(now)
            .bind(now)
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await?;
    Ok(())
}
