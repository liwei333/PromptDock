use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, Metadata, OpenOptions};
use serde_yaml::Value as YamlValue;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::domain::errors::AppError;

use super::{
    domain::{
        CandidateScan, ImportBaseline, ImportBaselineSkill, ImportClassification, ImportDiff,
        ImportDiffEntry, ImportOwnership, ImportPreviewPlanCore, ImportSourceSummary,
        ImportTargetSummary, LibraryStatus, ParsedFrontmatter, SkillDetail, SkillFile,
        SkillFilePreview, SkillLibrary, SkillListQuery, SkillScanReport, SkillStatus, SkillSummary,
        StableSnapshot,
    },
    repositories::SkillHubRepository,
    security::{
        DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES, DEFAULT_MAX_PREVIEW_BYTES,
        DEFAULT_MAX_TOTAL_BYTES, cap_identity, classify_cap_symlink, classify_cap_symlink_at,
        open_verified_root, safe_io_error, same_cap_identity, validate_library_root,
        validate_relative_path, verify_stored_root,
    },
};

#[derive(Debug, Clone, Copy)]
pub struct ScanConfig {
    pub max_preview_bytes: u64,
    pub max_file_bytes: u64,
    pub max_files: usize,
    pub max_total_bytes: u64,
    pub stability_attempts: usize,
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            max_preview_bytes: DEFAULT_MAX_PREVIEW_BYTES,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: DEFAULT_MAX_FILES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            stability_attempts: 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsRacePoint {
    BeforeOpenRoot,
    BeforeOpenScanDirectory,
    BeforeOpenScanFile,
    BeforeOpenPreviewDirectory,
    BeforeOpenPreviewFile,
}

type StabilityHook = Arc<dyn Fn(usize, &Path) + Send + Sync>;
type RaceHook = Arc<dyn Fn(FsRacePoint, &Path) + Send + Sync>;
const STABILITY_RECHECK_DELAY: Duration = Duration::from_millis(5);

#[derive(Clone)]
pub struct SkillHubService {
    repository: SkillHubRepository,
    config: ScanConfig,
    stability_hook: Option<StabilityHook>,
    race_hook: Option<RaceHook>,
}

impl SkillHubService {
    pub fn new(pool: SqlitePool) -> Self {
        Self::with_config(pool, ScanConfig::default())
    }

    pub fn with_config(pool: SqlitePool, config: ScanConfig) -> Self {
        Self {
            repository: SkillHubRepository::new(pool),
            config,
            stability_hook: None,
            race_hook: None,
        }
    }

    #[cfg(test)]
    pub fn with_config_and_hook(pool: SqlitePool, config: ScanConfig, hook: StabilityHook) -> Self {
        Self {
            repository: SkillHubRepository::new(pool),
            config,
            stability_hook: Some(hook),
            race_hook: None,
        }
    }

    #[cfg(test)]
    pub fn with_race_hook(pool: SqlitePool, hook: RaceHook) -> Self {
        Self {
            repository: SkillHubRepository::new(pool),
            config: ScanConfig::default(),
            stability_hook: None,
            race_hook: Some(hook),
        }
    }

    pub async fn get_library(&self) -> Result<Option<SkillLibrary>, AppError> {
        self.repository.get_library().await
    }

    pub async fn configure_library(&self, path: String) -> Result<SkillLibrary, AppError> {
        let job_id = self
            .repository
            .start_configure_job(&sha256_hex(path.as_bytes()))
            .await?;
        let result = match tokio::task::spawn_blocking(move || validate_library_root(path)).await {
            Ok(result) => result,
            Err(_) => Err(AppError::skill_hub("ROOT_UNVERIFIED", "目录验证任务失败")),
        };
        let validated = match result {
            Ok(validated) => validated,
            Err(error) => {
                self.repository
                    .fail_configure_job(&job_id, error.code())
                    .await?;
                return Err(error);
            }
        };
        let configured = self
            .repository
            .configure_library(
                &validated.display_path,
                &validated.canonical_path.to_string_lossy(),
                &validated.identity,
            )
            .await;
        match configured {
            Ok(library) => {
                self.repository.complete_configure_job(&job_id).await?;
                Ok(library)
            }
            Err(error) => {
                self.repository
                    .fail_configure_job(&job_id, error.code())
                    .await?;
                Err(error)
            }
        }
    }

    pub async fn scan_library(&self) -> Result<SkillScanReport, AppError> {
        let library = self
            .repository
            .get_library()
            .await?
            .ok_or_else(|| AppError::skill_hub("ROOT_UNVERIFIED", "尚未配置中央库"))?;
        let job_id = self
            .repository
            .start_scan_job(&sha256_hex(library.canonical_path.as_bytes()))
            .await?;
        self.repository
            .set_library_status(&library.id, LibraryStatus::Scanning, None)
            .await?;

        let path = PathBuf::from(&library.canonical_path);
        let identity = library.identity.clone();
        let config = self.config;
        let stability_hook = self.stability_hook.clone();
        let race_hook = self.race_hook.clone();
        let joined = tokio::task::spawn_blocking(move || {
            let canonical = verify_stored_root(&path, &identity)?;
            run_race_hook(&race_hook, FsRacePoint::BeforeOpenRoot, Path::new(""));
            let root = open_verified_root(&canonical, &identity)?;
            scan_root(&root, &canonical, config, stability_hook, race_hook)
        })
        .await;
        let scan_result = match joined {
            Ok(result) => result,
            Err(_) => Err(AppError::skill_hub("ROOT_UNVERIFIED", "扫描任务异常终止")),
        };

        match scan_result {
            Ok((candidates, excluded)) => match self
                .repository
                .commit_scan(&library.id, &job_id, candidates, excluded)
                .await
            {
                Ok(report) => Ok(report),
                Err(error) => {
                    self.fail_scan(&library.id, &job_id, &error).await;
                    Err(error)
                }
            },
            Err(error) => {
                self.fail_scan(&library.id, &job_id, &error).await;
                Err(error)
            }
        }
    }

    async fn fail_scan(&self, library_id: &str, job_id: &str, error: &AppError) {
        let _ = self
            .repository
            .fail_scan_job(library_id, job_id, error.code(), &error.to_string())
            .await;
    }

    pub async fn list_skills(&self) -> Result<Vec<SkillSummary>, AppError> {
        self.query_skills(SkillListQuery::default()).await
    }

    pub async fn query_skills(&self, query: SkillListQuery) -> Result<Vec<SkillSummary>, AppError> {
        self.repository.list_skills(&query).await
    }

    pub async fn get_skill(&self, id: &str) -> Result<SkillDetail, AppError> {
        self.repository.get_skill(id).await
    }

    pub async fn preview_local_import(
        &self,
        source_path: String,
    ) -> Result<ImportPreviewPlanCore, AppError> {
        let (baseline, inspection) = self.inspect_local_import(source_path).await?;
        build_import_plan(&baseline, &inspection)
    }

    pub(crate) async fn preview_local_migration(
        &self,
        source_path: String,
        control: &Path,
    ) -> Result<super::migration_preview::MigrationPreview, AppError> {
        let (baseline, inspection) = self.inspect_local_import(source_path).await?;
        let import = build_import_plan(&baseline, &inspection)?;
        super::migration_preview::build_migration_preview(
            &self.repository,
            control,
            &baseline.library,
            inspection.central_skills.as_deref().unwrap_or_default(),
            import,
        )
        .await
    }

    async fn inspect_local_import(
        &self,
        source_path: String,
    ) -> Result<(ImportBaseline, ImportSourceInspection), AppError> {
        let baseline = self.repository.import_baseline().await?;
        let inspection_baseline = baseline.clone();
        let config = self.config;
        let stability_hook = self.stability_hook.clone();
        let race_hook = self.race_hook.clone();
        let inspection = tokio::task::spawn_blocking(move || {
            inspect_import_source(
                source_path,
                &inspection_baseline,
                config,
                stability_hook,
                race_hook,
            )
        })
        .await
        .map_err(|_| AppError::skill_hub("ROOT_UNVERIFIED", "本地 Skill 验证任务异常终止"))??;
        Ok((baseline, inspection))
    }

    pub async fn preview_file(
        &self,
        skill_id: &str,
        relative_path: &str,
    ) -> Result<SkillFilePreview, AppError> {
        let relative = validate_relative_path(relative_path)?;
        let (library, skill, indexed) = self
            .repository
            .indexed_file(skill_id, relative_path)
            .await?;
        if indexed.size_bytes as u64 > self.config.max_preview_bytes {
            return Err(AppError::skill_hub(
                "FILE_TOO_LARGE",
                "文件超过纯文本预览上限",
            ));
        }
        if !indexed.previewable {
            return Err(AppError::skill_hub(
                "PREVIEW_UNAVAILABLE",
                "该文件不是可预览的 UTF-8 文本",
            ));
        }
        validate_folder_component(&skill.folder)?;
        let root_path = PathBuf::from(&library.canonical_path);
        let identity = library.identity.clone();
        let folder = skill.folder.clone();
        let expected_hash = indexed.sha256.clone();
        let max_preview_bytes = self.config.max_preview_bytes;
        let race_hook = self.race_hook.clone();
        let content = tokio::task::spawn_blocking(move || {
            let canonical = verify_stored_root(&root_path, &identity)?;
            run_race_hook(&race_hook, FsRacePoint::BeforeOpenRoot, Path::new(""));
            let root = open_verified_root(&canonical, &identity)?;
            let folder_path = PathBuf::from(&folder);
            let mut current = open_dir_checked_at(
                &root,
                Path::new(&folder),
                "Skill 目录",
                Path::new(""),
                race_hook.as_ref(),
                FsRacePoint::BeforeOpenPreviewDirectory,
                &folder_path,
            )?;
            let components = relative.components().collect::<Vec<_>>();
            for (index, component) in components.iter().enumerate() {
                let Component::Normal(name) = component else {
                    return Err(AppError::skill_hub("PATH_ESCAPE", "文件路径不在 Skill 内"));
                };
                let mut logical = folder_path.clone();
                for part in &components[..=index] {
                    logical.push(part.as_os_str());
                }
                if index + 1 == components.len() {
                    let (mut file, metadata) = open_file_checked(
                        &current,
                        name,
                        "预览文件",
                        logical.parent().unwrap_or(Path::new("")),
                        race_hook.as_ref(),
                        FsRacePoint::BeforeOpenPreviewFile,
                        &logical,
                    )?;
                    if metadata.len() > max_preview_bytes {
                        return Err(AppError::skill_hub(
                            "FILE_TOO_LARGE",
                            "文件超过纯文本预览上限",
                        ));
                    }
                    let bytes = read_bounded(&mut file, max_preview_bytes, "预览文件")?;
                    if sha256_hex(&bytes) != expected_hash {
                        return Err(AppError::skill_hub(
                            "CONTENT_UPDATING",
                            "文件内容已变化，请重新扫描后预览",
                        ));
                    }
                    return String::from_utf8(bytes).map_err(|_| {
                        AppError::skill_hub("PREVIEW_UNAVAILABLE", "该文件不是 UTF-8 文本")
                    });
                }
                current = open_dir_checked_at(
                    &current,
                    Path::new(name),
                    "预览目录",
                    logical.parent().unwrap_or(Path::new("")),
                    race_hook.as_ref(),
                    FsRacePoint::BeforeOpenPreviewDirectory,
                    &logical,
                )?;
            }
            Err(AppError::skill_hub("PATH_ESCAPE", "文件路径不在 Skill 内"))
        })
        .await
        .map_err(|_| AppError::skill_hub("PREVIEW_UNAVAILABLE", "文件预览任务失败"))??;
        Ok(SkillFilePreview {
            skill_id: skill_id.to_string(),
            relative_path: relative_path.to_string(),
            sha256: indexed.sha256,
            size_bytes: indexed.size_bytes,
            content,
        })
    }
}

struct ImportSourceInspection {
    display_path: String,
    canonical_path: PathBuf,
    identity: String,
    folder: String,
    snapshot: StableSnapshot,
    managed_folder: Option<String>,
    central_skills: Option<Vec<ImportBaselineSkill>>,
    central_occupied_folders: Option<Vec<String>>,
}

fn inspect_import_source(
    source_path: String,
    baseline: &ImportBaseline,
    config: ScanConfig,
    stability_hook: Option<StabilityHook>,
    race_hook: Option<RaceHook>,
) -> Result<ImportSourceInspection, AppError> {
    let validated = validate_library_root(source_path)?;
    let selected_folder = validated
        .canonical_path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::skill_hub("SKILL_INVALID", "请选择单个 Skill 目录"))?;
    validate_folder_component(&selected_folder)?;
    let library_path = PathBuf::from(&baseline.library.canonical_path);
    let library_canonical = verify_stored_root(&library_path, &baseline.library.identity)?;
    let library_root = open_verified_root(&library_canonical, &baseline.library.identity)?;

    if validated.identity == baseline.library.identity
        || validated.canonical_path == library_canonical
    {
        return Err(AppError::skill_hub(
            "SKILL_INVALID",
            "中央库根目录不是单个 Skill，请选择其中一个一级 Skill 目录",
        ));
    }
    let contained_components = validated
        .canonical_path
        .strip_prefix(&library_canonical)
        .ok()
        .map(|relative| relative.components().collect::<Vec<_>>());
    let mut managed_folder = match contained_components.as_deref() {
        Some([Component::Normal(value)]) => Some(value.to_string_lossy().into_owned()),
        Some([]) => {
            return Err(AppError::skill_hub(
                "SKILL_INVALID",
                "中央库根目录不是单个 Skill，请选择其中一个一级 Skill 目录",
            ));
        }
        Some(_) => {
            return Err(AppError::skill_hub(
                "SKILL_INVALID",
                "Skill 内部子目录不是独立 Skill，请选择完整的 Skill 根目录",
            ));
        }
        None => None,
    };
    if managed_folder.is_none() {
        let mut entries = library_root
            .entries()
            .map_err(|error| safe_io_error(&error, "中央库目录"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| safe_io_error(&error, "中央库目录"))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let folder = entry.file_name().to_string_lossy().into_owned();
            if folder.starts_with('.') {
                continue;
            }
            validate_folder_component(&folder)?;
            let path = Path::new(&folder);
            let metadata = match library_root.symlink_metadata(path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.is_dir() && cap_identity(&metadata) == validated.identity {
                managed_folder = Some(folder);
                break;
            }
        }
    }
    let (central_candidates, _) = scan_root(
        &library_root,
        &library_canonical,
        config,
        stability_hook.clone(),
        race_hook.clone(),
    )?;
    let mut central_occupied_folders = central_candidates
        .iter()
        .map(|candidate| candidate.folder.clone())
        .collect::<Vec<_>>();
    if library_root
        .symlink_metadata(Path::new(&selected_folder))
        .is_ok()
        && !central_occupied_folders.contains(&selected_folder)
    {
        central_occupied_folders.push(selected_folder.clone());
        central_occupied_folders.sort();
    }
    let central_skills = central_candidates
        .iter()
        .filter_map(|candidate| {
            let snapshot = candidate.snapshot.as_ref()?;
            let indexed = baseline
                .skills
                .iter()
                .find(|skill| skill.folder == candidate.folder);
            Some(ImportBaselineSkill {
                id: indexed.map(|skill| skill.id.clone()).unwrap_or_default(),
                folder: candidate.folder.clone(),
                name: Some(snapshot.frontmatter.name.clone()),
                manifest_hash: Some(snapshot.manifest_hash.clone()),
                files: snapshot.files.clone(),
            })
        })
        .collect::<Vec<_>>();
    let (folder, snapshot) = if let Some(folder) = managed_folder.as_deref() {
        let candidate = central_candidates
            .iter()
            .find(|candidate| candidate.folder == folder)
            .ok_or_else(|| {
                AppError::skill_hub(
                    "SKILL_INVALID",
                    "所选中央库一级目录不是可管理的 Skill 根目录",
                )
            })?;
        let snapshot = candidate.snapshot.clone().ok_or_else(|| {
            AppError::skill_hub(
                candidate.error_code.unwrap_or("SKILL_INVALID"),
                candidate
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "所选中央 Skill 无法生成安全快照".to_string()),
            )
        })?;
        let metadata = library_root
            .symlink_metadata(Path::new(folder))
            .map_err(|error| safe_io_error(&error, "Skill 目录"))?;
        if !metadata.is_dir() || cap_identity(&metadata) != validated.identity {
            return Err(AppError::skill_hub(
                "CONTENT_UPDATING",
                "Skill 目录身份在预览期间发生变化",
            ));
        }
        (folder.to_string(), snapshot)
    } else {
        let parent_path = validated
            .canonical_path
            .parent()
            .ok_or_else(|| AppError::skill_hub("ROOT_UNVERIFIED", "无法验证本地 Skill 父目录"))?;
        let folder_name = validated
            .canonical_path
            .file_name()
            .ok_or_else(|| AppError::skill_hub("SKILL_INVALID", "请选择单个 Skill 目录"))?;
        let parent = Dir::open_ambient_dir(parent_path, cap_std::ambient_authority())
            .map_err(|error| safe_io_error(&error, "本地 Skill 父目录"))?;
        let logical = PathBuf::from(&selected_folder);
        let skill_root = open_dir_checked_at(
            &parent,
            Path::new(folder_name),
            "本地 Skill 目录",
            Path::new(""),
            race_hook.as_ref(),
            FsRacePoint::BeforeOpenScanDirectory,
            &logical,
        )?;
        let opened_identity = skill_root
            .dir_metadata()
            .map_err(|error| safe_io_error(&error, "本地 Skill 目录"))?;
        if cap_identity(&opened_identity) != validated.identity {
            return Err(AppError::skill_hub(
                "CONTENT_UPDATING",
                "本地 Skill 目录身份在预览期间发生变化",
            ));
        }
        let snapshot = stable_snapshot(
            &parent,
            Path::new(folder_name),
            &skill_root,
            &validated.canonical_path,
            Path::new(""),
            config,
            stability_hook.as_ref(),
            race_hook.as_ref(),
        )?;
        (selected_folder, snapshot)
    };
    Ok(ImportSourceInspection {
        display_path: validated.display_path,
        canonical_path: validated.canonical_path,
        identity: validated.identity,
        folder,
        snapshot,
        managed_folder,
        central_skills: Some(central_skills),
        central_occupied_folders: Some(central_occupied_folders),
    })
}

fn build_import_plan(
    baseline: &ImportBaseline,
    inspection: &ImportSourceInspection,
) -> Result<ImportPreviewPlanCore, AppError> {
    let fallback_occupied_folders = baseline
        .skills
        .iter()
        .map(|skill| skill.folder.clone())
        .collect::<Vec<_>>();
    let central_skills = inspection
        .central_skills
        .as_deref()
        .unwrap_or(&baseline.skills);
    let central_occupied_folders = inspection
        .central_occupied_folders
        .as_deref()
        .unwrap_or(&fallback_occupied_folders);
    let baseline_hash = import_baseline_hash(
        &baseline.library.id,
        &baseline.library.identity,
        central_skills,
        central_occupied_folders,
    );
    let managed_skill = inspection
        .managed_folder
        .as_deref()
        .and_then(|folder| central_skills.iter().find(|skill| skill.folder == folder));
    let (source, classification, existing, ownership, warnings) =
        if inspection.managed_folder.is_some() {
            let source = source_summary_from_snapshot(inspection, &inspection.snapshot);
            (
                source,
                ImportClassification::AlreadyManaged,
                managed_skill,
                ImportOwnership {
                    source: "managed".to_string(),
                    target: "managed".to_string(),
                    reason: "所选目录已属于当前中央库或与受管理 Skill 是同一物理对象".to_string(),
                },
                vec!["所选目录已经由当前中央库管理，不会生成复制操作。".to_string()],
            )
        } else {
            let snapshot = &inspection.snapshot;
            let source = source_summary_from_snapshot(inspection, snapshot);
            let duplicate = central_skills.iter().find(|skill| {
                skill.manifest_hash.as_deref() == Some(snapshot.manifest_hash.as_str())
            });
            let folder_match = central_skills
                .iter()
                .find(|skill| skill.folder == inspection.folder);
            let target_occupied = central_occupied_folders.contains(&inspection.folder);
            let name_match = central_skills.iter().find(|skill| {
                skill.name.as_ref().is_some_and(|name| {
                    name.to_lowercase() == snapshot.frontmatter.name.to_lowercase()
                }) && skill.manifest_hash.as_deref() != Some(snapshot.manifest_hash.as_str())
            });
            if let Some(skill) = duplicate {
                (
                    source,
                    ImportClassification::DuplicateContent,
                    Some(skill),
                    ImportOwnership {
                        source: "external".to_string(),
                        target: "managed".to_string(),
                        reason: "中央库已有完整 manifest 相同的受管理 Skill".to_string(),
                    },
                    vec!["中央库已存在完整内容相同的 Skill，无需复制。".to_string()],
                )
            } else if target_occupied {
                (
                    source,
                    ImportClassification::FolderConflict,
                    folder_match,
                    ImportOwnership {
                        source: "external".to_string(),
                        target: "occupied".to_string(),
                        reason: "建议目标文件夹已被不同内容占用".to_string(),
                    },
                    vec!["目标文件夹已被占用；预览不会覆盖、改名或合并。".to_string()],
                )
            } else if let Some(skill) = name_match {
                (
                    source,
                    ImportClassification::NameConflict,
                    Some(skill),
                    ImportOwnership {
                        source: "external".to_string(),
                        target: "managed".to_string(),
                        reason: "中央库存在同名但 manifest 不同的 Skill".to_string(),
                    },
                    vec!["存在同名不同内容的 Skill；预览不会覆盖、改名或合并。".to_string()],
                )
            } else {
                (
                    source,
                    ImportClassification::New,
                    None,
                    ImportOwnership {
                        source: "external".to_string(),
                        target: "unoccupied".to_string(),
                        reason: "未发现相同内容、同名或目标文件夹占用".to_string(),
                    },
                    vec!["当前仅生成预览，不会修改来源或中央库。".to_string()],
                )
            }
        };
    let source_files = inspection.snapshot.files.as_slice();
    let target_files = existing.map(|skill| skill.files.as_slice()).unwrap_or(&[]);
    let diff = if classification == ImportClassification::New {
        diff_manifests(source_files, &[])
    } else if classification == ImportClassification::AlreadyManaged {
        ImportDiff::default()
    } else {
        diff_manifests(source_files, target_files)
    };
    let target = ImportTargetSummary {
        proposed_folder: inspection.folder.clone(),
        existing_skill_id: existing
            .filter(|skill| !skill.id.is_empty())
            .map(|skill| skill.id.clone()),
        existing_folder: existing.map(|skill| skill.folder.clone()),
        existing_manifest_hash: existing.and_then(|skill| skill.manifest_hash.clone()),
    };
    let plan_bytes = serde_json::to_vec(&(
        &source,
        classification,
        &target,
        &ownership,
        &diff,
        &warnings,
        &baseline.library.id,
        &baseline.library.identity,
        &baseline_hash,
    ))?;
    Ok(ImportPreviewPlanCore {
        plan_hash: sha256_hex(&plan_bytes),
        source,
        classification,
        target,
        ownership,
        diff,
        warnings,
        library_id: baseline.library.id.clone(),
        library_identity: baseline.library.identity.clone(),
        baseline_hash,
    })
}

fn source_summary_from_snapshot(
    inspection: &ImportSourceInspection,
    snapshot: &StableSnapshot,
) -> ImportSourceSummary {
    ImportSourceSummary {
        display_path: inspection.display_path.clone(),
        canonical_path: inspection.canonical_path.to_string_lossy().into_owned(),
        identity: inspection.identity.clone(),
        folder: inspection.folder.clone(),
        name: Some(snapshot.frontmatter.name.clone()),
        description: Some(snapshot.frontmatter.description.clone()),
        manifest_hash: snapshot.manifest_hash.clone(),
        file_count: snapshot.files.len(),
        total_bytes: snapshot
            .files
            .iter()
            .map(|file| file.size_bytes as u64)
            .sum(),
        files: snapshot.files.clone(),
        metadata: snapshot.frontmatter.metadata.clone(),
    }
}

fn diff_manifests(source: &[SkillFile], target: &[SkillFile]) -> ImportDiff {
    let source_by_path = source
        .iter()
        .map(|file| (file.relative_path.as_str(), file))
        .collect::<BTreeMap<_, _>>();
    let target_by_path = target
        .iter()
        .map(|file| (file.relative_path.as_str(), file))
        .collect::<BTreeMap<_, _>>();
    let mut diff = ImportDiff::default();
    for (path, source_file) in &source_by_path {
        match target_by_path.get(path) {
            None => diff.added.push(diff_entry(Some(source_file), None)),
            Some(target_file) if **source_file != **target_file => diff
                .modified
                .push(diff_entry(Some(source_file), Some(target_file))),
            Some(_) => {}
        }
    }
    for (path, target_file) in &target_by_path {
        if !source_by_path.contains_key(path) {
            diff.removed.push(diff_entry(None, Some(target_file)));
        }
    }
    diff
}

fn diff_entry(source: Option<&SkillFile>, target: Option<&SkillFile>) -> ImportDiffEntry {
    ImportDiffEntry {
        relative_path: source
            .map(|file| file.relative_path.clone())
            .or_else(|| target.map(|file| file.relative_path.clone()))
            .expect("diff entry has one side"),
        source_sha256: source.map(|file| file.sha256.clone()),
        target_sha256: target.map(|file| file.sha256.clone()),
        source_size_bytes: source.map(|file| file.size_bytes),
        target_size_bytes: target.map(|file| file.size_bytes),
        source_executable: source.map(|file| file.executable),
        target_executable: target.map(|file| file.executable),
        source_kind: source.map(|file| file.kind.clone()),
        target_kind: target.map(|file| file.kind.clone()),
        source_previewable: source.map(|file| file.previewable),
        target_previewable: target.map(|file| file.previewable),
    }
}

fn import_baseline_hash(
    library_id: &str,
    library_identity: &str,
    skills: &[ImportBaselineSkill],
    occupied_folders: &[String],
) -> String {
    let mut hasher = Sha256::new();
    for value in [library_id, library_identity] {
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value.as_bytes());
    }
    for folder in occupied_folders {
        hasher.update((folder.len() as u64).to_le_bytes());
        hasher.update(folder.as_bytes());
    }
    for skill in skills {
        for value in [
            skill.id.as_str(),
            skill.folder.as_str(),
            skill.manifest_hash.as_deref().unwrap_or(""),
        ] {
            hasher.update((value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
        for file in &skill.files {
            for value in [file.relative_path.as_str(), file.sha256.as_str()] {
                hasher.update((value.len() as u64).to_le_bytes());
                hasher.update(value.as_bytes());
            }
            hasher.update(file.size_bytes.to_le_bytes());
            hasher.update([u8::from(file.executable)]);
            hasher.update((file.kind.len() as u64).to_le_bytes());
            hasher.update(file.kind.as_bytes());
            hasher.update([u8::from(file.previewable)]);
        }
    }
    format!("{:x}", hasher.finalize())
}

fn scan_root(
    root: &Dir,
    root_path: &Path,
    config: ScanConfig,
    stability_hook: Option<StabilityHook>,
    race_hook: Option<RaceHook>,
) -> Result<(Vec<CandidateScan>, usize), AppError> {
    let mut entries = root
        .entries()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut candidates = Vec::new();
    let mut excluded = 0;
    for entry in entries {
        let name = entry.file_name();
        let folder = name.to_string_lossy().into_owned();
        if folder.starts_with('.') {
            excluded += 1;
            continue;
        }
        let metadata = match root.symlink_metadata(Path::new(&name)) {
            Ok(metadata) => metadata,
            Err(error) => {
                candidates.push(error_candidate(folder, safe_io_error(&error, "Skill 目录")));
                continue;
            }
        };
        if is_cap_link_like(&metadata) {
            candidates.push(error_candidate(
                folder,
                classify_cap_symlink(root, Path::new(&name)),
            ));
            continue;
        }
        if !metadata.is_dir() {
            continue;
        }
        let logical = PathBuf::from(&folder);
        let skill_dir = match open_dir_checked_at(
            root,
            Path::new(&name),
            "Skill 目录",
            Path::new(""),
            race_hook.as_ref(),
            FsRacePoint::BeforeOpenScanDirectory,
            &logical,
        ) {
            Ok(directory) => directory,
            Err(error) => {
                candidates.push(error_candidate(folder, error));
                continue;
            }
        };
        let directory_identity = match skill_dir.dir_metadata() {
            Ok(metadata) => cap_identity(&metadata),
            Err(error) => {
                candidates.push(error_candidate(folder, safe_io_error(&error, "Skill 目录")));
                continue;
            }
        };
        match stable_snapshot(
            root,
            Path::new(&name),
            &skill_dir,
            &root_path.join(&name),
            &logical,
            config,
            stability_hook.as_ref(),
            race_hook.as_ref(),
        ) {
            Ok(snapshot) => candidates.push(CandidateScan {
                folder,
                directory_identity: Some(directory_identity),
                parsed: Some(snapshot.frontmatter.clone()),
                snapshot: Some(snapshot),
                status: SkillStatus::Valid,
                error_code: None,
                error_message: None,
            }),
            Err(error) => {
                let mut candidate = error_candidate(folder, error);
                candidate.directory_identity = Some(directory_identity);
                candidates.push(candidate);
            }
        }
    }
    candidates.sort_by(|left, right| left.folder.cmp(&right.folder));
    Ok((candidates, excluded))
}

fn error_candidate(folder: String, error: AppError) -> CandidateScan {
    let code = error.code();
    CandidateScan {
        folder,
        directory_identity: None,
        snapshot: None,
        parsed: None,
        status: if code == "CONTENT_UPDATING" {
            SkillStatus::Updating
        } else {
            SkillStatus::Invalid
        },
        error_code: Some(code),
        error_message: Some(error.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
fn stable_snapshot(
    root: &Dir,
    folder_name: &Path,
    skill_root: &Dir,
    skill_hook_path: &Path,
    library_relative_skill: &Path,
    config: ScanConfig,
    stability_hook: Option<&StabilityHook>,
    race_hook: Option<&RaceHook>,
) -> Result<StableSnapshot, AppError> {
    let held_identity = skill_root
        .dir_metadata()
        .map_err(|error| safe_io_error(&error, "Skill 目录"))?;
    let attempts = config.stability_attempts.max(2);
    let mut previous: Option<StableSnapshot> = None;
    for attempt in 0..attempts {
        let namespace_metadata = root
            .symlink_metadata(folder_name)
            .map_err(|error| safe_io_error(&error, "Skill 目录"))?;
        if is_cap_link_like(&namespace_metadata) {
            return Err(classify_cap_symlink(root, folder_name));
        }
        if !namespace_metadata.is_dir() || !same_cap_identity(&held_identity, &namespace_metadata) {
            return Err(AppError::skill_hub(
                "CONTENT_UPDATING",
                "Skill 目录正在变化，请稍后重试",
            ));
        }
        let current = match snapshot_once(skill_root, library_relative_skill, config, race_hook) {
            Ok(current) => current,
            Err(error) if error.code() == "CONTENT_UPDATING" => {
                previous = None;
                if let Some(hook) = stability_hook {
                    hook(attempt, skill_hook_path);
                }
                if attempt + 1 < attempts {
                    std::thread::sleep(STABILITY_RECHECK_DELAY);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        if previous
            .as_ref()
            .is_some_and(|previous| previous.manifest_hash == current.manifest_hash)
        {
            return Ok(current);
        }
        if let Some(hook) = stability_hook {
            hook(attempt, skill_hook_path);
        }
        if attempt + 1 < attempts {
            std::thread::sleep(STABILITY_RECHECK_DELAY);
        }
        previous = Some(current);
    }
    Err(AppError::skill_hub(
        "CONTENT_UPDATING",
        "Skill 内容持续变化，请稍后重试",
    ))
}

pub(crate) fn read_published_skill(root: &Dir, folder: &str) -> Result<StableSnapshot, AppError> {
    snapshot_once(root, Path::new(folder), ScanConfig::default(), None)
}

fn snapshot_once(
    skill_root: &Dir,
    library_relative_skill: &Path,
    config: ScanConfig,
    race_hook: Option<&RaceHook>,
) -> Result<StableSnapshot, AppError> {
    let mut files = Vec::new();
    let mut total_bytes = 0;
    let mut excluded_count = 0;
    let mut entry_bytes = None;
    walk_files(
        skill_root,
        Path::new(""),
        library_relative_skill,
        config,
        race_hook,
        &mut files,
        &mut total_bytes,
        &mut excluded_count,
        &mut entry_bytes,
    )?;
    files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    let entry_file = files
        .iter()
        .find(|file| file.relative_path == "SKILL.md")
        .ok_or_else(|| AppError::skill_hub("SKILL_INVALID", "SKILL.md 不存在或不可读"))?;
    if entry_file.size_bytes as u64 > config.max_preview_bytes {
        return Err(AppError::skill_hub(
            "FILE_TOO_LARGE",
            "SKILL.md 超过文本解析上限",
        ));
    }
    let frontmatter = parse_frontmatter(
        entry_bytes
            .as_deref()
            .ok_or_else(|| AppError::skill_hub("SKILL_INVALID", "SKILL.md 未被安全索引"))?,
    )?;
    let manifest_json = serde_json::to_string(&files)?;
    Ok(StableSnapshot {
        frontmatter,
        manifest_hash: sha256_hex(manifest_json.as_bytes()),
        manifest_json,
        files,
        excluded_count,
    })
}

#[allow(clippy::too_many_arguments)]
fn walk_files(
    current: &Dir,
    current_relative: &Path,
    library_relative_skill: &Path,
    config: ScanConfig,
    race_hook: Option<&RaceHook>,
    files: &mut Vec<SkillFile>,
    total_bytes: &mut u64,
    excluded_count: &mut usize,
    entry_bytes: &mut Option<Vec<u8>>,
) -> Result<(), AppError> {
    let mut entries = current
        .entries()
        .map_err(|error| safe_io_error(&error, "Skill 目录"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| safe_io_error(&error, "Skill 目录"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if name_text.contains('\\') {
            return Err(AppError::skill_hub(
                "SKILL_INVALID",
                "Skill 文件名包含不支持的路径分隔符",
            ));
        }
        let relative = current_relative.join(&name);
        let library_relative = library_relative_skill.join(&relative);
        let metadata = current
            .symlink_metadata(Path::new(&name))
            .map_err(|error| safe_io_error(&error, "Skill 文件"))?;
        let library_parent = library_relative_skill.join(current_relative);
        if is_cap_link_like(&metadata) {
            return Err(classify_cap_symlink_at(
                current,
                Path::new(&name),
                &library_parent,
            ));
        }
        if metadata.is_dir() {
            if name_text.starts_with('.') || matches!(name_text.as_ref(), "staging" | "backups") {
                *excluded_count += 1;
                continue;
            }
            let child = open_dir_checked_at(
                current,
                Path::new(&name),
                "Skill 目录",
                &library_parent,
                race_hook,
                FsRacePoint::BeforeOpenScanDirectory,
                &library_relative,
            )?;
            walk_files(
                &child,
                &relative,
                library_relative_skill,
                config,
                race_hook,
                files,
                total_bytes,
                excluded_count,
                entry_bytes,
            )?;
            continue;
        }
        if !metadata.is_file() {
            return Err(AppError::skill_hub(
                "SKILL_INVALID",
                "Skill 包含不支持的文件类型",
            ));
        }
        if files.len() >= config.max_files {
            return Err(AppError::skill_hub(
                "FILE_LIMIT_EXCEEDED",
                "Skill 文件数量超过限制",
            ));
        }
        if metadata.len() > config.max_file_bytes {
            return Err(AppError::skill_hub(
                "FILE_TOO_LARGE",
                "Skill 中存在超过单文件限制的文件",
            ));
        }
        let (mut file, opened_metadata) = open_file_checked(
            current,
            name.as_os_str(),
            "Skill 文件",
            &library_parent,
            race_hook,
            FsRacePoint::BeforeOpenScanFile,
            &library_relative,
        )?;
        let bytes = read_bounded(&mut file, config.max_file_bytes, "Skill 文件")?;
        *total_bytes = total_bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| AppError::skill_hub("FILE_LIMIT_EXCEEDED", "Skill 总大小超过限制"))?;
        if *total_bytes > config.max_total_bytes {
            return Err(AppError::skill_hub(
                "FILE_LIMIT_EXCEEDED",
                "Skill 总大小超过限制",
            ));
        }
        let relative_path = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if relative_path == "SKILL.md" {
            *entry_bytes = Some(bytes.clone());
        }
        files.push(SkillFile {
            relative_path: relative_path.clone(),
            sha256: sha256_hex(&bytes),
            size_bytes: bytes.len() as i64,
            executable: is_executable(&opened_metadata),
            kind: file_kind(Path::new(&relative_path)),
            previewable: bytes.len() as u64 <= config.max_preview_bytes
                && std::str::from_utf8(&bytes).is_ok(),
        });
    }
    Ok(())
}

fn open_dir_checked_at(
    parent: &Dir,
    name: &Path,
    context: &'static str,
    library_parent: &Path,
    race_hook: Option<&RaceHook>,
    race_point: FsRacePoint,
    logical: &Path,
) -> Result<Dir, AppError> {
    let before = parent
        .symlink_metadata(name)
        .map_err(|error| safe_io_error(&error, context))?;
    if is_cap_link_like(&before) {
        return Err(classify_cap_symlink_at(parent, name, library_parent));
    }
    if !before.is_dir() {
        return Err(AppError::skill_hub(
            "ENTRY_MISSING",
            format!("{context}已丢失"),
        ));
    }
    run_race_hook_ref(race_hook, race_point, logical);
    let directory = match parent.open_dir_nofollow(name) {
        Ok(directory) => directory,
        Err(error) => {
            return Err(classify_open_failure(
                parent,
                name,
                &error,
                context,
                library_parent,
            ));
        }
    };
    let after = directory
        .dir_metadata()
        .map_err(|error| safe_io_error(&error, context))?;
    if !after.is_dir() || !same_cap_identity(&before, &after) {
        return Err(AppError::skill_hub(
            "CONTENT_UPDATING",
            format!("{context}正在变化，请稍后重试"),
        ));
    }
    Ok(directory)
}

fn open_file_checked(
    parent: &Dir,
    name: &OsStr,
    context: &'static str,
    library_parent: &Path,
    race_hook: Option<&RaceHook>,
    race_point: FsRacePoint,
    logical: &Path,
) -> Result<(cap_std::fs::File, Metadata), AppError> {
    let path = Path::new(name);
    let before = parent
        .symlink_metadata(path)
        .map_err(|error| safe_io_error(&error, context))?;
    if is_cap_link_like(&before) {
        return Err(classify_cap_symlink_at(parent, path, library_parent));
    }
    if !before.is_file() {
        return Err(AppError::skill_hub(
            "ENTRY_MISSING",
            format!("{context}已丢失"),
        ));
    }
    run_race_hook_ref(race_hook, race_point, logical);
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = match parent.open_with(path, &options) {
        Ok(file) => file,
        Err(error) => {
            return Err(classify_open_failure(
                parent,
                path,
                &error,
                context,
                library_parent,
            ));
        }
    };
    let after = file
        .metadata()
        .map_err(|error| safe_io_error(&error, context))?;
    if !after.is_file() || !same_cap_identity(&before, &after) {
        return Err(AppError::skill_hub(
            "CONTENT_UPDATING",
            format!("{context}正在变化，请稍后重试"),
        ));
    }
    Ok((file, after))
}

fn classify_open_failure(
    parent: &Dir,
    name: &Path,
    error: &std::io::Error,
    context: &'static str,
    library_parent: &Path,
) -> AppError {
    match parent.symlink_metadata(name) {
        Ok(metadata) if is_cap_link_like(&metadata) => {
            classify_cap_symlink_at(parent, name, library_parent)
        }
        _ => safe_io_error(error, context),
    }
}

fn read_bounded(
    file: &mut cap_std::fs::File,
    limit: u64,
    context: &'static str,
) -> Result<Vec<u8>, AppError> {
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| safe_io_error(&error, context))?;
    if bytes.len() as u64 > limit {
        return Err(AppError::skill_hub(
            "FILE_TOO_LARGE",
            format!("{context}超过读取上限"),
        ));
    }
    Ok(bytes)
}

fn is_cap_link_like(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn validate_folder_component(folder: &str) -> Result<(), AppError> {
    let path = Path::new(folder);
    let mut components = path.components();
    if folder.is_empty()
        || !matches!(components.next(), Some(Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(AppError::skill_hub("PATH_ESCAPE", "Skill 目录索引无效"));
    }
    Ok(())
}

fn run_race_hook(hook: &Option<RaceHook>, point: FsRacePoint, path: &Path) {
    if let Some(hook) = hook {
        hook(point, path);
    }
}

fn run_race_hook_ref(hook: Option<&RaceHook>, point: FsRacePoint, path: &Path) {
    if let Some(hook) = hook {
        hook(point, path);
    }
}

fn parse_frontmatter(bytes: &[u8]) -> Result<ParsedFrontmatter, AppError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| AppError::skill_hub("SKILL_INVALID", "SKILL.md 必须是 UTF-8 文本"))?;
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err(AppError::skill_hub(
            "SKILL_INVALID",
            "SKILL.md 缺少 YAML frontmatter 起始分隔线",
        ));
    }
    let mut yaml_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        yaml_lines.push(line);
    }
    if !closed {
        return Err(AppError::skill_hub(
            "SKILL_INVALID",
            "SKILL.md 缺少 YAML frontmatter 结束分隔线",
        ));
    }
    let yaml: YamlValue = serde_yaml::from_str(&yaml_lines.join("\n"))
        .map_err(|_| AppError::skill_hub("SKILL_INVALID", "YAML frontmatter 格式无效"))?;
    if contains_tagged_yaml(&yaml) {
        return Err(AppError::skill_hub(
            "SKILL_INVALID",
            "YAML frontmatter 包含不支持的标签类型",
        ));
    }
    let mapping = yaml
        .as_mapping()
        .ok_or_else(|| AppError::skill_hub("SKILL_INVALID", "YAML frontmatter 必须是键值对象"))?;
    let string_value = |key: &str| -> Result<String, AppError> {
        let value = mapping
            .get(YamlValue::String(key.to_string()))
            .and_then(YamlValue::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                AppError::skill_hub(
                    "SKILL_INVALID",
                    format!("YAML frontmatter 的 {key} 必须是非空字符串"),
                )
            })?;
        Ok(value.to_string())
    };
    let name = string_value("name")?;
    let description = string_value("description")?;
    let metadata = serde_json::to_value(yaml).map_err(|_| {
        AppError::skill_hub("SKILL_INVALID", "YAML frontmatter 无法转换为安全 JSON")
    })?;
    Ok(ParsedFrontmatter {
        name,
        description,
        metadata,
    })
}

fn contains_tagged_yaml(value: &YamlValue) -> bool {
    match value {
        YamlValue::Sequence(values) => values.iter().any(contains_tagged_yaml),
        YamlValue::Mapping(values) => values
            .iter()
            .any(|(key, value)| contains_tagged_yaml(key) || contains_tagged_yaml(value)),
        YamlValue::Tagged(_) => true,
        _ => false,
    }
}

fn file_kind(path: &Path) -> String {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md") => "markdown",
        Some("txt" | "text") => "text",
        Some("json") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("sh" | "bash" | "zsh" | "py" | "js" | "ts") => "script",
        Some("html" | "htm") => "html",
        _ => "file",
    }
    .to_string()
}

#[cfg(unix)]
fn is_executable(metadata: &Metadata) -> bool {
    use cap_std::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &Metadata) -> bool {
    false
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
