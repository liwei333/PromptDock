use std::path::Path;

use cap_std::fs::{Dir, MetadataExt};
use sqlx::SqliteConnection;
use uuid::Uuid;

use crate::{
    domain::errors::AppError,
    skill_hub::{
        domain::{SkillFile, StableSnapshot},
        import_recovery::{RecoveryOutcome, RecoveryResult},
        services::read_published_skill,
    },
};

use super::{
    CANDIDATE, CONTROL_RESTORE_VERSION, FileStamp, INTENT_FILE, INTENT_LIMIT,
    LIBRARY_RESTORE_VERSION, Plan, RestoreIntent, SNAPSHOT_SELECT, SkillHubRepository,
    SkillSnapshot, TreeStamps, identity, invalid, io, open_or_create_dir, open_source_library,
    read_immutable_file, snapshot_root, stale, sync_dir, verify_artifact, verify_frozen_tree,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Commit,
    RollBack,
}

impl Outcome {
    fn state(self) -> &'static str {
        match self {
            Self::Commit => "committed",
            Self::RollBack => "rolled_back",
        }
    }

    fn event(self) -> &'static str {
        match self {
            Self::Commit => "SKILL_RESTORE_COMMITTED",
            Self::RollBack => "SKILL_RESTORE_ROLLED_BACK",
        }
    }
}

enum Request {
    Explicit(Outcome),
    Resume,
}

pub(crate) async fn recover_interrupted_restores(
    repo: &SkillHubRepository,
    control: &Path,
) -> Result<Vec<RecoveryResult>, AppError> {
    let rows = sqlx::query(
        "SELECT id FROM sh_skill_restore_operations WHERE state = 'prepared' ORDER BY created_at, id",
    )
    .fetch_all(repo.pool())
    .await?;
    let mut results = Vec::with_capacity(rows.len());
    for row in rows {
        use sqlx::Row;
        let id = row.try_get::<String, _>("id").ok();
        let (outcome, reason) = if let Some(id) = id.as_deref() {
            match finish_restore(repo, control, id, Request::Resume, || {}).await {
                Ok(outcome) => (outcome, None),
                Err(error) => {
                    let code = error.code();
                    let outcome = if matches!(code, "DATABASE_ERROR" | "SNAPSHOT_IO") {
                        RecoveryOutcome::RetryLater
                    } else {
                        RecoveryOutcome::NeedsReview
                    };
                    (outcome, Some(code))
                }
            }
        } else {
            (RecoveryOutcome::RetryLater, Some("DATABASE_ERROR"))
        };
        results.push(RecoveryResult {
            #[cfg(test)]
            operation_id: id,
            outcome,
            reason,
        });
    }
    Ok(results)
}

pub(crate) async fn confirm_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    target: &str,
    approved_hash: &str,
    operation: &str,
) -> Result<(), AppError> {
    validate_operation_id(operation)?;
    let existing: Option<(String, String, String)> = sqlx::query_as(
        "SELECT skill_id, target_revision_id, plan_hash FROM sh_skill_restore_operations WHERE id = ?",
    )
    .bind(operation)
    .fetch_optional(repo.pool())
    .await?;
    if let Some((bound_skill, bound_target, bound_hash)) = existing {
        if bound_skill != skill || bound_target != target || bound_hash != approved_hash {
            return Err(conflict());
        }
    } else {
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sh_skill_restore_operations WHERE skill_id = ? AND state = 'prepared')",
        )
        .bind(skill)
        .fetch_one(repo.pool())
        .await?;
        if pending {
            return Err(conflict());
        }
        super::prepare_skill_restore(repo, control, skill, target, operation, approved_hash)
            .await?;
    }
    execute_skill_restore(repo, control, operation).await
}

pub(crate) async fn settle_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    operation: &str,
    rollback: bool,
) -> Result<(), AppError> {
    validate_operation_id(operation)?;
    let belongs_to_skill: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sh_skill_restore_operations o
         JOIN sh_skills s ON s.id = o.skill_id JOIN sh_libraries l ON l.id = s.library_id
         WHERE o.id = ? AND o.skill_id = ? AND l.active = 1)",
    )
    .bind(operation)
    .bind(skill)
    .fetch_one(repo.pool())
    .await?;
    if !belongs_to_skill {
        return Err(conflict());
    }
    if rollback {
        roll_back_skill_restore(repo, control, operation).await
    } else {
        execute_skill_restore(repo, control, operation).await
    }
}

pub(crate) async fn execute_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    operation_id: &str,
) -> Result<(), AppError> {
    finish_restore(
        repo,
        control,
        operation_id,
        Request::Explicit(Outcome::Commit),
        || {},
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
pub(crate) async fn execute_skill_restore_with_hook(
    repo: &SkillHubRepository,
    control: &Path,
    operation_id: &str,
    before_exchange: impl FnOnce(),
) -> Result<(), AppError> {
    finish_restore(
        repo,
        control,
        operation_id,
        Request::Explicit(Outcome::Commit),
        before_exchange,
    )
    .await
    .map(|_| ())
}

pub(crate) async fn roll_back_skill_restore(
    repo: &SkillHubRepository,
    control: &Path,
    operation_id: &str,
) -> Result<(), AppError> {
    // Record the direction before the exchange so a restart can distinguish
    // an interrupted rollback from an interrupted forward restore.
    validate_operation_id(operation_id)?;
    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let (row, _) = load_operation(&mut transaction, operation_id).await?;
    if row.state == "prepared" && !row.rollback_requested {
        let changed = sqlx::query(
            "UPDATE sh_skill_restore_operations SET rollback_requested = 1
             WHERE id = ? AND state = 'prepared' AND rollback_requested = 0",
        )
        .bind(operation_id)
        .execute(&mut *transaction)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
    }
    transaction.commit().await?;
    finish_restore(
        repo,
        control,
        operation_id,
        Request::Explicit(Outcome::RollBack),
        || {},
    )
    .await
    .map(|_| ())
}

#[derive(sqlx::FromRow)]
struct OperationRow {
    skill_id: String,
    before_revision_id: String,
    target_revision_id: String,
    plan_hash: String,
    intent_json: String,
    state: String,
    created_at: i64,
    rollback_requested: bool,
}

async fn finish_restore(
    repo: &SkillHubRepository,
    control: &Path,
    operation_id: &str,
    request: Request,
    before_exchange: impl FnOnce(),
) -> Result<RecoveryOutcome, AppError> {
    validate_operation_id(operation_id)?;
    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let (row, intent) = load_operation(&mut transaction, operation_id).await?;
    let outcome = match request {
        Request::Explicit(outcome) => outcome,
        Request::Resume if row.rollback_requested => Outcome::RollBack,
        Request::Resume => Outcome::Commit,
    };
    let event: Option<String> =
        sqlx::query_scalar("SELECT code FROM sh_skill_restore_events WHERE operation_id = ?")
            .bind(operation_id)
            .fetch_optional(&mut *transaction)
            .await?;
    if row.rollback_requested != (outcome == Outcome::RollBack) {
        return Err(conflict());
    }
    if row.state == outcome.state() && event.as_deref() == Some(outcome.event()) {
        // Acknowledge the recorded outcome. Later legitimate edits or restores may
        // already have changed the live files or current revision.
        transaction.commit().await?;
        return Ok(RecoveryOutcome::Unchanged);
    }
    if row.state != "prepared" || event.is_some() {
        return Err(conflict());
    }

    let before = checked_plan(&mut transaction, &intent, &intent.before, true).await?;
    let target = checked_plan(&mut transaction, &intent, &intent.target, false).await?;
    if before.row.canonical_path != target.row.canonical_path {
        return Err(stale());
    }
    let workspace = Workspace {
        intent,
        before,
        target,
    };
    let path = control.to_owned();
    let (workspace, proof) = tokio::task::spawn_blocking(move || {
        let proof = workspace.verify(&path, outcome == Outcome::RollBack)?;
        Ok::<_, AppError>((workspace, proof))
    })
    .await
    .map_err(|_| io())??;
    if matches!(request, Request::Resume) && outcome == Outcome::Commit && !proof.swapped {
        return Ok(RecoveryOutcome::AwaitingConfirmation);
    }
    check_revision_index(&mut transaction, &workspace.intent.before, &proof.before).await?;
    check_revision_index(&mut transaction, &workspace.intent.target, &proof.target).await?;
    check_current_index(&mut transaction, &workspace.intent, &proof.before).await?;
    if outcome == Outcome::Commit {
        check_name_available(&mut transaction, &workspace.intent, &proof.target).await?;
    }

    let orientation = outcome == Outcome::Commit;
    before_exchange();
    let entries = workspace.recheck(control, &proof)?;
    if entries.swapped != orientation {
        // Keep the exchange synchronous so cancelling this future cannot release
        // the writer lock while a background task is still allowed to move directories.
        let library = entries.library.into_std_file();
        let operation = entries.operation.into_std_file();
        rustix::fs::renameat_with(
            &library,
            &workspace.intent.folder,
            &operation,
            CANDIDATE,
            rustix::fs::RenameFlags::EXCHANGE,
        )
        .map_err(|_| io())?;
        library.sync_all().map_err(|_| io())?;
        operation.sync_all().map_err(|_| io())?;
    } else {
        // A prior process may have stopped before syncing the exchanged parents.
        sync_dir(&entries.library).map_err(|_| io())?;
        sync_dir(&entries.operation).map_err(|_| io())?;
    }

    let path = control.to_owned();
    // An actual exchange back must still pass full live-tree verification.
    let preserve_live = proof.live.is_none();
    let (workspace, proof) = tokio::task::spawn_blocking(move || {
        let proof = workspace.verify(&path, preserve_live)?;
        if proof.swapped != orientation {
            return Err(conflict());
        }
        Ok::<_, AppError>((workspace, proof))
    })
    .await
    .map_err(|_| io())??;
    let now = chrono::Utc::now().timestamp_millis();
    if outcome == Outcome::Commit {
        // Use the existing historical revision and file rows. The event records the restore.
        let changed = sqlx::query(
            "UPDATE sh_skills SET current_revision_id = ?, name = ?, description = ?, metadata_json = ?, updated_at = ?
             WHERE id = ? AND current_revision_id = ?",
        )
        .bind(&workspace.intent.target.revision_id)
        .bind(&proof.target.frontmatter.name)
        .bind(&proof.target.frontmatter.description)
        .bind(proof.target.frontmatter.metadata.to_string())
        .bind(now)
        .bind(&workspace.intent.skill_id)
        .bind(&workspace.intent.before.revision_id)
        .execute(&mut *transaction)
        .await?;
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
    }
    let changed = sqlx::query(
        "UPDATE sh_skill_restore_operations SET state = ? WHERE id = ? AND state = 'prepared'",
    )
    .bind(outcome.state())
    .bind(operation_id)
    .execute(&mut *transaction)
    .await?;
    if changed.rows_affected() != 1 {
        return Err(conflict());
    }
    let event = sqlx::query(
        "INSERT INTO sh_skill_restore_events (operation_id, code, occurred_at) VALUES (?, ?, ?)",
    )
    .bind(operation_id)
    .bind(outcome.event())
    .bind(now)
    .execute(&mut *transaction)
    .await?;
    if event.rows_affected() != 1 {
        return Err(conflict());
    }
    let path = control.to_owned();
    tokio::task::spawn_blocking(move || workspace.recheck(&path, &proof).map(|_| ()))
        .await
        .map_err(|_| io())??;
    transaction.commit().await?;
    Ok(RecoveryOutcome::Completed)
}

fn validate_operation_id(operation_id: &str) -> Result<(), AppError> {
    if !Uuid::parse_str(operation_id).is_ok_and(|id| id.to_string() == operation_id) {
        return Err(invalid());
    }
    Ok(())
}

async fn load_operation(
    connection: &mut SqliteConnection,
    operation_id: &str,
) -> Result<(OperationRow, RestoreIntent), AppError> {
    let row: OperationRow = sqlx::query_as(
        "SELECT skill_id, before_revision_id, target_revision_id, plan_hash, intent_json, state, created_at, rollback_requested
         FROM sh_skill_restore_operations WHERE id = ?",
    )
    .bind(operation_id)
    .fetch_optional(connection)
    .await?
    .ok_or_else(conflict)?;
    let intent: RestoreIntent = serde_json::from_str(&row.intent_json).map_err(|_| invalid())?;
    if !matches!(
        intent.version,
        CONTROL_RESTORE_VERSION | LIBRARY_RESTORE_VERSION
    ) || (intent.version == LIBRARY_RESTORE_VERSION
        && intent.restores_identity != intent.library_identity)
        || intent.operation_id != operation_id
        || intent.skill_id != row.skill_id
        || intent.before.revision_id != row.before_revision_id
        || intent.target.revision_id != row.target_revision_id
        || intent.before.revision_id == intent.target.revision_id
        || intent.plan_hash != row.plan_hash
        || intent.created_at != row.created_at
        || intent.live_identity == intent.candidate_identity
        || serde_json::to_string(&intent)? != row.intent_json
    {
        return Err(invalid());
    }
    Ok((row, intent))
}

async fn checked_plan(
    connection: &mut SqliteConnection,
    intent: &RestoreIntent,
    expected: &SkillSnapshot,
    current: bool,
) -> Result<Plan, AppError> {
    let plan = Plan::load_in(
        &mut *connection,
        &intent.skill_id,
        &expected.revision_id,
        current,
    )
    .await?;
    let record: Option<SkillSnapshot> = sqlx::query_as(SNAPSHOT_SELECT)
        .bind(&expected.revision_id)
        .fetch_optional(connection)
        .await?;
    if record.as_ref() != Some(expected)
        || plan.row.manifest_hash != expected.manifest_hash
        || plan.row.library_id != intent.library_id
        || plan.row.library_identity != intent.library_identity
        || plan.row.folder != intent.folder
    {
        return Err(stale());
    }
    Ok(plan)
}

async fn check_revision_index(
    connection: &mut SqliteConnection,
    record: &SkillSnapshot,
    snapshot: &StableSnapshot,
) -> Result<(), AppError> {
    let files: Vec<SkillFile> = sqlx::query_as(
        "SELECT relative_path, sha256, size_bytes, executable, kind, previewable
         FROM sh_skill_files WHERE revision_id = ? ORDER BY relative_path",
    )
    .bind(&record.revision_id)
    .fetch_all(&mut *connection)
    .await?;
    let metadata: String =
        sqlx::query_scalar("SELECT frontmatter_json FROM sh_skill_revisions WHERE id = ?")
            .bind(&record.revision_id)
            .fetch_one(&mut *connection)
            .await?;
    let metadata: serde_json::Value = serde_json::from_str(&metadata).map_err(|_| conflict())?;
    if files != snapshot.files || metadata != snapshot.frontmatter.metadata {
        return Err(conflict());
    }
    Ok(())
}

async fn check_current_index(
    connection: &mut SqliteConnection,
    intent: &RestoreIntent,
    before: &StableSnapshot,
) -> Result<(), AppError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sh_skills WHERE id = ? AND current_revision_id = ?
         AND name = ? AND description = ? AND metadata_json = ?",
    )
    .bind(&intent.skill_id)
    .bind(&intent.before.revision_id)
    .bind(&before.frontmatter.name)
    .bind(&before.frontmatter.description)
    .bind(before.frontmatter.metadata.to_string())
    .fetch_one(connection)
    .await?;
    if count != 1 {
        return Err(conflict());
    }
    Ok(())
}

async fn check_name_available(
    connection: &mut SqliteConnection,
    intent: &RestoreIntent,
    target: &StableSnapshot,
) -> Result<(), AppError> {
    let names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sh_skills WHERE library_id = ? AND id != ? AND status != 'missing' AND name IS NOT NULL",
    )
    .bind(&intent.library_id)
    .bind(&intent.skill_id)
    .fetch_all(connection)
    .await?;
    let name = target.frontmatter.name.to_lowercase();
    if names.iter().any(|existing| existing.to_lowercase() == name) {
        return Err(AppError::skill_hub(
            "SKILL_NAME_CONFLICT",
            "恢复的 Skill 名称已被占用",
        ));
    }
    Ok(())
}

struct Workspace {
    intent: RestoreIntent,
    before: Plan,
    target: Plan,
}

struct Entries {
    library: Dir,
    operation: Dir,
    live: Dir,
    private: Dir,
    swapped: bool,
}

struct Proof {
    before_backup: super::Artifact,
    target_backup: super::Artifact,
    live: Option<TreeStamps>,
    private: TreeStamps,
    wrapper: FileStamp,
    marker: FileStamp,
    swapped: bool,
    before: StableSnapshot,
    target: StableSnapshot,
}

impl Workspace {
    fn open(&self, control: &Path) -> Result<Entries, AppError> {
        let intent = &self.intent;
        let library = open_source_library(&self.before.row)?;
        let restores = intent
            .open_area(control, &library)
            .map_err(|_| conflict())?;
        let operation_name = intent.operation_name();
        intent
            .verify_receipt(control, &operation_name)
            .map_err(|_| conflict())?;
        let operation =
            open_or_create_dir(&restores, &operation_name, false).map_err(|_| conflict())?;
        let live = open_or_create_dir(&library, &intent.folder, false).map_err(|_| conflict())?;
        let private = open_or_create_dir(&operation, CANDIDATE, false).map_err(|_| conflict())?;
        let operation_metadata = operation.dir_metadata().map_err(|_| conflict())?;
        let live_metadata = live.dir_metadata().map_err(|_| conflict())?;
        let private_metadata = private.dir_metadata().map_err(|_| conflict())?;
        let device = operation_metadata.dev();
        if identity(&operation)? != intent.operation_identity
            || operation_metadata.mode() & 0o777 != 0o700
            || live_metadata.dev() != device
            || private_metadata.dev() != device
            || library.dir_metadata().map_err(|_| conflict())?.dev() != device
        {
            return Err(conflict());
        }
        let (live_identity, private_identity) = (identity(&live)?, identity(&private)?);
        let swapped = if live_identity == intent.live_identity
            && private_identity == intent.candidate_identity
        {
            false
        } else if live_identity == intent.candidate_identity
            && private_identity == intent.live_identity
        {
            true
        } else {
            return Err(conflict());
        };
        Ok(Entries {
            library,
            operation,
            live,
            private,
            swapped,
        })
    }

    fn check_modes(&self, entries: &Entries, preserve_live: bool) -> Result<(), AppError> {
        if (!preserve_live
            && entries.live.dir_metadata().map_err(|_| conflict())?.mode() & 0o777
                != self.intent.live_mode)
            || entries
                .private
                .dir_metadata()
                .map_err(|_| conflict())?
                .mode()
                & 0o777
                != self.intent.live_mode
        {
            return Err(conflict());
        }
        Ok(())
    }

    fn verify(&self, control: &Path, preserve_if_original: bool) -> Result<Proof, AppError> {
        let (control_identity, snapshots) = snapshot_root(control, false)?;
        let before_backup = verify_artifact(
            &snapshots,
            &self.before.revision_id,
            &self.before,
            control_identity.clone(),
        )?;
        let target_backup = verify_artifact(
            &snapshots,
            &self.target.revision_id,
            &self.target,
            control_identity,
        )?;
        if before_backup.record != self.intent.before || target_backup.record != self.intent.target
        {
            return Err(invalid());
        }
        let entries = self.open(control)?;
        let preserve_live = preserve_if_original && !entries.swapped;
        self.check_modes(&entries, preserve_live)?;
        let wrapper = entries
            .operation
            .dir_metadata()
            .map_err(|_| conflict())?
            .into();
        let marker = entries
            .operation
            .symlink_metadata(INTENT_FILE)
            .map_err(|_| conflict())?
            .into();
        let mut names = entries
            .operation
            .entries()
            .map_err(|_| conflict())?
            .take(3)
            .map(|entry| Ok(entry.map_err(|_| conflict())?.file_name()))
            .collect::<Result<Vec<_>, AppError>>()?;
        names.sort();
        let bytes = read_immutable_file(&entries.operation, INTENT_FILE, INTENT_LIMIT)
            .map_err(|_| conflict())?
            .ok_or_else(conflict)?;
        if names != [CANDIDATE, INTENT_FILE] || bytes != serde_json::to_vec(&self.intent)? {
            return Err(conflict());
        }
        let (before_dir, target_dir) = if entries.swapped {
            (&entries.private, &entries.live)
        } else {
            (&entries.live, &entries.private)
        };
        let verify = |directory: &Dir, plan: &Plan| {
            let stamps = TreeStamps::capture(
                directory,
                plan.files.iter().map(|file| file.relative_path.as_str()),
            )
            .map_err(|_| conflict())?;
            verify_frozen_tree(directory, &plan.files).map_err(|_| conflict())?;
            let snapshot = read_published_skill(directory, &self.intent.folder)?;
            if snapshot.manifest_hash != plan.row.manifest_hash
                || snapshot.manifest_json != plan.row.manifest_json
            {
                return Err(conflict());
            }
            Ok::<_, AppError>((stamps, snapshot))
        };
        let (target_stamps, target) = verify(target_dir, &self.target)?;
        let (live, private, before) = if preserve_live {
            // The original directory is already in place. Verify the old index
            // against its private snapshot, leaving any later live edits intact.
            let backup_directory = open_or_create_dir(&snapshots, &self.before.revision_id, false)
                .map_err(|_| invalid())?;
            let backup_payload =
                open_or_create_dir(&backup_directory, "files", false).map_err(|_| invalid())?;
            if identity(&backup_directory)? != self.intent.before.directory_identity
                || identity(&backup_payload)? != self.intent.before.payload_identity
            {
                return Err(invalid());
            }
            let (_, before) = verify(&backup_payload, &self.before)?;
            (None, target_stamps, before)
        } else {
            let (before_stamps, before) = verify(before_dir, &self.before)?;
            if entries.swapped {
                (Some(target_stamps), before_stamps, before)
            } else {
                (Some(before_stamps), target_stamps, before)
            }
        };
        let proof = Proof {
            before_backup,
            target_backup,
            live,
            private,
            wrapper,
            marker,
            swapped: entries.swapped,
            before,
            target,
        };
        self.recheck(control, &proof)?;
        Ok(proof)
    }

    fn recheck(&self, control: &Path, proof: &Proof) -> Result<Entries, AppError> {
        proof.before_backup.recheck(control)?;
        proof.target_backup.recheck(control)?;
        let entries = self.open(control)?;
        Self::check_wrapper(&entries, proof)?;
        self.check_modes(&entries, proof.live.is_none())?;
        if let Some(live) = &proof.live {
            live.recheck(&entries.live).map_err(|_| conflict())?;
        }
        proof
            .private
            .recheck(&entries.private)
            .map_err(|_| conflict())?;
        let fresh = self.open(control)?;
        Self::check_wrapper(&fresh, proof)?;
        self.check_modes(&fresh, proof.live.is_none())?;
        Ok(fresh)
    }

    fn check_wrapper(entries: &Entries, proof: &Proof) -> Result<(), AppError> {
        if entries.swapped != proof.swapped
            || FileStamp::from(entries.operation.dir_metadata().map_err(|_| conflict())?)
                != proof.wrapper
            || FileStamp::from(
                entries
                    .operation
                    .symlink_metadata(INTENT_FILE)
                    .map_err(|_| conflict())?,
            ) != proof.marker
        {
            return Err(conflict());
        }
        Ok(())
    }
}

fn conflict() -> AppError {
    AppError::skill_hub("RESTORE_CONFLICT", "无法确认 Skill 恢复操作及文件归属")
}
