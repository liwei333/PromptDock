use std::path::{Path, PathBuf};

use cap_fs_ext::DirExt;
use cap_fs_ext::MetadataExt;
use cap_std::fs::Dir;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use crate::domain::errors::AppError;

use super::{
    domain::{PendingRelocation, RelocationPlan, Settlement, SkillLibrary},
    import_persistence::sync_dir,
    repositories::SkillHubRepository,
    security::{cap_identity, open_verified_root, validate_library_root, verify_stored_root},
};

mod cross_volume;
mod tree;

impl RelocationPlan {
    fn hash(&self) -> Result<String, AppError> {
        let mut unsigned = self.clone();
        unsigned.plan_hash.clear();
        let bytes = serde_json::to_vec(&unsigned).map_err(|_| conflict())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    fn paths(&self) -> Result<(&Path, &Path, &std::ffi::OsStr), AppError> {
        let original = Path::new(&self.original_path);
        let parent = original.parent().ok_or_else(conflict)?;
        let name = original.file_name().ok_or_else(conflict)?;
        let destination_parent = Path::new(&self.destination_parent);
        if !parent.is_absolute()
            || !destination_parent.is_absolute()
            || parent == destination_parent
            || destination_parent.starts_with(original)
            || destination_parent.join(name) != Path::new(&self.destination_path)
        {
            return Err(conflict());
        }
        Ok((parent, destination_parent, name))
    }
}

#[derive(sqlx::FromRow)]
struct RelocationRow {
    id: String,
    library_id: String,
    plan_json: String,
    plan_hash: String,
    rollback_requested: bool,
}

const PREPARED: &str = "SELECT id, library_id, plan_json, plan_hash, rollback_requested
    FROM sh_library_relocations WHERE state = 'prepared'";

impl RelocationRow {
    fn decode(self) -> Result<PendingRelocation, AppError> {
        let plan: RelocationPlan = serde_json::from_str(&self.plan_json).map_err(|_| conflict())?;
        if plan.hash()? != self.plan_hash
            || plan.plan_hash != self.plan_hash
            || plan.library_id != self.library_id
        {
            return Err(conflict());
        }
        plan.paths()?;
        Ok(PendingRelocation {
            id: self.id,
            rollback_requested: self.rollback_requested,
            plan,
        })
    }
}

pub(crate) async fn pending(
    repo: &SkillHubRepository,
) -> Result<Option<PendingRelocation>, AppError> {
    sqlx::query_as::<_, RelocationRow>(PREPARED)
        .fetch_optional(repo.pool())
        .await?
        .map(RelocationRow::decode)
        .transpose()
}

pub(crate) async fn preview(
    repo: &SkillHubRepository,
    control: &Path,
    destination: &str,
) -> Result<RelocationPlan, AppError> {
    require_idle(repo.pool()).await?;
    let library = repo.get_library().await?.ok_or_else(stale)?;
    let control = control.to_owned();
    let destination = destination.to_owned();
    let plan = tokio::task::spawn_blocking(move || build_plan(&library, &control, destination))
        .await
        .map_err(|_| io())??;
    let mut connection = repo.pool().acquire().await?;
    check_binding(&mut connection, &plan).await?;
    Ok(plan)
}

fn build_plan(
    library: &SkillLibrary,
    control: &Path,
    destination: String,
) -> Result<RelocationPlan, AppError> {
    let original = Path::new(&library.canonical_path);
    let (parent, name) = original
        .parent()
        .zip(original.file_name())
        .ok_or_else(conflict)?;
    let parent_path = path_string(parent)?;
    let old = validate_library_root(parent_path)?;
    let new = validate_library_root(destination)?;
    let control = control.canonicalize().map_err(|_| io())?;
    let destination_path = new.canonical_path.join(name);
    let mut plan = RelocationPlan {
        library_id: library.id.clone(),
        original_path: library.canonical_path.clone(),
        destination_parent: path_string(&new.canonical_path)?,
        destination_path: path_string(&destination_path)?,
        plan_hash: String::new(),
        identity: library.identity.clone(),
        original_parent_identity: old.identity,
        destination_parent_identity: new.identity,
        cross_volume: None,
    };
    check_control(&plan, &control)?;
    let layout = Layout::open(&plan)?;
    if layout.moved {
        return Err(stale());
    }
    if layout.cross_volume {
        let source = layout
            .original
            .open_dir_nofollow(name)
            .map_err(|_| stale())?;
        if cap_identity(&source.dir_metadata().map_err(|_| stale())?) != plan.identity {
            return Err(stale());
        }
        plan.cross_volume = Some(tree::capture(&source)?);
        if Layout::open(&plan)?.moved {
            return Err(stale());
        }
    }
    plan.plan_hash = plan.hash()?;
    Ok(plan)
}

pub(crate) async fn confirm(
    repo: &SkillHubRepository,
    control: &Path,
    destination: &str,
    plan_hash: &str,
) -> Result<(), AppError> {
    let plan = preview(repo, control, destination).await?;
    if plan.plan_hash != plan_hash {
        return Err(stale());
    }
    let mut tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    if sqlx::query_as::<_, RelocationRow>(PREPARED)
        .fetch_optional(&mut *tx)
        .await?
        .is_some()
    {
        return Err(pending_error());
    }
    check_binding(&mut tx, &plan).await?;
    let id = uuid::Uuid::new_v4().to_string();
    let json = serde_json::to_string(&plan).map_err(|_| conflict())?;
    sqlx::query(
        "INSERT INTO sh_library_relocations (id, library_id, plan_json, plan_hash, state, created_at)
         VALUES (?, ?, ?, ?, 'prepared', ?)",
    )
    .bind(&id)
    .bind(&plan.library_id)
    .bind(&json)
    .bind(&plan.plan_hash)
    .bind(chrono::Utc::now().timestamp_millis())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    settle(repo, control, &id, Settlement::Resume).await
}

pub(crate) async fn settle(
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
    action: Settlement,
) -> Result<(), AppError> {
    if matches!(action, Settlement::Cancel) && request_cancel(repo, control, id).await? {
        return Ok(());
    }
    complete(repo, control, id, true).await.map(|_| ())
}

pub(crate) async fn recover(repo: &SkillHubRepository, control: &Path) -> Result<bool, AppError> {
    let Some(operation) = pending(repo).await? else {
        return Ok(false);
    };
    complete(repo, control, &operation.id, false).await
}

async fn load_pending(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<PendingRelocation, AppError> {
    sqlx::query_as::<_, RelocationRow>(PREPARED)
        .fetch_optional(conn)
        .await?
        .filter(|row| row.id == id)
        .ok_or_else(stale)?
        .decode()
}

async fn request_cancel(
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
) -> Result<bool, AppError> {
    let mut tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let operation = load_pending(&mut tx, id).await?;
    if operation.rollback_requested {
        return Ok(false);
    }
    let plan = operation.plan;
    check_current_library(&mut tx, &plan).await?;
    if plan.cross_volume.is_some() {
        let recorded = cross_volume::receipt(&mut tx, id).await?.is_some();
        if recorded {
            mark_rollback(&mut tx, id).await?;
        } else {
            owned_parent(&plan, false)?.ok_or_else(conflict)?;
            finish(&mut tx, id, "cancelled").await?;
        }
        tx.commit().await?;
        return Ok(!recorded);
    }
    let (parent, _, name) = plan.paths()?;
    let original = open_parent(parent, &plan.original_parent_identity)?;
    if entry_identity(&original, name)?.as_deref() == Some(&plan.identity) {
        // The source never moved. Cancellation does not depend on an
        // available destination parent or on the target still being empty.
        finish(&mut tx, id, "cancelled").await?;
        tx.commit().await?;
        return Ok(true);
    }
    check_control(&plan, &control.canonicalize().map_err(|_| io())?)?;
    if !Layout::open(&plan)?.moved {
        return Err(conflict());
    }
    mark_rollback(&mut tx, id).await?;
    tx.commit().await?;
    Ok(false)
}

async fn mark_rollback(conn: &mut SqliteConnection, id: &str) -> Result<(), AppError> {
    sqlx::query("UPDATE sh_library_relocations SET rollback_requested = 1 WHERE id = ? AND state = 'prepared'")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn complete(
    repo: &SkillHubRepository,
    control: &Path,
    id: &str,
    allow_move: bool,
) -> Result<bool, AppError> {
    let mut tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let operation = load_pending(&mut tx, id).await?;
    if operation.plan.cross_volume.is_some() {
        return cross_volume::settle(repo, tx, control, operation, allow_move).await;
    }
    let plan = operation.plan;
    check_control(&plan, &control.canonicalize().map_err(|_| io())?)?;
    let forward = !operation.rollback_requested;
    if forward {
        check_binding(&mut tx, &plan).await?;
    } else {
        check_current_library(&mut tx, &plan).await?;
    }
    let owner = match owned_parent(&plan, forward)? {
        Some(owner) => owner,
        None if allow_move || !forward => {
            let layout = Layout::open(&plan)?;
            if layout.moved == forward {
                return Err(conflict());
            }
            layout.rename(&plan, !forward)?;
            owned_parent(&plan, forward)?.ok_or_else(conflict)?
        }
        None => return Ok(false),
    };
    sync_dir(&owner).map_err(|_| io())?;
    // A later, unrelated change on the vacated side does not invalidate
    // the verified directory at its final location.
    if let Ok(other) = open_plan_parent(&plan, !forward) {
        sync_dir(&other).map_err(|_| io())?;
    }
    let terminal = if forward {
        switch_binding(&mut tx, &plan, &plan.identity).await?;
        "committed"
    } else {
        "cancelled"
    };
    finish(&mut tx, id, terminal).await?;
    if owned_parent(&plan, forward)?.is_none() {
        return Err(conflict());
    }
    tx.commit().await?;
    Ok(true)
}

async fn switch_binding(
    conn: &mut SqliteConnection,
    plan: &RelocationPlan,
    identity: &str,
) -> Result<(), AppError> {
    let now = chrono::Utc::now().timestamp_millis();
    let changed = sqlx::query(
        "UPDATE sh_libraries SET canonical_path = ?, display_path = ?, identity = ?,
         status = 'ready', error_code = NULL, error_message = NULL,
         validated_at = ?, updated_at = MAX(updated_at, ?) WHERE id = ? AND active = 1
         AND canonical_path = ? AND identity = ?",
    )
    .bind(&plan.destination_path)
    .bind(&plan.destination_path)
    .bind(identity)
    .bind(now)
    .bind(now)
    .bind(&plan.library_id)
    .bind(&plan.original_path)
    .bind(&plan.identity)
    .execute(conn)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(conflict());
    }
    Ok(())
}

async fn finish(conn: &mut SqliteConnection, id: &str, terminal: &str) -> Result<(), AppError> {
    let changed = sqlx::query(
        "UPDATE sh_library_relocations SET state = ?, finished_at = MAX(created_at, ?)
         WHERE id = ? AND state = 'prepared'",
    )
    .bind(terminal)
    .bind(chrono::Utc::now().timestamp_millis())
    .bind(id)
    .execute(conn)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(conflict());
    }
    Ok(())
}

async fn check_current_library(
    conn: &mut SqliteConnection,
    plan: &RelocationPlan,
) -> Result<(), AppError> {
    let current: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_libraries WHERE id = ? AND active = 1
             AND canonical_path = ? AND identity = ?)",
    )
    .bind(&plan.library_id)
    .bind(&plan.original_path)
    .bind(&plan.identity)
    .fetch_one(&mut *conn)
    .await?;
    if !current {
        return Err(stale());
    }
    Ok(())
}

async fn check_binding(conn: &mut SqliteConnection, plan: &RelocationPlan) -> Result<(), AppError> {
    check_current_library(conn, plan).await?;
    let other_roots: Vec<String> =
        sqlx::query_scalar("SELECT canonical_path FROM sh_libraries WHERE id <> ?")
            .bind(&plan.library_id)
            .fetch_all(&mut *conn)
            .await?;
    let source = Path::new(&plan.original_path);
    let target = Path::new(&plan.destination_path);
    if other_roots
        .iter()
        .map(Path::new)
        .any(|other| overlaps(other, source) || overlaps(other, target))
    {
        return Err(AppError::skill_hub(
            "LIBRARY_RELOCATION_BLOCKED",
            "原位置或新位置与已配置的另一中央库重叠",
        ));
    }
    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_import_operations WHERE library_id = ?
              AND state NOT IN ('cleanup_done', 'failed', 'cancelled'))
          OR EXISTS(SELECT 1 FROM sh_skill_restore_operations r JOIN sh_skills s ON s.id = r.skill_id
              WHERE s.library_id = ? AND r.state = 'prepared')
          OR EXISTS(SELECT 1 FROM sh_skill_migrations m
              LEFT JOIN sh_skill_migration_archives a ON a.migration_id = m.id
              WHERE m.library_id = ? AND m.ended_at IS NULL
              AND (a.state IS NULL OR a.state IN ('prepared', 'restoring')))",
    )
    .bind(&plan.library_id)
    .bind(&plan.library_id)
    .bind(&plan.library_id)
    .fetch_one(&mut *conn)
    .await?;
    if blocked {
        return Err(AppError::skill_hub(
            "LIBRARY_RELOCATION_BLOCKED",
            "请先完成当前库的导入、迁移或版本恢复",
        ));
    }
    let migration_paths: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT json_extract(m.plan_json, '$.source.canonicalPath'),
                json_extract(m.plan_json, '$.sourceParentPath'), a.archive_name
         FROM sh_skill_migrations m LEFT JOIN sh_skill_migration_archives a ON a.migration_id = m.id
         WHERE m.ended_at IS NULL",
    )
    .fetch_all(conn)
    .await?;
    for (original, parent, archive) in migration_paths {
        let original = original.map(PathBuf::from).ok_or_else(conflict)?;
        if !original.is_absolute() {
            return Err(conflict());
        }
        let archive = match (parent, archive) {
            (Some(parent), Some(name))
                if Path::new(&parent).is_absolute()
                    && Path::new(&name)
                        .file_name()
                        .is_some_and(|file| file == name.as_str()) =>
            {
                Some(Path::new(&parent).join(name))
            }
            (_, None) => None,
            _ => return Err(conflict()),
        };
        if std::iter::once(original)
            .chain(archive)
            .any(|path| overlaps(&path, source) || overlaps(&path, target))
        {
            return Err(AppError::skill_hub(
                "LIBRARY_RELOCATION_BLOCKED",
                "原位置或新位置与待处理的迁移来源或归档重叠",
            ));
        }
    }
    Ok(())
}

struct Layout {
    original: Dir,
    destination: Dir,
    moved: bool,
    cross_volume: bool,
}

impl Layout {
    fn open(plan: &RelocationPlan) -> Result<Self, AppError> {
        let (old, new, name) = plan.paths()?;
        let original = open_parent(old, &plan.original_parent_identity)?;
        let destination = open_parent(new, &plan.destination_parent_identity)?;
        if plan.original_parent_identity == plan.destination_parent_identity {
            return Err(conflict());
        }
        let moved = match (
            entry_identity(&original, name)?,
            entry_identity(&destination, name)?,
        ) {
            (Some(identity), None) if identity == plan.identity => false,
            (None, Some(identity)) if identity == plan.identity => true,
            _ => return Err(conflict()),
        };
        let entry_parent = if moved { &destination } else { &original };
        let root = entry_parent.symlink_metadata(name).map_err(|_| stale())?;
        let old_device = original.dir_metadata().map_err(|_| io())?.dev();
        let new_device = destination.dir_metadata().map_err(|_| io())?.dev();
        if root.dev() != if moved { new_device } else { old_device } {
            return Err(cross_volume_unsupported());
        }
        if cap_identity(&root) != plan.identity {
            return Err(stale());
        }
        Ok(Self {
            original,
            destination,
            moved,
            cross_volume: old_device != new_device,
        })
    }

    fn rename(&self, plan: &RelocationPlan, reverse: bool) -> Result<(), AppError> {
        if self.cross_volume {
            return Err(cross_volume_unsupported());
        }
        let (old, new, name) = plan.paths()?;
        let (source, target) = if reverse {
            (&self.destination, &self.original)
        } else {
            (&self.original, &self.destination)
        };
        let source_fd = source.try_clone().map_err(|_| io())?.into_std_file();
        let target_fd = target.try_clone().map_err(|_| io())?.into_std_file();
        if verify_stored_root(old, &plan.original_parent_identity)? != old
            || verify_stored_root(new, &plan.destination_parent_identity)? != new
            || entry_identity(source, name)?.as_deref() != Some(&plan.identity)
        {
            return Err(stale());
        }
        // Keep the SQLite writer lock through the synchronous rename.
        rustix::fs::renameat_with(
            &source_fd,
            name,
            &target_fd,
            name,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|error| {
            if error == rustix::io::Errno::EXIST {
                conflict()
            } else {
                io()
            }
        })
    }
}

fn owned_parent(plan: &RelocationPlan, destination: bool) -> Result<Option<Dir>, AppError> {
    let (_, _, name) = plan.paths()?;
    let parent = open_plan_parent(plan, destination)?;
    let identity = entry_identity(&parent, name)?;
    Ok((identity.as_deref() == Some(&plan.identity)).then_some(parent))
}

fn open_plan_parent(plan: &RelocationPlan, destination: bool) -> Result<Dir, AppError> {
    let (old, new, _) = plan.paths()?;
    if destination {
        open_parent(new, &plan.destination_parent_identity)
    } else {
        open_parent(old, &plan.original_parent_identity)
    }
}

fn open_parent(path: &Path, identity: &str) -> Result<Dir, AppError> {
    if verify_stored_root(path, identity)? != path {
        return Err(stale());
    }
    open_verified_root(path, identity)
}

fn entry_identity(parent: &Dir, name: &std::ffi::OsStr) -> Result<Option<String>, AppError> {
    match parent.symlink_metadata(PathBuf::from(name)) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            Ok(Some(cap_identity(&metadata)))
        }
        Ok(_) => Err(conflict()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(io()),
    }
}

fn check_control(plan: &RelocationPlan, control: &Path) -> Result<(), AppError> {
    let source = Path::new(&plan.original_path);
    let target = Path::new(&plan.destination_path);
    if overlaps(control, source) || overlaps(control, target) {
        return Err(conflict());
    }
    Ok(())
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn path_string(path: &Path) -> Result<String, AppError> {
    path.to_str().map(str::to_owned).ok_or_else(conflict)
}

fn stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "中央库迁移计划已过期，请重新预览")
}

fn conflict() -> AppError {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_CONFLICT",
        "无法确认原中央库和新位置的目录归属",
    )
}

fn cross_volume_unsupported() -> AppError {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_CROSS_VOLUME",
        "跨卷中央库移动暂未开放，请选择同一卷的新位置",
    )
}

pub(crate) async fn require_idle(pool: &sqlx::SqlitePool) -> Result<(), AppError> {
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_library_relocations WHERE state = 'prepared')",
    )
    .fetch_one(pool)
    .await?;
    if pending {
        return Err(pending_error());
    }
    Ok(())
}

fn pending_error() -> AppError {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_PENDING",
        "请先处理未完成的中央库位置迁移",
    )
}

fn io() -> AppError {
    AppError::skill_hub("LIBRARY_RELOCATION_IO", "无法安全移动中央库目录")
}
