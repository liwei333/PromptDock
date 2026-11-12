use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[cfg(any(target_os = "macos", windows))]
use std::{collections::BTreeSet, path::PathBuf};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use uuid::Uuid;

use super::security::{
    cap_identity, directory_path_identity, is_cap_link_like, is_link_like, open_root_directory,
    same_cap_identity,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersistenceError {
    Invalid,
    Io,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImmutablePublishFault {
    None,
    #[cfg(test)]
    Write,
    #[cfg(test)]
    Publish,
    #[cfg(test)]
    ReadBack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImmutablePublication {
    pub(crate) bytes: Vec<u8>,
    pub(crate) created: bool,
}

pub(crate) fn open_control_root(control_root: &Path) -> Result<Dir, PersistenceError> {
    let root_metadata = fs::symlink_metadata(control_root).map_err(|_| PersistenceError::Io)?;
    if is_link_like(&root_metadata) || !root_metadata.is_dir() {
        return Err(PersistenceError::Invalid);
    }
    let identity = directory_path_identity(control_root, &root_metadata)
        .map_err(|_| PersistenceError::Invalid)?;
    let root = open_root_directory(control_root).map_err(|error| {
        if error.code() == "SYMLINK_UNSUPPORTED" {
            PersistenceError::Invalid
        } else {
            PersistenceError::Io
        }
    })?;
    let opened = root.dir_metadata().map_err(|_| PersistenceError::Io)?;
    if !opened.is_dir() || cap_identity(&opened) != identity {
        return Err(PersistenceError::Invalid);
    }
    Ok(root)
}

pub(crate) fn open_or_create_dir(
    parent: &Dir,
    name: &str,
    allow_create: bool,
) -> Result<Dir, PersistenceError> {
    #[cfg(windows)]
    super::directory_move::windows_component(std::ffi::OsStr::new(name))
        .map_err(|_| PersistenceError::Invalid)?;

    let before = match parent.symlink_metadata(name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && allow_create => {
            #[cfg(windows)]
            match super::directory_move::create_windows_directory_noreplace(
                parent,
                std::ffi::OsStr::new(name),
            ) {
                Ok(directory) => return Ok(directory),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData
                    ) =>
                {
                    return Err(PersistenceError::Invalid);
                }
                Err(_) => return Err(PersistenceError::Io),
            }
            #[cfg(not(windows))]
            match parent.create_dir(name) {
                Ok(()) => sync_dir(parent)?,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(PersistenceError::Io),
            }
            parent
                .symlink_metadata(name)
                .map_err(|_| PersistenceError::Io)?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(PersistenceError::Invalid);
        }
        Err(_) => return Err(PersistenceError::Io),
    };
    if is_cap_link_like(&before) || !before.is_dir() {
        return Err(PersistenceError::Invalid);
    }
    let directory = parent
        .open_dir_nofollow(name)
        .map_err(|_| PersistenceError::Invalid)?;
    let after = directory.dir_metadata().map_err(|_| PersistenceError::Io)?;
    if is_cap_link_like(&after) || !after.is_dir() || !same_cap_identity(&before, &after) {
        return Err(PersistenceError::Invalid);
    }
    Ok(directory)
}

pub(crate) fn read_immutable_file(
    directory: &Dir,
    file_name: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, PersistenceError> {
    let before = match directory.symlink_metadata(file_name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PersistenceError::Io),
    };
    if is_cap_link_like(&before) || !before.is_file() || before.len() > max_bytes {
        return Err(PersistenceError::Invalid);
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = directory
        .open_with(file_name, &options)
        .map_err(|_| PersistenceError::Invalid)?;
    let after = file.metadata().map_err(|_| PersistenceError::Io)?;
    if is_cap_link_like(&after) || !after.is_file() || !same_cap_identity(&before, &after) {
        return Err(PersistenceError::Invalid);
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| PersistenceError::Io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(PersistenceError::Invalid);
    }
    Ok(Some(bytes))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_immutable_file<F>(
    directory: &Dir,
    target_name: &str,
    temporary_prefix: &str,
    expected_bytes: &[u8],
    max_bytes: u64,
    fault: ImmutablePublishFault,
    before_publish: F,
) -> Result<ImmutablePublication, PersistenceError>
where
    F: FnOnce() -> Result<(), PersistenceError>,
{
    if expected_bytes.len() as u64 > max_bytes {
        return Err(PersistenceError::Invalid);
    }
    #[cfg(windows)]
    {
        super::directory_move::windows_component(std::ffi::OsStr::new(target_name))
            .map_err(|_| PersistenceError::Invalid)?;
        if is_cap_link_like(&directory.dir_metadata().map_err(|_| PersistenceError::Io)?) {
            return Err(PersistenceError::Invalid);
        }
    }
    if let Some(bytes) = read_immutable_file(directory, target_name, max_bytes)? {
        return Ok(ImmutablePublication {
            bytes,
            created: false,
        });
    }

    let temporary_name = format!("{temporary_prefix}{}.tmp", Uuid::new_v4());
    #[cfg(windows)]
    return publish_windows_checkpoint(
        directory,
        target_name,
        &temporary_name,
        expected_bytes,
        max_bytes,
        fault,
        before_publish,
    );

    #[cfg(not(windows))]
    publish_linked_checkpoint(
        directory,
        target_name,
        &temporary_name,
        expected_bytes,
        max_bytes,
        fault,
        before_publish,
    )
}

#[cfg(not(windows))]
fn publish_linked_checkpoint(
    directory: &Dir,
    target_name: &str,
    temporary_name: &str,
    expected_bytes: &[u8],
    max_bytes: u64,
    fault: ImmutablePublishFault,
    before_publish: impl FnOnce() -> Result<(), PersistenceError>,
) -> Result<ImmutablePublication, PersistenceError> {
    #[cfg(not(test))]
    let _ = fault;
    let write_result = (|| {
        #[cfg(test)]
        if fault == ImmutablePublishFault::Write {
            return Err(PersistenceError::Io);
        }
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut temporary = directory
            .open_with(temporary_name, &options)
            .map_err(|_| PersistenceError::Io)?;
        temporary
            .write_all(expected_bytes)
            .map_err(|_| PersistenceError::Io)?;
        temporary.sync_all().map_err(|_| PersistenceError::Io)?;

        if let Some(bytes) = read_immutable_file(directory, target_name, max_bytes)? {
            return Ok(ImmutablePublication {
                bytes,
                created: false,
            });
        }
        before_publish()?;
        #[cfg(test)]
        if fault == ImmutablePublishFault::Publish {
            return Err(PersistenceError::Io);
        }
        if directory
            .hard_link(temporary_name, directory, target_name)
            .is_err()
        {
            sync_dir(directory)?;
            let bytes = read_immutable_file(directory, target_name, max_bytes)?
                .ok_or(PersistenceError::Io)?;
            return Ok(ImmutablePublication {
                bytes,
                created: false,
            });
        }
        sync_dir(directory)?;
        #[cfg(test)]
        if fault == ImmutablePublishFault::ReadBack {
            return Err(PersistenceError::Io);
        }
        let bytes =
            read_immutable_file(directory, target_name, max_bytes)?.ok_or(PersistenceError::Io)?;
        Ok(ImmutablePublication {
            bytes,
            created: true,
        })
    })();
    let cleanup_result = match directory.remove_file(temporary_name) {
        Ok(()) => sync_dir(directory),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PersistenceError::Io),
    };
    match write_result {
        Err(error) => Err(error),
        Ok(publication) => cleanup_result.map(|()| publication),
    }
}

#[cfg(windows)]
fn publish_windows_checkpoint(
    directory: &Dir,
    target_name: &str,
    temporary_name: &str,
    expected_bytes: &[u8],
    max_bytes: u64,
    fault: ImmutablePublishFault,
    before_publish: impl FnOnce() -> Result<(), PersistenceError>,
) -> Result<ImmutablePublication, PersistenceError> {
    use cap_std::fs::OpenOptionsExt;
    use std::{ffi::OsStr, os::windows::io::AsHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_GENERIC_WRITE,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    };

    #[cfg(not(test))]
    let _ = fault;
    #[cfg(test)]
    if fault == ImmutablePublishFault::Write {
        return Err(PersistenceError::Io);
    }
    super::directory_move::windows_component(OsStr::new(temporary_name))
        .map_err(|_| PersistenceError::Invalid)?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .access_mode(DELETE | FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH)
        .follow(FollowSymlinks::No);
    let mut temporary = directory
        .open_with(temporary_name, &options)
        .map_err(|_| PersistenceError::Io)?;
    let attempt = (|| {
        let metadata = temporary.metadata().map_err(|_| PersistenceError::Io)?;
        if !metadata.is_file() || is_cap_link_like(&metadata) {
            return Err(PersistenceError::Invalid);
        }
        temporary
            .write_all(expected_bytes)
            .map_err(|_| PersistenceError::Io)?;
        temporary.sync_all().map_err(|_| PersistenceError::Io)?;
        if read_immutable_file(directory, target_name, max_bytes)?.is_some() {
            return Ok(false);
        }
        before_publish()?;
        #[cfg(test)]
        if fault == ImmutablePublishFault::Publish {
            return Err(PersistenceError::Io);
        }
        if is_cap_link_like(&directory.dir_metadata().map_err(|_| PersistenceError::Io)?) {
            return Err(PersistenceError::Invalid);
        }
        match super::directory_move::rename_windows_handle_noreplace(
            temporary.as_handle(),
            directory,
            OsStr::new(target_name),
        ) {
            Ok(()) => Ok(true),
            Err(_) if read_immutable_file(directory, target_name, max_bytes)?.is_some() => {
                Ok(false)
            }
            Err(_) => Err(PersistenceError::Io),
        }
    })();

    if attempt != Ok(true) {
        let cleanup = mark_windows_delete(temporary.as_handle(), false);
        // Preserve the primary failure while releasing only our temporary file.
        attempt?;
        cleanup?;
    }
    let created = attempt?;
    #[cfg(test)]
    if created && fault == ImmutablePublishFault::ReadBack {
        return Err(PersistenceError::Io);
    }
    // A successful rename leaves the source handle open through read-back.
    // It denies concurrent write/delete access to the published object.
    if created {
        let source = temporary.metadata().map_err(|_| PersistenceError::Io)?;
        let destination = directory
            .symlink_metadata(target_name)
            .map_err(|_| PersistenceError::Io)?;
        if !same_cap_identity(&source, &destination) {
            return Err(PersistenceError::Invalid);
        }
    }
    let bytes =
        read_immutable_file(directory, target_name, max_bytes)?.ok_or(PersistenceError::Io)?;
    Ok(ImmutablePublication { bytes, created })
}

#[cfg(windows)]
pub(super) fn mark_windows_delete(
    handle: std::os::windows::io::BorrowedHandle<'_>,
    readonly: bool,
) -> Result<(), PersistenceError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FileDispositionInfo,
        FileDispositionInfoEx, SetFileInformationByHandle,
    };

    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    let extended = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let (class, data, length) = if readonly {
        (
            FileDispositionInfoEx,
            (&extended as *const FILE_DISPOSITION_INFO_EX).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO_EX>(),
        )
    } else {
        (
            FileDispositionInfo,
            (&info as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>(),
        )
    };
    // SAFETY: The live handle has DELETE access and the buffer matches the information class.
    let ok =
        unsafe { SetFileInformationByHandle(handle.as_raw_handle(), class, data, length as u32) };
    if ok == 0 {
        return Err(PersistenceError::Io);
    }
    Ok(())
}

pub(crate) fn directory_entry_names(
    directory: &Dir,
    limit: usize,
) -> Result<Vec<std::ffi::OsString>, PersistenceError> {
    #[cfg(windows)]
    return super::directory_move::directory_names(directory, limit).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidData {
            PersistenceError::Invalid
        } else {
            PersistenceError::Io
        }
    });
    #[cfg(not(windows))]
    {
        let entries = directory.entries().map_err(|_| PersistenceError::Io)?;
        let mut names = Vec::new();
        for entry in entries {
            if names.len() == limit {
                return Err(PersistenceError::Invalid);
            }
            names.push(entry.map_err(|_| PersistenceError::Io)?.file_name());
        }
        Ok(names)
    }
}

pub(crate) fn sync_dir(directory: &Dir) -> Result<(), PersistenceError> {
    directory
        .try_clone()
        .map_err(|_| PersistenceError::Io)?
        .into_std_file()
        .sync_all()
        .map_err(|_| PersistenceError::Io)
}

#[cfg(target_os = "macos")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    changed: (i64, i64),
}

#[cfg(target_os = "macos")]
impl From<cap_std::fs::Metadata> for FileStamp {
    fn from(value: cap_std::fs::Metadata) -> Self {
        use cap_std::fs::MetadataExt as UnixMetadataExt;
        Self {
            device: UnixMetadataExt::dev(&value),
            inode: UnixMetadataExt::ino(&value),
            mode: value.mode(),
            size: value.len(),
            changed: (value.ctime(), value.ctime_nsec()),
        }
    }
}

#[cfg(windows)]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FileStamp {
    identity: String,
    attributes: u32,
    size: u64,
    changed: i64,
}

#[cfg(any(target_os = "macos", windows))]
impl FileStamp {
    #[cfg(target_os = "macos")]
    pub(crate) fn read(
        directory: &Dir,
        name: Option<&std::ffi::OsStr>,
    ) -> Result<Self, PersistenceError> {
        let metadata = match name {
            Some(name) => directory.symlink_metadata(name),
            None => directory.dir_metadata(),
        }
        .map_err(|_| PersistenceError::Invalid)?;
        Ok(metadata.into())
    }

    #[cfg(windows)]
    pub(crate) fn read(
        directory: &Dir,
        name: Option<&std::ffi::OsStr>,
    ) -> Result<Self, PersistenceError> {
        use cap_std::fs::OpenOptionsExt;
        use std::os::windows::io::{AsRawHandle, RawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandleEx,
        };

        fn stamp(
            handle: RawHandle,
            metadata: cap_std::fs::Metadata,
        ) -> Result<FileStamp, PersistenceError> {
            if is_cap_link_like(&metadata) {
                return Err(PersistenceError::Invalid);
            }
            let mut info = FILE_BASIC_INFO::default();
            // SAFETY: The live handle and writable FILE_BASIC_INFO match the information class.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle,
                    FileBasicInfo,
                    (&mut info as *mut FILE_BASIC_INFO).cast(),
                    std::mem::size_of::<FILE_BASIC_INFO>() as u32,
                )
            };
            if ok == 0 {
                return Err(PersistenceError::Io);
            }
            Ok(FileStamp {
                identity: cap_identity(&metadata),
                attributes: info.FileAttributes,
                size: metadata.len(),
                changed: info.ChangeTime,
            })
        }

        if let Some(name) = name {
            let mut options = OpenOptions::new();
            options
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .follow(FollowSymlinks::No);
            let file = directory
                .open_with(name, &options)
                .map_err(|_| PersistenceError::Invalid)?;
            stamp(
                file.as_raw_handle(),
                file.metadata().map_err(|_| PersistenceError::Io)?,
            )
        } else {
            stamp(
                directory.as_raw_handle(),
                directory.dir_metadata().map_err(|_| PersistenceError::Io)?,
            )
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone)]
pub(crate) struct TreeStamps {
    paths: BTreeSet<PathBuf>,
    tree: Vec<FileStamp>,
}

#[cfg(any(target_os = "macos", windows))]
impl TreeStamps {
    pub(crate) fn capture<'a>(
        root: &Dir,
        files: impl Iterator<Item = &'a str>,
    ) -> Result<Self, PersistenceError> {
        let mut paths = BTreeSet::new();
        for file in files {
            let path = super::security::validate_relative_path(file)
                .map_err(|_| PersistenceError::Invalid)?;
            paths.extend(path.ancestors().map(Path::to_path_buf));
        }
        let tree = Self::tree(root, &paths)?;
        Ok(Self { paths, tree })
    }

    pub(crate) fn recheck(&self, root: &Dir) -> Result<(), PersistenceError> {
        if Self::tree(root, &self.paths)? != self.tree {
            return Err(PersistenceError::Invalid);
        }
        Ok(())
    }

    fn tree(
        candidate: &Dir,
        paths: &BTreeSet<PathBuf>,
    ) -> Result<Vec<FileStamp>, PersistenceError> {
        paths
            .iter()
            .map(|path| {
                let Some(name) = path.file_name() else {
                    return FileStamp::read(candidate, None);
                };
                let mut directories = Vec::new();
                let mut parent = candidate;
                for component in path.parent().ok_or(PersistenceError::Invalid)?.components() {
                    let name = component
                        .as_os_str()
                        .to_str()
                        .ok_or(PersistenceError::Invalid)?;
                    let child = open_or_create_dir(parent, name, false)
                        .map_err(|_| PersistenceError::Invalid)?;
                    directories.push(child);
                    parent = directories.last().ok_or(PersistenceError::Invalid)?;
                }
                FileStamp::read(parent, Some(name))
            })
            .collect()
    }
}
