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
    let before = match parent.symlink_metadata(name) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && allow_create => {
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
    #[cfg(not(test))]
    let _ = fault;
    if let Some(bytes) = read_immutable_file(directory, target_name, max_bytes)? {
        return Ok(ImmutablePublication {
            bytes,
            created: false,
        });
    }

    let temporary_name = format!("{temporary_prefix}{}.tmp", Uuid::new_v4());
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
            .open_with(&temporary_name, &options)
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
            .hard_link(&temporary_name, directory, target_name)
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
    let cleanup_result = match directory.remove_file(&temporary_name) {
        Ok(()) => sync_dir(directory),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(PersistenceError::Io),
    };
    match write_result {
        Err(error) => Err(error),
        Ok(publication) => cleanup_result.map(|()| publication),
    }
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
