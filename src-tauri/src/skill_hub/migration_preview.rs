use std::{
    fs,
    path::{Path, PathBuf},
};

use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::domain::errors::AppError;

use super::{
    domain::{
        ImportBaselineSkill, ImportClassification, ImportPreviewPlanCore, SkillLibrary, SkillStatus,
    },
    import_backup::FrozenSkillFile,
    import_persistence::open_or_create_dir,
    import_stage::verify_frozen_tree,
    repositories::SkillHubRepository,
    security::{cap_identity, directory_path_identity, open_verified_root, verify_stored_root},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MigrationAction {
    PublishNew,
    ReuseExisting,
    Blocked,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MigrationPreview {
    pub(crate) migration_hash: String,
    pub(crate) action: MigrationAction,
    pub(crate) block_reason: Option<String>,
    pub(crate) source_parent_path: Option<PathBuf>,
    pub(crate) source_parent_identity: Option<String>,
    pub(crate) target_identity: Option<String>,
    pub(crate) requires_ownership_confirmation: bool,
    #[serde(flatten)]
    pub(crate) import: ImportPreviewPlanCore,
}

pub(super) async fn build_migration_preview(
    repository: &SkillHubRepository,
    control: &Path,
    library: &SkillLibrary,
    central: &[ImportBaselineSkill],
    import: ImportPreviewPlanCore,
) -> Result<MigrationPreview, AppError> {
    let action = match migration_action(repository, library, central, &import).await? {
        Ok(action) => action,
        Err(reason) => return result(import, MigrationAction::Blocked, Some(reason), None),
    };
    let path = control.to_owned();
    let library = library.clone();
    let (import, checked) = tokio::task::spawn_blocking(move || {
        let checked = check_paths(&path, &library, &import, action, || {});
        (import, checked)
    })
    .await
    .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", "本地 Skill 迁移检查异常终止"))?;
    match checked {
        Ok(checked) => result(import, action, None, Some(checked)),
        Err(reason) => result(import, MigrationAction::Blocked, Some(reason), None),
    }
}

async fn migration_action(
    repository: &SkillHubRepository,
    library: &SkillLibrary,
    central: &[ImportBaselineSkill],
    import: &ImportPreviewPlanCore,
) -> Result<Result<MigrationAction, &'static str>, AppError> {
    match import.classification {
        ImportClassification::New => return Ok(Ok(MigrationAction::PublishNew)),
        ImportClassification::AlreadyManaged => return Ok(Err("ALREADY_MANAGED")),
        ImportClassification::NameConflict => return Ok(Err("NAME_CONFLICT")),
        ImportClassification::FolderConflict => return Ok(Err("FOLDER_CONFLICT")),
        ImportClassification::DuplicateContent => {}
    }
    let source_hash = Some(import.source.manifest_hash.as_str());
    let matching = central
        .iter()
        .filter(|skill| skill.manifest_hash.as_deref() == source_hash)
        .count();
    if matching != 1 {
        return Ok(Err("DUPLICATE_AMBIGUOUS"));
    }
    let source_name = import.source.name.as_ref().map(|name| name.to_lowercase());
    if central.iter().any(|skill| {
        skill.manifest_hash.as_deref() != source_hash
            && skill.name.as_ref().map(|name| name.to_lowercase()) == source_name
    }) {
        return Ok(Err("NAME_CONFLICT"));
    }
    let Some(id) = import.target.existing_skill_id.as_deref() else {
        return Ok(Err("DUPLICATE_UNVERIFIED"));
    };
    let detail = repository.get_skill(id).await?;
    if detail.status != SkillStatus::Valid
        || detail.pending_restore.is_some()
        || detail.library_id != library.id
        || Some(detail.folder.as_str()) != import.target.existing_folder.as_deref()
        || detail.current_manifest_hash.as_deref() != source_hash
        || detail.current_files != import.source.files
    {
        return Ok(Err("DUPLICATE_UNVERIFIED"));
    }
    Ok(Ok(MigrationAction::ReuseExisting))
}

struct CheckedPaths {
    parent: PathBuf,
    parent_identity: String,
    target_identity: Option<String>,
}

fn check_paths(
    control: &Path,
    library: &SkillLibrary,
    import: &ImportPreviewPlanCore,
    action: MigrationAction,
    before_final_recheck: impl FnOnce(),
) -> Result<CheckedPaths, &'static str> {
    let source = Path::new(&import.source.canonical_path);
    let central = Path::new(&library.canonical_path);
    let control = control.canonicalize().map_err(|_| "SOURCE_UNVERIFIED")?;
    let control_identity = path_identity(&control)?;
    if has_ancestor_identity(source, &control_identity)?
        || has_ancestor_identity(&control, &import.source.identity)?
        || has_ancestor_identity(central, &import.source.identity)?
        || has_ancestor_identity(source, &library.identity)?
        || has_ancestor_identity(&control, &library.identity)?
        || is_in_control_tree(central, &control.join("skill_hub"))?
    {
        return Err("OVERLAPPING_ROOTS");
    }
    let parent = source.parent().ok_or("SOURCE_UNVERIFIED")?;
    let source_folder = source
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("SOURCE_UNVERIFIED")?;
    if source_folder != import.source.folder {
        return Err("SOURCE_UNVERIFIED");
    }
    let parent_identity = path_identity(parent)?;

    let files = frozen_files(&import.source.files);
    let selected = open_child(parent, &parent_identity, source_folder)?;
    let source_proof = VerifiedTree::capture(&selected, &files)?;
    if source_proof.identity != import.source.identity {
        return Err("SOURCE_UNVERIFIED");
    }
    let target = if action == MigrationAction::ReuseExisting {
        let folder = import
            .target
            .existing_folder
            .as_deref()
            .ok_or("DUPLICATE_UNVERIFIED")?;
        let target =
            open_child(central, &library.identity, folder).map_err(|_| "DUPLICATE_UNVERIFIED")?;
        let target_proof =
            VerifiedTree::capture(&target, &files).map_err(|_| "DUPLICATE_UNVERIFIED")?;
        if target_proof.identity == source_proof.identity {
            return Err("ALREADY_MANAGED");
        }
        Some((folder, target_proof))
    } else {
        None
    };
    before_final_recheck();
    let selected = open_child(parent, &parent_identity, source_folder)?;
    source_proof.recheck(&selected, &files)?;
    if let Some((folder, target_proof)) = &target {
        let fresh_target =
            open_child(central, &library.identity, folder).map_err(|_| "DUPLICATE_UNVERIFIED")?;
        target_proof
            .recheck(&fresh_target, &files)
            .map_err(|_| "DUPLICATE_UNVERIFIED")?;
    }

    let selected = open_child(parent, &parent_identity, source_folder)?;
    if dir_identity(&selected)? != source_proof.identity {
        return Err("SOURCE_UNVERIFIED");
    }
    let target_identity = if let Some((folder, target_proof)) = target {
        let fresh_target =
            open_child(central, &library.identity, folder).map_err(|_| "DUPLICATE_UNVERIFIED")?;
        if dir_identity(&fresh_target).map_err(|_| "DUPLICATE_UNVERIFIED")? != target_proof.identity
        {
            return Err("DUPLICATE_UNVERIFIED");
        }
        Some(target_proof.identity)
    } else {
        let root = reopen(central, &library.identity)?;
        if !matches!(
            root.symlink_metadata(&import.target.proposed_folder),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ) {
            return Err("FOLDER_CONFLICT");
        }
        None
    };

    Ok(CheckedPaths {
        parent: parent.to_owned(),
        parent_identity,
        target_identity,
    })
}

pub(super) fn frozen_files(files: &[super::domain::SkillFile]) -> Vec<FrozenSkillFile> {
    files
        .iter()
        .map(|file| FrozenSkillFile {
            relative_path: file.relative_path.clone(),
            sha256: file.sha256.clone(),
            size_bytes: file.size_bytes,
            executable: file.executable,
            kind: file.kind.clone(),
            previewable: file.previewable,
        })
        .collect()
}

pub(super) struct VerifiedTree {
    pub(super) identity: String,
    #[cfg(target_os = "macos")]
    stamps: super::import_persistence::TreeStamps,
}

impl VerifiedTree {
    pub(super) fn capture(
        directory: &Dir,
        files: &[FrozenSkillFile],
    ) -> Result<Self, &'static str> {
        let proof = Self {
            identity: dir_identity(directory)?,
            #[cfg(target_os = "macos")]
            stamps: super::import_persistence::TreeStamps::capture(
                directory,
                files.iter().map(|file| file.relative_path.as_str()),
            )
            .map_err(|_| "SOURCE_UNVERIFIED")?,
        };
        #[cfg(target_os = "macos")]
        verify_frozen_tree(directory, files).map_err(|_| "SOURCE_UNVERIFIED")?;
        proof.recheck(directory, files)?;
        Ok(proof)
    }

    pub(super) fn recheck(
        &self,
        directory: &Dir,
        _files: &[FrozenSkillFile],
    ) -> Result<(), &'static str> {
        if dir_identity(directory)? != self.identity {
            return Err("SOURCE_UNVERIFIED");
        }
        #[cfg(target_os = "macos")]
        self.stamps
            .recheck(directory)
            .map_err(|_| "SOURCE_UNVERIFIED")?;
        #[cfg(not(target_os = "macos"))]
        verify_frozen_tree(directory, _files).map_err(|_| "SOURCE_UNVERIFIED")?;
        Ok(())
    }
}

fn has_ancestor_identity(path: &Path, identity: &str) -> Result<bool, &'static str> {
    for ancestor in path
        .ancestors()
        .take_while(|ancestor| ancestor.is_absolute())
    {
        if path_identity(ancestor)? == identity {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_in_control_tree(path: &Path, control_tree: &Path) -> Result<bool, &'static str> {
    match fs::metadata(control_tree) {
        Ok(metadata) => {
            let identity = directory_path_identity(control_tree, &metadata)
                .map_err(|_| "SOURCE_UNVERIFIED")?;
            has_ancestor_identity(path, &identity)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("SOURCE_UNVERIFIED"),
    }
}

fn path_identity(path: &Path) -> Result<String, &'static str> {
    let metadata = fs::metadata(path).map_err(|_| "SOURCE_UNVERIFIED")?;
    directory_path_identity(path, &metadata).map_err(|_| "SOURCE_UNVERIFIED")
}

pub(super) fn open_child(path: &Path, identity: &str, folder: &str) -> Result<Dir, &'static str> {
    let root = reopen(path, identity)?;
    open_or_create_dir(&root, folder, false).map_err(|_| "SOURCE_UNVERIFIED")
}

fn reopen(path: &Path, identity: &str) -> Result<Dir, &'static str> {
    if verify_stored_root(path, identity).map_err(|_| "SOURCE_UNVERIFIED")? != path {
        return Err("SOURCE_UNVERIFIED");
    }
    open_verified_root(path, identity).map_err(|_| "SOURCE_UNVERIFIED")
}

pub(super) fn dir_identity(directory: &Dir) -> Result<String, &'static str> {
    directory
        .dir_metadata()
        .map(|metadata| cap_identity(&metadata))
        .map_err(|_| "SOURCE_UNVERIFIED")
}

fn result(
    import: ImportPreviewPlanCore,
    action: MigrationAction,
    block_reason: Option<&'static str>,
    checked: Option<CheckedPaths>,
) -> Result<MigrationPreview, AppError> {
    let mut preview = MigrationPreview {
        migration_hash: String::new(),
        action,
        block_reason: block_reason.map(str::to_owned),
        source_parent_path: checked.as_ref().map(|paths| paths.parent.clone()),
        source_parent_identity: checked.as_ref().map(|paths| paths.parent_identity.clone()),
        target_identity: checked.and_then(|paths| paths.target_identity),
        requires_ownership_confirmation: action != MigrationAction::Blocked,
        import,
    };
    preview.migration_hash = compute_migration_hash(&preview)?;
    Ok(preview)
}

pub(super) fn compute_migration_hash(preview: &MigrationPreview) -> Result<String, AppError> {
    let bytes = serde_json::to_vec(&(
        "local-skill-migration-v1",
        &preview.import.plan_hash,
        preview.action,
        &preview.block_reason,
        &preview.source_parent_path,
        &preview.source_parent_identity,
        &preview.target_identity,
    ))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::{db::Database, skill_hub::services::SkillHubService};
    use tempfile::tempdir;

    #[tokio::test]
    async fn migration_preview_rechecks_destination_at_the_end() {
        let temp = tempdir().unwrap();
        let central = temp.path().join("central");
        let source = temp.path().join("external/source");
        let control = temp.path().join("control");
        fs::create_dir(&central).unwrap();
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&control).unwrap();
        let bytes = b"---\nname: Example\ndescription: Migration\n---\noriginal";
        fs::write(source.join("SKILL.md"), bytes).unwrap();
        let database = Database::connect_path(control.join("promptdock.sqlite3"))
            .await
            .unwrap();
        let service = SkillHubService::new(database.pool().clone());
        let library = service
            .configure_library(central.display().to_string())
            .await
            .unwrap();
        let import = service
            .preview_local_import(source.display().to_string())
            .await
            .unwrap();
        let occupied = central.join("source");
        let blocked = check_paths(
            &control,
            &library,
            &import,
            MigrationAction::PublishNew,
            || {
                fs::create_dir(&occupied).unwrap();
            },
        );
        assert_eq!(blocked.err(), Some("FOLDER_CONFLICT"));
        assert!(occupied.is_dir());
        fs::write(occupied.join("SKILL.md"), bytes).unwrap();
        service.scan_library().await.unwrap();
        let import = service
            .preview_local_import(source.display().to_string())
            .await
            .unwrap();
        assert_eq!(
            import.classification,
            ImportClassification::DuplicateContent
        );
        let edited = b"changed after target verification";
        let blocked = check_paths(
            &control,
            &library,
            &import,
            MigrationAction::ReuseExisting,
            || {
                fs::write(occupied.join("SKILL.md"), edited).unwrap();
            },
        );
        assert_eq!(blocked.err(), Some("DUPLICATE_UNVERIFIED"));
        assert_eq!(fs::read(occupied.join("SKILL.md")).unwrap(), edited);
        assert_eq!(fs::read(source.join("SKILL.md")).unwrap(), bytes);
    }
}
