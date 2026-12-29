use std::{borrow::Cow, path::Path};

use sqlx::{
    SqliteConnection, SqlitePool,
    migrate::{MigrateError, Migration, MigrationType, Migrator},
};
use uuid::Uuid;

use crate::domain::errors::AppError;

const PIN_MIGRATION_VERSION: i64 = 7;

type AppliedMigration = (i64, Vec<u8>, bool);

pub(super) async fn run(
    pool: &SqlitePool,
    path: &Path,
    migrator: &Migrator,
) -> Result<(), AppError> {
    let mut connection = pool.acquire().await?;
    let history = legacy_history(&mut connection, migrator).await?;
    let existing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%')",
    ).fetch_one(&mut *connection).await?;
    let mut upgrading = existing;
    if existing {
        let ledger: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='_sqlx_migrations')",
        )
        .fetch_one(&mut *connection)
        .await?;
        if ledger {
            upgrading = !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM _sqlx_migrations WHERE version=20 AND success)",
            )
            .fetch_one(&mut *connection)
            .await?;
        }
    }
    if !upgrading && existing {
        migrator.run_direct(&mut *connection).await?;
        return Ok(());
    }
    let revision: i64 = sqlx::query_scalar("PRAGMA data_version")
        .fetch_one(&mut *connection)
        .await?;
    if upgrading {
        verify_integrity(&mut connection).await?;
        backup_legacy_database(&mut connection, path).await?;
    }
    let mut transaction = sqlx::Connection::begin_with(&mut *connection, "BEGIN IMMEDIATE").await?;
    if sqlx::query_scalar::<_, i64>("PRAGMA data_version")
        .fetch_one(&mut *transaction)
        .await?
        != revision
    {
        return Err(AppError::Conflict("备份时数据库已更改，请重新启动".into()));
    }
    if history.is_some() {
        // The legacy v7 ran a different script. Save the original row, then let
        // SQLx execute and record the canonical v7 in the same outer transaction.
        sqlx::raw_sql(
            "CREATE TEMP TABLE old_migration_seven AS SELECT * FROM _sqlx_migrations WHERE version = 7;
             DELETE FROM _sqlx_migrations WHERE version = 7;",
        )
        .execute(&mut *transaction)
        .await?;
    }
    migrator.run_direct(&mut *transaction).await?;
    if history.is_some() {
        sqlx::raw_sql(
            "INSERT INTO legacy_upgrade_migration_history
             (version, description, installed_on, success, checksum, execution_time)
         SELECT version, description, installed_on, success, checksum, execution_time FROM old_migration_seven;
         DROP TABLE old_migration_seven;
         INSERT INTO legacy_upgrade_pin_order (prompt_id, pin_order)
         SELECT id, pin_order FROM prompts WHERE is_pinned = 1;
            ",
        ).execute(&mut *transaction).await?;
    }
    let started = chrono::Local::now();
    sqlx::query("INSERT INTO usage_start VALUES (1,?,?)")
        .bind(started.timestamp_millis())
        .bind(started.format("%Y-%m-%d").to_string())
        .execute(&mut *transaction)
        .await?;
    verify_integrity(&mut transaction).await?;
    transaction.commit().await?;
    Ok(())
}

async fn legacy_history(
    connection: &mut SqliteConnection,
    migrator: &Migrator,
) -> Result<Option<Vec<AppliedMigration>>, AppError> {
    let ledger_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = '_sqlx_migrations')",
    )
    .fetch_one(&mut *connection)
    .await?;
    if !ledger_exists {
        return Ok(None);
    }
    let history: Vec<AppliedMigration> =
        sqlx::query_as("SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *connection)
            .await?;
    let Some((_, checksum, _)) = history.iter().find(|row| row.0 == PIN_MIGRATION_VERSION) else {
        return Ok(None);
    };
    let canonical = migrator
        .iter()
        .find(|migration| migration.version == PIN_MIGRATION_VERSION);
    if canonical.is_some_and(|migration| migration.checksum.as_ref() == checksum.as_slice()) {
        return Ok(None);
    }

    let legacy = Migration::new(
        PIN_MIGRATION_VERSION,
        Cow::Borrowed("unlimited sticky pins"),
        MigrationType::Simple,
        Cow::Borrowed(include_str!("legacy_0007_unlimited_sticky_pins.sql")),
        false,
    );
    let versions: Vec<i64> = history.iter().map(|row| row.0).collect();
    if legacy.checksum.as_ref() != checksum.as_slice()
        || !matches!(versions.as_slice(), [1, 2, 3, 7] | [1, 2, 3, 4, 7])
    {
        return Err(MigrateError::VersionMismatch(PIN_MIGRATION_VERSION).into());
    }
    for (version, checksum, success) in &history {
        if !success {
            return Err(MigrateError::Dirty(*version).into());
        }
        if *version != PIN_MIGRATION_VERSION
            && !migrator.iter().any(|migration| {
                migration.version == *version && migration.checksum.as_ref() == checksum.as_slice()
            })
        {
            return Err(MigrateError::VersionMismatch(*version).into());
        }
    }
    Ok(Some(history))
}

async fn verify_integrity(connection: &mut SqliteConnection) -> Result<(), AppError> {
    let result: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&mut *connection)
        .await?;
    let has_broken_reference = sqlx::query("PRAGMA foreign_key_check")
        .fetch_optional(&mut *connection)
        .await?
        .is_some();
    if result != ["ok"] || has_broken_reference {
        return Err(AppError::Conflict("旧库完整性检查失败，已中止升级".into()));
    }
    Ok(())
}

async fn backup_legacy_database(
    connection: &mut SqliteConnection,
    path: &Path,
) -> Result<(), AppError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let directory = parent.join("backups");
    std::fs::create_dir_all(&directory)?;
    let backup = directory.join(format!("before-workspace-{}.sqlite3", Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&backup)?;
    let destination = backup
        .to_str()
        .ok_or_else(|| AppError::Validation("数据库备份路径编码无效".into()))?;
    sqlx::query("VACUUM INTO ?")
        .bind(destination)
        .execute(connection)
        .await?;
    file.sync_all()?;
    drop(file);
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&backup)
        .read_only(true);
    let mut snapshot = <SqliteConnection as sqlx::Connection>::connect_with(&options).await?;
    verify_integrity(&mut snapshot).await?;
    Ok(())
}
