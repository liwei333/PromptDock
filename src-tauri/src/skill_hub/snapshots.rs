use std::path::{Component, Path, PathBuf};

use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(target_os = "macos")]
use super::import_persistence::{FileStamp, TreeStamps};

use crate::domain::errors::AppError;

use super::{
    domain::SkillFile,
    import_backup::FrozenSkillFile,
    import_persistence::{
        ImmutablePublishFault, open_control_root, open_or_create_dir, publish_immutable_file,
        read_immutable_file, sync_dir,
    },
    import_stage::{copy_frozen_tree, verify_frozen_tree},
    repositories::SkillHubRepository,
    security::{
        DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES, DEFAULT_MAX_TOTAL_BYTES, cap_identity,
        open_verified_root, validate_relative_path, verify_stored_root,
    },
};

const MARKER: &str = "snapshot.json";
const MARKER_LIMIT: u64 = 4096;
pub(crate) const SNAPSHOT_SUPPORTED: bool = cfg!(target_os = "macos");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SkillSnapshot {
    revision_id: String,
    manifest_hash: String,
    directory_identity: String,
    payload_identity: String,
    created_at: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotMarker {
    schema_version: u32,
    skill_id: String,
    snapshot: SkillSnapshot,
}

#[derive(PartialEq, Eq, sqlx::FromRow)]
struct RevisionRow {
    library_id: String,
    canonical_path: String,
    library_identity: String,
    folder: String,
    manifest_hash: String,
    manifest_json: String,
}

struct Plan {
    skill_id: String,
    revision_id: String,
    row: RevisionRow,
    files: Vec<FrozenSkillFile>,
}

impl Plan {
    async fn load(
        repo: &SkillHubRepository,
        skill: &str,
        revision: &str,
        current: bool,
    ) -> Result<Self, AppError> {
        Self::load_in(repo.pool(), skill, revision, current).await
    }

    async fn load_in<'e>(
        executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
        skill: &str,
        revision: &str,
        current: bool,
    ) -> Result<Self, AppError> {
        if !Uuid::parse_str(revision).is_ok_and(|id| id.to_string() == revision) {
            return Err(invalid());
        }
        let row = read_revision_row(executor, skill, revision, current).await?;
        let path = Path::new(&row.folder);
        if !matches!(path.components().next(), Some(Component::Normal(_)))
            || path.file_name() != Some(path.as_os_str())
        {
            return Err(invalid());
        }
        let files: Vec<SkillFile> =
            serde_json::from_str(&row.manifest_json).map_err(|_| invalid())?;
        if files.is_empty()
            || files.len() > DEFAULT_MAX_FILES
            || hash(&serde_json::to_vec(&files)?) != row.manifest_hash
        {
            return Err(invalid());
        }
        let mut total = 0;
        let mut previous: Option<&str> = None;
        for file in &files {
            validate_relative_path(&file.relative_path).map_err(|_| invalid())?;
            if previous.is_some_and(|p| p >= file.relative_path.as_str())
                || !(0..=DEFAULT_MAX_FILE_BYTES as i64).contains(&file.size_bytes)
            {
                return Err(invalid());
            }
            previous = Some(&file.relative_path);
            total += file.size_bytes as u64;
            if total > DEFAULT_MAX_TOTAL_BYTES {
                return Err(invalid());
            }
        }
        Ok(Self {
            skill_id: skill.to_owned(),
            revision_id: revision.to_owned(),
            row,
            files: files
                .into_iter()
                .map(|file| FrozenSkillFile {
                    relative_path: file.relative_path,
                    sha256: file.sha256,
                    size_bytes: file.size_bytes,
                    executable: file.executable,
                    kind: file.kind,
                    previewable: file.previewable,
                })
                .collect(),
        })
    }
}

async fn read_revision_row<'e>(
    executor: impl sqlx::Executor<'e, Database = sqlx::Sqlite>,
    skill: &str,
    revision: &str,
    current: bool,
) -> Result<RevisionRow, AppError> {
    sqlx::query_as(
        "SELECT l.id AS library_id, l.canonical_path, l.identity AS library_identity,
                    s.folder, r.manifest_hash, r.manifest_json
             FROM sh_skill_revisions r JOIN sh_skills s ON r.skill_id = s.id
             JOIN sh_libraries l ON s.library_id = l.id
             WHERE s.id = ? AND r.id = ? AND l.active = 1
               AND (? = 0 OR (s.status = 'valid' AND s.current_revision_id = r.id))",
    )
    .bind(skill)
    .bind(revision)
    .bind(current)
    .fetch_optional(executor)
    .await?
    .ok_or_else(stale)
}

pub(crate) async fn create_skill_snapshot(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    revision: &str,
) -> Result<SkillSnapshot, AppError> {
    create_skill_snapshot_with_hook(repo, control, skill, revision, || {}).await
}

pub(crate) async fn create_skill_snapshot_with_hook(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    revision: &str,
    after_capture: impl FnOnce(),
) -> Result<SkillSnapshot, AppError> {
    if !SNAPSHOT_SUPPORTED {
        return Err(AppError::skill_hub(
            "SNAPSHOT_UNSUPPORTED",
            "当前平台尚不支持创建 Skill 快照",
        ));
    }
    if stored_record(repo, revision).await?.is_some() {
        return open_skill_snapshot(repo, control, skill, revision).await;
    }
    let plan = Plan::load(repo, skill, revision, true).await?;
    let path = control.to_owned();
    let (artifact, plan) = tokio::task::spawn_blocking(move || {
        let artifact = capture(&path, &plan)?;
        Ok::<_, AppError>((artifact, plan))
    })
    .await
    .map_err(|_| io())??;
    let record = artifact.record.clone();
    after_capture();
    let mut transaction = repo.pool().begin_with("BEGIN IMMEDIATE").await?;
    let inserted = sqlx::query(
        "INSERT INTO sh_skill_snapshots
            (revision_id, manifest_hash, directory_identity, payload_identity, created_at)
         SELECT r.id, ?, ?, ?, ? FROM sh_skill_revisions r
         JOIN sh_skills s ON s.id = r.skill_id AND s.current_revision_id = r.id
         JOIN sh_libraries l ON s.library_id = l.id
         WHERE r.id = ? AND s.id = ? AND s.status = 'valid' AND r.manifest_hash = ?
           AND l.id = ? AND l.identity = ? AND l.active = 1
         ON CONFLICT(revision_id) DO NOTHING",
    )
    .bind(&record.manifest_hash)
    .bind(&record.directory_identity)
    .bind(&record.payload_identity)
    .bind(record.created_at)
    .bind(&record.revision_id)
    .bind(&plan.skill_id)
    .bind(&record.manifest_hash)
    .bind(&plan.row.library_id)
    .bind(&plan.row.library_identity)
    .execute(&mut *transaction)
    .await?;
    if inserted.rows_affected() != 1 {
        let existing: Option<SkillSnapshot> = sqlx::query_as(SNAPSHOT_SELECT)
            .bind(revision)
            .fetch_optional(&mut *transaction)
            .await?;
        if existing.as_ref() != Some(&record) {
            return Err(stale());
        }
    }
    let path = control.to_owned();
    tokio::task::spawn_blocking(move || artifact.recheck(&path))
        .await
        .map_err(|_| io())??;
    transaction.commit().await?;
    Ok(record)
}

pub(crate) async fn open_skill_snapshot(
    repo: &SkillHubRepository,
    control: &Path,
    skill: &str,
    revision: &str,
) -> Result<SkillSnapshot, AppError> {
    let plan = Plan::load(repo, skill, revision, false).await?;
    let record = stored_record(repo, revision).await?.ok_or_else(invalid)?;
    let path = control.to_owned();
    tokio::task::spawn_blocking(move || {
        let (control_id, root) = snapshot_root(&path, false)?;
        let found = verify_artifact(&root, &plan.revision_id, &plan, control_id)?;
        if found.record != record {
            return Err(invalid());
        }
        found.recheck(&path)?;
        Ok(found.record)
    })
    .await
    .map_err(|_| io())?
}

const SNAPSHOT_SELECT: &str = "SELECT revision_id, manifest_hash, directory_identity, payload_identity, created_at FROM sh_skill_snapshots WHERE revision_id = ?";

async fn stored_record(
    repo: &SkillHubRepository,
    revision: &str,
) -> Result<Option<SkillSnapshot>, AppError> {
    Ok(sqlx::query_as(SNAPSHOT_SELECT)
        .bind(revision)
        .fetch_optional(repo.pool())
        .await?)
}

fn capture(control: &Path, plan: &Plan) -> Result<Artifact, AppError> {
    let control_path = control.canonicalize().map_err(|_| io())?;
    let library = Path::new(&plan.row.canonical_path);
    if control_path.starts_with(library) || library.starts_with(control_path.join("skill_hub")) {
        return Err(invalid());
    }
    let (control_identity, snapshots) = snapshot_root(control, true)?;
    match snapshots.symlink_metadata(&plan.revision_id) {
        Ok(_) => {
            let artifact = verify_artifact(&snapshots, &plan.revision_id, plan, control_identity)?;
            sync_dir(&snapshots).map_err(|_| io())?;
            artifact.recheck(control)?;
            return Ok(artifact);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(io()),
    }
    let library_root = open_source_library(&plan.row)?;
    let source = open_or_create_dir(&library_root, &plan.row.folder, false).map_err(|_| stale())?;
    verify_frozen_tree(&source, &plan.files).map_err(|_| stale())?;

    let attempt = format!(".staging-{}", Uuid::new_v4());
    create_private_dir(&snapshots, &attempt)?;
    let staging = open_or_create_dir(&snapshots, &attempt, false).map_err(|_| invalid())?;
    let payload = open_or_create_dir(&staging, "files", true).map_err(|_| io())?;
    copy_frozen_tree(&source, &payload, &plan.files)?;
    verify_frozen_tree(&payload, &plan.files).map_err(|_| invalid())?;
    verify_frozen_tree(&source, &plan.files).map_err(|_| stale())?;
    let fresh_library = open_source_library(&plan.row)?;
    let fresh_source =
        open_or_create_dir(&fresh_library, &plan.row.folder, false).map_err(|_| stale())?;
    if identity(&source)? != identity(&fresh_source)? {
        return Err(stale());
    }
    let record = SkillSnapshot {
        revision_id: plan.revision_id.clone(),
        manifest_hash: plan.row.manifest_hash.clone(),
        directory_identity: identity(&staging)?,
        payload_identity: identity(&payload)?,
        created_at: chrono::Utc::now().timestamp_millis(),
    };
    let marker = SnapshotMarker {
        schema_version: 1,
        skill_id: plan.skill_id.clone(),
        snapshot: record.clone(),
    };
    let bytes = serde_json::to_vec(&marker)?;
    let publication = publish_immutable_file(
        &staging,
        MARKER,
        ".marker-",
        &bytes,
        MARKER_LIMIT,
        ImmutablePublishFault::None,
        || Ok(()),
    )
    .map_err(|_| io())?;
    if publication.bytes != bytes {
        return Err(invalid());
    }
    let checked_stage = verify_artifact(&snapshots, &attempt, plan, control_identity.clone())?;
    if checked_stage.record != record {
        return Err(invalid());
    }
    checked_stage.recheck_entry(&snapshots, &attempt)?;
    let (fresh_control, fresh_snapshots) = snapshot_root(control, false)?;
    let fresh_stage =
        open_or_create_dir(&fresh_snapshots, &attempt, false).map_err(|_| invalid())?;
    if fresh_control != control_identity
        || identity(&fresh_snapshots)? != identity(&snapshots)?
        || identity(&fresh_stage)? != record.directory_identity
    {
        return Err(invalid());
    }
    let moved = publish_directory(&snapshots, &attempt, &plan.revision_id)?;
    sync_dir(&snapshots).map_err(|_| io())?;
    let (fresh_control, fresh_snapshots) = snapshot_root(control, false)?;
    if fresh_control != control_identity || identity(&fresh_snapshots)? != identity(&snapshots)? {
        return Err(invalid());
    }
    let artifact = verify_artifact(&fresh_snapshots, &plan.revision_id, plan, control_identity)?;
    if moved && artifact.record != record {
        return Err(invalid());
    }
    artifact.recheck(control)?;
    Ok(artifact)
}

fn open_source_library(row: &RevisionRow) -> Result<Dir, AppError> {
    let path = PathBuf::from(&row.canonical_path);
    let verified = verify_stored_root(&path, &row.library_identity).map_err(|_| stale())?;
    if verified != path {
        return Err(stale());
    }
    let library = open_verified_root(&verified, &row.library_identity).map_err(|_| stale())?;
    if verify_stored_root(&path, &row.library_identity).map_err(|_| stale())? != verified {
        return Err(stale());
    }
    Ok(library)
}

struct Artifact {
    record: SkillSnapshot,
    control_identity: String,
    snapshots_identity: String,
    #[cfg(target_os = "macos")]
    tree: TreeStamps,
    #[cfg(target_os = "macos")]
    marker: FileStamp,
}

impl Artifact {
    fn recheck(&self, control: &Path) -> Result<(), AppError> {
        let (control_identity, root) = snapshot_root(control, false)?;
        if control_identity != self.control_identity || identity(&root)? != self.snapshots_identity
        {
            return Err(invalid());
        }
        self.recheck_entry(&root, &self.record.revision_id)?;
        let (fresh_control, fresh_root) = snapshot_root(control, false)?;
        if fresh_control != control_identity
            || identity(&fresh_root)? != self.snapshots_identity
            || cap_identity(
                &fresh_root
                    .symlink_metadata(&self.record.revision_id)
                    .map_err(|_| invalid())?,
            ) != self.record.directory_identity
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn recheck_entry(&self, root: &Dir, entry: &str) -> Result<(), AppError> {
        let directory = open_or_create_dir(root, entry, false).map_err(|_| invalid())?;
        let payload = open_or_create_dir(&directory, "files", false).map_err(|_| invalid())?;
        if identity(&directory)? != self.record.directory_identity
            || identity(&payload)? != self.record.payload_identity
        {
            return Err(invalid());
        }
        #[cfg(target_os = "macos")]
        {
            self.tree.recheck(&payload).map_err(|_| invalid())?;
            if FileStamp::from(directory.symlink_metadata(MARKER).map_err(|_| invalid())?)
                != self.marker
            {
                return Err(invalid());
            }
        }
        verify_wrapper(&directory)?;
        let fresh_directory = open_or_create_dir(root, entry, false).map_err(|_| invalid())?;
        let fresh_payload =
            open_or_create_dir(&fresh_directory, "files", false).map_err(|_| invalid())?;
        if identity(&fresh_directory)? != self.record.directory_identity
            || identity(&fresh_payload)? != self.record.payload_identity
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn verify_artifact(
    root: &Dir,
    entry: &str,
    plan: &Plan,
    control_identity: String,
) -> Result<Artifact, AppError> {
    let directory = open_or_create_dir(root, entry, false).map_err(|_| invalid())?;
    verify_wrapper(&directory)?;
    let payload = open_or_create_dir(&directory, "files", false).map_err(|_| invalid())?;
    #[cfg(target_os = "macos")]
    let tree = TreeStamps::capture(
        &payload,
        plan.files.iter().map(|file| file.relative_path.as_str()),
    )
    .map_err(|_| invalid())?;
    #[cfg(target_os = "macos")]
    let marker_stamp = directory
        .symlink_metadata(MARKER)
        .map_err(|_| invalid())?
        .into();
    let bytes = read_immutable_file(&directory, MARKER, MARKER_LIMIT)
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let marker: SnapshotMarker = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if marker.schema_version != 1
        || marker.skill_id != plan.skill_id
        || marker.snapshot.revision_id != plan.revision_id
        || marker.snapshot.manifest_hash != plan.row.manifest_hash
        || marker.snapshot.created_at < 0
        || marker.snapshot.directory_identity != identity(&directory)?
        || marker.snapshot.payload_identity != identity(&payload)?
        || serde_json::to_vec(&marker)? != bytes
    {
        return Err(invalid());
    }
    verify_frozen_tree(&payload, &plan.files).map_err(|_| invalid())?;
    let artifact = Artifact {
        record: marker.snapshot,
        control_identity,
        snapshots_identity: identity(root)?,
        #[cfg(target_os = "macos")]
        tree,
        #[cfg(target_os = "macos")]
        marker: marker_stamp,
    };
    artifact.recheck_entry(root, entry)?;
    Ok(artifact)
}

fn verify_wrapper(directory: &Dir) -> Result<(), AppError> {
    #[cfg(target_os = "macos")]
    {
        use cap_std::fs::MetadataExt;
        if directory.dir_metadata().map_err(|_| invalid())?.mode() & 0o077 != 0 {
            return Err(invalid());
        }
    }
    let mut names = directory
        .entries()
        .map_err(|_| invalid())?
        .take(3)
        .map(|entry| Ok(entry.map_err(|_| invalid())?.file_name()))
        .collect::<Result<Vec<_>, AppError>>()?;
    names.sort();
    if names != ["files", MARKER] {
        return Err(invalid());
    }
    Ok(())
}

fn snapshot_root(control: &Path, create: bool) -> Result<(String, Dir), AppError> {
    let root = open_control_root(control).map_err(|_| invalid())?;
    let hub = open_or_create_dir(&root, "skill_hub", create).map_err(|_| invalid())?;
    let snapshots = open_or_create_dir(&hub, "snapshots", create).map_err(|_| invalid())?;
    Ok((identity(&root)?, snapshots))
}

#[cfg(target_os = "macos")]
fn create_private_dir(parent: &Dir, name: &str) -> Result<(), AppError> {
    use cap_std::fs::{DirBuilder, DirBuilderExt};
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    parent.create_dir_with(name, &builder).map_err(|_| io())
}

#[cfg(not(target_os = "macos"))]
fn create_private_dir(_: &Dir, _: &str) -> Result<(), AppError> {
    Err(io())
}

#[cfg(target_os = "macos")]
fn publish_directory(parent: &Dir, from: &str, to: &str) -> Result<bool, AppError> {
    let handle = parent.try_clone().map_err(|_| io())?.into_std_file();
    match rustix::fs::renameat_with(
        &handle,
        from,
        &handle,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::EXIST) => Ok(false),
        Err(_) => Err(io()),
    }
}

#[cfg(not(target_os = "macos"))]
fn publish_directory(_: &Dir, _: &str, _: &str) -> Result<bool, AppError> {
    Err(io())
}

fn identity(directory: &Dir) -> Result<String, AppError> {
    Ok(cap_identity(
        &directory.dir_metadata().map_err(|_| invalid())?,
    ))
}

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn stale() -> AppError {
    AppError::skill_hub("BASE_STALE", "Skill 当前版本或文件已变化，请刷新后重试")
}
fn invalid() -> AppError {
    AppError::skill_hub("SNAPSHOT_INVALID", "无法验证 Skill 快照或其文件")
}
fn io() -> AppError {
    AppError::skill_hub("SNAPSHOT_IO", "无法安全保存 Skill 快照")
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod restore_preview;

#[cfg(target_os = "macos")]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod restore_apply;
