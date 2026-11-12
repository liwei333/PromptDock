use std::{ffi::OsStr, path::Path};

use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use sqlx::{Sqlite, SqliteConnection, Transaction};
use uuid::Uuid;

use crate::skill_hub::directory_move::rename_directory_noreplace;

use super::{
    AppError, Layout, PendingRelocation, RelocationPlan, SkillHubRepository, cap_identity,
    check_binding, check_control, check_current_library, conflict, entry_identity, finish, io,
    load_pending, open_plan_parent, stale, switch_binding, sync_dir, tree,
};

const COPY_NAME: &str = "library";

#[derive(Clone, PartialEq, Eq, sqlx::FromRow)]
pub(super) struct Receipt {
    container_name: String,
    container_identity: String,
    candidate_identity: String,
    candidate_sha256: String,
}

pub(super) async fn receipt(
    conn: &mut SqliteConnection,
    id: &str,
) -> Result<Option<Receipt>, AppError> {
    Ok(sqlx::query_as(
        "SELECT container_name, container_identity, candidate_identity, candidate_sha256
         FROM sh_library_relocation_copies WHERE relocation_id = ?",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?)
}

pub(super) async fn settle(
    repo: &SkillHubRepository,
    mut tx: Transaction<'_, Sqlite>,
    control: &Path,
    mut operation: PendingRelocation,
    allow_move: bool,
) -> Result<bool, AppError> {
    check_control(&operation.plan, &control.canonicalize().map_err(|_| io())?)?;
    let mut recorded = receipt(&mut tx, &operation.id).await?;
    if recorded.is_none() {
        if !allow_move || operation.rollback_requested {
            return Ok(false);
        }
        check_binding(&mut tx, &operation.plan).await?;
        tx.rollback().await?;
        let plan = operation.plan.clone();
        let copied = tokio::task::spawn_blocking(move || copy(&plan))
            .await
            .map_err(|_| io())??;
        tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
        operation = load_pending(&mut tx, &operation.id).await?;
        check_binding(&mut tx, &operation.plan).await?;
        sqlx::query(
            "INSERT INTO sh_library_relocation_copies (relocation_id, container_name, container_identity,
             candidate_identity, candidate_sha256) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(relocation_id) DO NOTHING",
        )
        .bind(&operation.id)
        .bind(&copied.container_name)
        .bind(&copied.container_identity)
        .bind(&copied.candidate_identity)
        .bind(&copied.candidate_sha256)
        .execute(&mut *tx)
        .await?;
        // Only a committed receipt can authorize a later rename or adoption.
        tx.commit().await?;
        tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
        operation = load_pending(&mut tx, &operation.id).await?;
        recorded = receipt(&mut tx, &operation.id).await?;
    }
    let recorded = recorded.ok_or_else(conflict)?;
    let archive = format!(
        ".promptdock-library-original-{}",
        checked_uuid(&operation.id)?
    );
    let reversing = operation.rollback_requested;
    // File payloads and attributes can be large. Only metadata and the
    // two no-replace renames are checked while holding the SQLite writer.
    tx.rollback().await?;
    let preflight = {
        let plan = operation.plan.clone();
        let recorded = recorded.clone();
        let archive = archive.clone();
        tokio::task::spawn_blocking(move || {
            verify_paths(
                &plan,
                OsStr::new(&archive),
                &recorded,
                reversing,
                allow_move,
            )
        })
        .await
        .map_err(|_| io())??
    };
    tx = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let current = load_pending(&mut tx, &operation.id).await?;
    if current.plan.plan_hash != operation.plan.plan_hash
        || current.rollback_requested != reversing
        || receipt(&mut tx, &operation.id).await?.as_ref() != Some(&recorded)
    {
        return Err(stale());
    }
    let plan = &current.plan;
    let (_, _, name) = plan.paths()?;
    let archive = OsStr::new(&archive);
    match preflight {
        Preflight::Rollback(candidate) => {
            check_current_library(&mut tx, plan).await?;
            rollback(plan, name, archive, &recorded, candidate.as_deref())?;
            finish(&mut tx, &operation.id, "cancelled").await?;
            owned(&open_plan_parent(plan, false)?, name, &plan.identity)?;
        }
        Preflight::Wait => return Ok(false),
        Preflight::Forward(proof) => {
            check_binding(&mut tx, plan).await?;
            publish(plan, name, archive, &recorded, &proof)?;
            switch_binding(&mut tx, plan, &recorded.candidate_identity).await?;
            finish(&mut tx, &operation.id, "committed").await?;
            proof.candidate.recheck(
                &owned(
                    &open_plan_parent(plan, true)?,
                    name,
                    &recorded.candidate_identity,
                )?,
                !proof.published,
            )?;
            proof.source.recheck(
                &owned(&open_plan_parent(plan, false)?, archive, &plan.identity)?,
                !proof.source_archived,
            )?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

enum Preflight {
    Wait,
    Rollback(Option<Box<tree::VerifiedTree>>),
    Forward(Box<Forward>),
}

fn verify_paths(
    plan: &RelocationPlan,
    archive: &OsStr,
    recorded: &Receipt,
    reversing: bool,
    allow_move: bool,
) -> Result<Preflight, AppError> {
    let (_, _, name) = plan.paths()?;
    if reversing {
        let candidate = open_plan_parent(plan, true)
            .and_then(|destination| verify_candidate(&destination, name, recorded))
            .ok()
            .map(Box::new);
        return Ok(Preflight::Rollback(candidate));
    }
    let original = open_plan_parent(plan, false)?;
    let destination = open_plan_parent(plan, true)?;
    let target = entry_identity(&destination, name)?;
    let published = target.as_deref() == Some(&recorded.candidate_identity);
    if !published && !allow_move {
        return Ok(Preflight::Wait);
    }
    if target.is_some() && !published {
        return Err(conflict());
    }
    let archived = entry_identity(&original, archive)?;
    let source_archived = archived.as_deref() == Some(&plan.identity);
    if (archived.is_some() && !source_archived) || (source_archived && !published) {
        return Err(conflict());
    }
    let source = owned(
        &original,
        if source_archived { archive } else { name },
        &plan.identity,
    )?;
    let source = tree::verify(&source)?;
    if Some(&source.summary) != plan.cross_volume.as_ref() {
        return Err(stale());
    }
    let container = staging_container(&destination, recorded, published)?;
    let staged = OsStr::new(COPY_NAME);
    let candidate = if published {
        verify_candidate(&destination, name, recorded)?
    } else {
        verify_candidate(container.as_ref().ok_or_else(conflict)?, staged, recorded)?
    };
    Ok(Preflight::Forward(Box::new(Forward {
        source,
        candidate,
        source_archived,
        published,
    })))
}

struct Forward {
    source: tree::VerifiedTree,
    candidate: tree::VerifiedTree,
    source_archived: bool,
    published: bool,
}

fn publish(
    plan: &RelocationPlan,
    name: &OsStr,
    archive: &OsStr,
    recorded: &Receipt,
    proof: &Forward,
) -> Result<(), AppError> {
    let original = open_plan_parent(plan, false)?;
    let destination = open_plan_parent(plan, true)?;
    let container = staging_container(&destination, recorded, proof.published)?;
    let staged = OsStr::new(COPY_NAME);
    let source = owned(
        &original,
        if proof.source_archived { archive } else { name },
        &plan.identity,
    )?;
    proof.source.recheck(&source, false)?;
    if !proof.published {
        let container = container.as_ref().ok_or_else(conflict)?;
        if entry_identity(&original, archive)?.is_some() {
            return Err(conflict());
        }
        proof.candidate.recheck(
            &owned(container, staged, &recorded.candidate_identity)?,
            false,
        )?;
        proof.source.recheck(&source, false)?;
        owned(&open_plan_parent(plan, false)?, name, &plan.identity)?;
        owned(
            &open_plan_parent(plan, true)?,
            recorded.checked_name()?,
            &recorded.container_identity,
        )?;
        rename(
            container,
            staged,
            &recorded.candidate_identity,
            &destination,
            name,
        )?;
    }
    proof.candidate.recheck(
        &owned(&destination, name, &recorded.candidate_identity)?,
        !proof.published,
    )?;
    if !proof.source_archived {
        proof.source.recheck(&source, false)?;
        open_plan_parent(plan, false)?;
        rename(&original, name, &plan.identity, &original, archive)?;
    }
    sync_dir(&original).map_err(|_| io())?;
    if let Some(container) = container {
        sync_dir(&container).map_err(|_| io())?;
    }
    sync_dir(&destination).map_err(|_| io())?;
    Ok(())
}

fn staging_container(
    destination: &Dir,
    recorded: &Receipt,
    published: bool,
) -> Result<Option<Dir>, AppError> {
    let name = recorded.checked_name()?;
    // Once published, a missing empty staging parent does not affect ownership
    // of the verified target. A replacement at that name remains a conflict.
    if published && entry_identity(destination, name)?.is_none() {
        return Ok(None);
    }
    let container = owned(destination, name, &recorded.container_identity)?;
    if published && entry_identity(&container, OsStr::new(COPY_NAME))?.is_some() {
        return Err(conflict());
    }
    Ok(Some(container))
}

fn rollback(
    plan: &RelocationPlan,
    name: &OsStr,
    archive: &OsStr,
    recorded: &Receipt,
    candidate: Option<&tree::VerifiedTree>,
) -> Result<(), AppError> {
    let original = open_plan_parent(plan, false)?;
    if entry_identity(&original, name)?.as_deref() != Some(&plan.identity) {
        owned(&original, archive, &plan.identity)?;
        rename(&original, archive, &plan.identity, &original, name)?;
    }
    sync_dir(&original).map_err(|_| io())?;
    // Restoring the original does not depend on the other volume being mounted.
    // Leave copies that are absent, changed, or blocked by an unrelated entry.
    if let Some(candidate) = candidate
        && let Ok(destination) = open_plan_parent(plan, true)
    {
        let container_name = recorded.checked_name()?;
        let staged = OsStr::new(COPY_NAME);
        if let Ok(container) = owned(&destination, container_name, &recorded.container_identity)
            && matches!(entry_identity(&container, staged), Ok(None))
            && let Ok(target) = owned(&destination, name, &recorded.candidate_identity)
            && candidate.recheck(&target, false).is_ok()
        {
            owned(
                &open_plan_parent(plan, true)?,
                container_name,
                &recorded.container_identity,
            )?;
            rename(
                &destination,
                name,
                &recorded.candidate_identity,
                &container,
                staged,
            )?;
            sync_dir(&container).map_err(|_| io())?;
            sync_dir(&destination).map_err(|_| io())?;
        }
    }
    Ok(())
}

fn copy(plan: &RelocationPlan) -> Result<Receipt, AppError> {
    let (_, _, name) = plan.paths()?;
    let layout = Layout::open(plan)?;
    if layout.moved || !layout.cross_volume {
        return Err(conflict());
    }
    let source = owned(&layout.original, name, &plan.identity)?;
    let container_name = format!(".promptdock-relocation-{}", Uuid::new_v4());
    let container = tree::create_private_child(&layout.destination, OsStr::new(&container_name))?;
    let container_identity = cap_identity(&container.dir_metadata().map_err(|_| stale())?);
    let candidate = tree::create_private_child(&container, OsStr::new(COPY_NAME))?;
    let candidate_identity = cap_identity(&candidate.dir_metadata().map_err(|_| stale())?);
    let frozen = plan.cross_volume.as_ref().ok_or_else(conflict)?;
    let copied = tree::copy_verified(&source, &candidate, frozen)?;
    sync_dir(&container).map_err(|_| io())?;
    sync_dir(&layout.destination).map_err(|_| io())?;
    let recorded = Receipt {
        container_name,
        container_identity,
        candidate_identity,
        candidate_sha256: copied.source_sha256,
    };
    let layout = Layout::open(plan)?;
    let reached = owned(
        &layout.destination,
        recorded.checked_name()?,
        &recorded.container_identity,
    )?;
    verify_candidate(&reached, OsStr::new(COPY_NAME), &recorded)?;
    Ok(recorded)
}

fn verify_candidate(
    parent: &Dir,
    name: &OsStr,
    recorded: &Receipt,
) -> Result<tree::VerifiedTree, AppError> {
    let candidate = owned(parent, name, &recorded.candidate_identity)?;
    let verified = tree::verify(&candidate)?;
    if verified.summary.source_sha256 != recorded.candidate_sha256 {
        return Err(stale());
    }
    owned(parent, name, &recorded.candidate_identity)?;
    Ok(verified)
}

fn owned(parent: &Dir, name: &OsStr, identity: &str) -> Result<Dir, AppError> {
    if entry_identity(parent, name)?.as_deref() != Some(identity) {
        return Err(conflict());
    }
    let directory = parent.open_dir_nofollow(name).map_err(|_| stale())?;
    if cap_identity(&directory.dir_metadata().map_err(|_| stale())?) != identity {
        return Err(stale());
    }
    Ok(directory)
}

fn rename(
    source: &Dir,
    from: &OsStr,
    identity: &str,
    target: &Dir,
    to: &OsStr,
) -> Result<(), AppError> {
    rename_directory_noreplace(source, from, identity, target, to).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::InvalidData
        ) {
            conflict()
        } else {
            io()
        }
    })
}

impl Receipt {
    fn checked_name(&self) -> Result<&OsStr, AppError> {
        checked_uuid(
            self.container_name
                .strip_prefix(".promptdock-relocation-")
                .ok_or_else(conflict)?,
        )?;
        Ok(OsStr::new(&self.container_name))
    }
}

fn checked_uuid(value: &str) -> Result<Uuid, AppError> {
    Uuid::parse_str(value)
        .ok()
        .filter(|id| id.to_string() == value)
        .ok_or_else(conflict)
}
