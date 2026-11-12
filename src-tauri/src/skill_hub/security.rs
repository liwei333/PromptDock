use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use cap_fs_ext::MetadataExt;
use cap_std::{ambient_authority, fs::Dir};

use crate::domain::errors::AppError;

pub const DEFAULT_MAX_PREVIEW_BYTES: u64 = 1024 * 1024;
pub const DEFAULT_MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const DEFAULT_MAX_FILES: usize = 5_000;
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ValidatedRoot {
    pub display_path: String,
    pub canonical_path: PathBuf,
    pub identity: String,
}

pub fn is_link_like(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        return metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(windows))]
    false
}

fn io_code(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::NotFound => "ENTRY_MISSING",
        std::io::ErrorKind::PermissionDenied => "PERMISSION_DENIED",
        _ => "ROOT_UNVERIFIED",
    }
}

pub fn safe_io_error(error: &std::io::Error, context: &'static str) -> AppError {
    let code = io_code(error);
    let message = match code {
        "ENTRY_MISSING" => format!("{context}不存在或已移动"),
        "PERMISSION_DENIED" => format!("没有权限读取{context}"),
        _ => format!("无法验证{context}"),
    };
    AppError::skill_hub(code, message)
}

pub fn validate_library_root(display_path: String) -> Result<ValidatedRoot, AppError> {
    let path = PathBuf::from(&display_path);
    if display_path.trim().is_empty() || !path.is_absolute() {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "请选择有效的绝对目录路径",
        ));
    }
    let metadata =
        fs::symlink_metadata(&path).map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if is_link_like(&metadata) {
        return Err(AppError::skill_hub(
            "SYMLINK_UNSUPPORTED",
            "中央库根目录不能是符号链接",
        ));
    }
    if !metadata.is_dir() {
        return Err(AppError::skill_hub("ROOT_UNVERIFIED", "所选路径不是目录"));
    }
    let canonical_path = path
        .canonicalize()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    let directory = Dir::open_ambient_dir(&canonical_path, ambient_authority())
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    let opened_metadata = directory
        .dir_metadata()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if !opened_metadata.is_dir() || cap_identity(&opened_metadata) != file_identity(&metadata) {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "中央库目录身份在验证期间发生变化",
        ));
    }
    let mut entries = directory
        .entries()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if let Some(entry) = entries.next() {
        entry.map_err(|error| safe_io_error(&error, "中央库目录"))?;
    }
    let identity = cap_identity(&opened_metadata);
    Ok(ValidatedRoot {
        display_path,
        canonical_path,
        identity,
    })
}

pub(super) fn file_identity(metadata: &fs::Metadata) -> String {
    format!("handle:{}:{}", metadata.dev(), metadata.ino())
}

pub fn cap_identity(metadata: &cap_std::fs::Metadata) -> String {
    format!("handle:{}:{}", metadata.dev(), metadata.ino())
}

pub fn verify_stored_root(path: &Path, expected_identity: &str) -> Result<PathBuf, AppError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if is_link_like(&metadata) {
        return Err(AppError::skill_hub(
            "SYMLINK_UNSUPPORTED",
            "中央库根目录不能是符号链接",
        ));
    }
    if !metadata.is_dir() {
        return Err(AppError::skill_hub("ENTRY_MISSING", "中央库目录已丢失"));
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if file_identity(&metadata) != expected_identity {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "中央库目录身份已变化，请重新选择",
        ));
    }
    Ok(canonical)
}

pub fn open_verified_root(path: &Path, expected_identity: &str) -> Result<Dir, AppError> {
    let directory = Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    let metadata = directory
        .dir_metadata()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if !metadata.is_dir() || cap_identity(&metadata) != expected_identity {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "中央库目录身份已变化，请重新选择",
        ));
    }
    Ok(directory)
}

pub fn same_cap_identity(before: &cap_std::fs::Metadata, after: &cap_std::fs::Metadata) -> bool {
    before.dev() == after.dev() && before.ino() == after.ino()
}

pub fn classify_cap_symlink(directory: &Dir, name: &Path) -> AppError {
    classify_cap_symlink_at(directory, name, Path::new(""))
}

pub fn classify_cap_symlink_at(directory: &Dir, name: &Path, library_parent: &Path) -> AppError {
    let target = match directory.read_link_contents(name) {
        Ok(target) => target,
        Err(_) => {
            return AppError::skill_hub("SYMLINK_UNSUPPORTED", "无法安全解析符号链接");
        }
    };
    if target.is_absolute() || relative_target_escapes(library_parent, &target) {
        return AppError::skill_hub("PATH_ESCAPE", "符号链接指向中央库之外");
    }
    match directory.metadata(name) {
        Ok(_) => AppError::skill_hub("SYMLINK_UNSUPPORTED", "不支持读取符号链接"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            AppError::skill_hub("ENTRY_MISSING", "符号链接目标不存在")
        }
        Err(_) => AppError::skill_hub("SYMLINK_UNSUPPORTED", "无法安全解析符号链接"),
    }
}

fn relative_target_escapes(library_parent: &Path, target: &Path) -> bool {
    let mut depth = library_parent
        .components()
        .filter(|component| matches!(component, Component::Normal(_)))
        .count();
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir if depth > 0 => depth -= 1,
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return true,
        }
    }
    false
}

pub fn validate_relative_path(relative: &str) -> Result<PathBuf, AppError> {
    let path = PathBuf::from(relative);
    if relative.trim().is_empty() || relative.contains('\\') || path.is_absolute() {
        return Err(AppError::skill_hub("PATH_ESCAPE", "文件路径不在 Skill 内"));
    }
    for component in path.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(AppError::skill_hub("PATH_ESCAPE", "文件路径不在 Skill 内"));
        }
    }
    Ok(path)
}
