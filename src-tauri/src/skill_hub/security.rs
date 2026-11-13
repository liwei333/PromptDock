use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use cap_fs_ext::MetadataExt;
#[cfg(not(windows))]
use cap_std::ambient_authority;
use cap_std::fs::Dir;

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
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    false
}

pub(super) fn is_cap_link_like(metadata: &cap_std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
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
    validate_directory_root(display_path, "中央库目录")
}

pub(super) fn validate_directory_root(
    display_path: String,
    context: &'static str,
) -> Result<ValidatedRoot, AppError> {
    let path = PathBuf::from(&display_path);
    if display_path.trim().is_empty() || !path.is_absolute() {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "请选择有效的绝对目录路径",
        ));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|error| safe_io_error(&error, context))?;
    if is_link_like(&metadata) {
        return Err(AppError::skill_hub(
            "SYMLINK_UNSUPPORTED",
            format!("{context}不能是符号链接"),
        ));
    }
    if !metadata.is_dir() {
        return Err(AppError::skill_hub("ROOT_UNVERIFIED", "所选路径不是目录"));
    }
    let identity = directory_path_identity(&path, &metadata)?;
    let canonical_path = path
        .canonicalize()
        .map_err(|error| safe_io_error(&error, context))?;
    let directory = open_verified_root(&canonical_path, &identity).map_err(|error| {
        AppError::skill_hub(
            error.code(),
            format!("无法确认{context}的目录身份，请重新选择"),
        )
    })?;
    let mut entries = directory
        .entries()
        .map_err(|error| safe_io_error(&error, context))?;
    if let Some(entry) = entries.next() {
        entry.map_err(|error| safe_io_error(&error, context))?;
    }
    Ok(ValidatedRoot {
        display_path,
        canonical_path,
        identity,
    })
}

#[cfg(not(windows))]
pub(super) fn directory_path_identity(
    _path: &Path,
    metadata: &fs::Metadata,
) -> Result<String, AppError> {
    Ok(format!("handle:{}:{}", metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
pub(super) fn directory_path_identity(
    path: &Path,
    _metadata: &fs::Metadata,
) -> Result<String, AppError> {
    let directory = open_root_directory(path)?;
    let metadata = directory
        .dir_metadata()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    Ok(cap_identity(&metadata))
}

pub(super) fn valid_handle_identity(identity: &str) -> bool {
    let mut parts = identity.split(':');
    parts.next() == Some("handle")
        && (0..2).all(|_| {
            parts.next().is_some_and(|part| {
                part.parse::<u64>()
                    .is_ok_and(|number| number.to_string() == part)
            })
        })
        && parts.next().is_none()
}

pub fn cap_identity(metadata: &cap_std::fs::Metadata) -> String {
    format!("handle:{}:{}", metadata.dev(), metadata.ino())
}

pub fn verify_stored_root(path: &Path, expected_identity: &str) -> Result<PathBuf, AppError> {
    verify_stored_root_with_type_error(path, expected_identity, "ENTRY_MISSING")
}

pub(super) fn verify_publish_library_root(
    path: &Path,
    expected_identity: &str,
) -> Result<PathBuf, AppError> {
    verify_stored_root_with_type_error(path, expected_identity, "ROOT_UNVERIFIED")
}

fn verify_stored_root_with_type_error(
    path: &Path,
    expected_identity: &str,
    wrong_type_code: &'static str,
) -> Result<PathBuf, AppError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if is_link_like(&metadata) {
        return Err(AppError::skill_hub(
            "SYMLINK_UNSUPPORTED",
            "中央库根目录不能是符号链接",
        ));
    }
    if !metadata.is_dir() {
        return Err(AppError::skill_hub(wrong_type_code, "中央库目录已丢失"));
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if directory_path_identity(path, &metadata)? != expected_identity {
        return Err(AppError::skill_hub(
            "ROOT_UNVERIFIED",
            "中央库目录身份已变化，请重新选择",
        ));
    }
    Ok(canonical)
}

pub fn open_verified_root(path: &Path, expected_identity: &str) -> Result<Dir, AppError> {
    let directory = open_root_directory(path)?;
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

#[cfg(not(windows))]
pub(super) fn open_root_directory(path: &Path) -> Result<Dir, AppError> {
    Dir::open_ambient_dir(path, ambient_authority())
        .map_err(|error| safe_io_error(&error, "中央库目录"))
}

#[cfg(windows)]
pub(super) fn open_root_directory(path: &Path) -> Result<Dir, AppError> {
    use std::os::windows::fs::{MetadataExt as WindowsMetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    let metadata = file
        .metadata()
        .map_err(|error| safe_io_error(&error, "中央库目录"))?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(AppError::skill_hub(
            "SYMLINK_UNSUPPORTED",
            "中央库根目录不能是重解析点",
        ));
    }
    if !metadata.is_dir() {
        return Err(AppError::skill_hub("ROOT_UNVERIFIED", "所选路径不是目录"));
    }
    Ok(Dir::from_std_file(file))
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
