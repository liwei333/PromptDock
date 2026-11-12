use std::{
    ffi::OsString,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, Metadata, MetadataExt, OpenOptions, OpenOptionsExt};
use sha2::{Digest, Sha256};

use crate::{
    domain::errors::AppError,
    skill_hub::{domain::CrossVolumeRelocation, import_persistence::FileStamp},
};

use super::{io, stale};

struct Directory {
    handle: Dir,
    before: FileStamp,
    path: PathBuf,
    names: std::vec::IntoIter<OsString>,
}

impl Directory {
    fn open(handle: Dir, path: PathBuf, metadata: Metadata) -> Result<Self, AppError> {
        let before = FileStamp::from(metadata);
        if FileStamp::from(handle.dir_metadata().map_err(|_| stale())?) != before {
            return Err(stale());
        }
        let mut names = handle
            .entries()
            .map_err(|_| io())?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|_| io())?;
        names.sort_unstable();
        Ok(Self {
            handle,
            before,
            path,
            names: names.into_iter(),
        })
    }
}

struct Inventory {
    file_count: u64,
    directory_count: u64,
    total_bytes: u64,
    metadata: [u8; 32],
}

pub(super) fn capture(root: &Dir) -> Result<CrossVolumeRelocation, AppError> {
    capture_checked(root, || {})
}

fn capture_checked(
    root: &Dir,
    after_content: impl FnOnce(),
) -> Result<CrossVolumeRelocation, AppError> {
    let mut content = Sha256::new_with_prefix(b"promptdock-relocation-content-v1");
    let inventory = walk(root, |parent, path, metadata| {
        record_path(&mut content, path, metadata);
        if metadata.is_file() {
            content.update(metadata.len().to_le_bytes());
            let name = Path::new(path.file_name().ok_or_else(stale)?);
            content.update(hash_file(parent, name, metadata.clone())?);
        }
        Ok(())
    })?;
    after_content();
    // A completed file can still change while a later file is being read.
    // Re-read the whole namespace and its metadata before returning the plan.
    if walk(root, |_, _, _| Ok(()))?.metadata != inventory.metadata {
        return Err(stale());
    }
    let content_sha256 = content.finalize();
    let source = Sha256::new_with_prefix(b"promptdock-relocation-source-v1")
        .chain_update(inventory.metadata)
        .chain_update(content_sha256);
    Ok(CrossVolumeRelocation {
        file_count: inventory.file_count,
        directory_count: inventory.directory_count,
        total_bytes: inventory.total_bytes,
        content_sha256: format!("{content_sha256:x}"),
        source_sha256: format!("{:x}", source.finalize()),
    })
}

fn walk(
    root: &Dir,
    mut inspect: impl FnMut(&Dir, &Path, &Metadata) -> Result<(), AppError>,
) -> Result<Inventory, AppError> {
    let metadata = root.dir_metadata().map_err(|_| io())?;
    let device = metadata.dev();
    let mut source = Sha256::new_with_prefix(b"promptdock-relocation-metadata-v1");
    record_metadata(&mut source, Path::new(""), &metadata);
    inspect(root, Path::new(""), &metadata)?;
    let mut directories = vec![Directory::open(
        root.try_clone().map_err(|_| io())?,
        PathBuf::new(),
        metadata,
    )?];
    let (mut file_count, mut directory_count, mut total_bytes) = (0_u64, 0_u64, 0_u64);

    // Keep only the ancestor chain open and enumerate children in a stable order.
    while let Some(current) = directories.last_mut() {
        let Some(name) = current.names.next() else {
            if FileStamp::from(current.handle.dir_metadata().map_err(|_| stale())?)
                != current.before
            {
                return Err(stale());
            }
            directories.pop();
            continue;
        };
        let metadata = current
            .handle
            .symlink_metadata(&name)
            .map_err(|_| stale())?;
        if metadata.dev() != device || (!metadata.is_dir() && !metadata.is_file()) {
            return Err(unsupported());
        }
        let path = current.path.join(&name);
        record_metadata(&mut source, &path, &metadata);
        inspect(&current.handle, &path, &metadata)?;
        if metadata.is_dir() {
            let child = current
                .handle
                .open_dir_nofollow(&name)
                .map_err(|_| stale())?;
            directory_count = directory_count.checked_add(1).ok_or_else(io)?;
            directories.push(Directory::open(child, path, metadata)?);
        } else {
            file_count = file_count.checked_add(1).ok_or_else(io)?;
            total_bytes = total_bytes.checked_add(metadata.len()).ok_or_else(io)?;
        }
    }

    Ok(Inventory {
        file_count,
        directory_count,
        total_bytes,
        metadata: source.finalize().into(),
    })
}

fn record_path(hash: &mut Sha256, path: &Path, metadata: &Metadata) {
    let name = path.as_os_str().as_bytes();
    hash.update((name.len() as u64).to_le_bytes());
    hash.update(name);
    hash.update([u8::from(metadata.is_dir())]);
    hash.update((metadata.mode() & 0o7777).to_le_bytes());
}

fn record_metadata(hash: &mut Sha256, path: &Path, metadata: &Metadata) {
    record_path(hash, path, metadata);
    hash.update(metadata.dev().to_le_bytes());
    hash.update(metadata.ino().to_le_bytes());
    hash.update(metadata.len().to_le_bytes());
    hash.update(metadata.ctime().to_le_bytes());
    hash.update(metadata.ctime_nsec().to_le_bytes());
}

fn hash_file(parent: &Dir, name: &Path, metadata: Metadata) -> Result<[u8; 32], AppError> {
    let mut options = OpenOptions::new();
    // A racing replacement with a FIFO must never block the preview worker.
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    let mut file = parent.open_with(name, &options).map_err(|_| stale())?;
    let expected_size = metadata.len();
    let before = FileStamp::from(metadata);
    if FileStamp::from(file.metadata().map_err(|_| stale())?) != before {
        return Err(stale());
    }
    let mut hash = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let length = file.read(&mut buffer).map_err(|_| io())?;
        if length == 0 {
            break;
        }
        size = size.checked_add(length as u64).ok_or_else(stale)?;
        if size > expected_size {
            return Err(stale());
        }
        hash.update(&buffer[..length]);
    }
    if size != expected_size
        || FileStamp::from(file.metadata().map_err(|_| stale())?) != before
        || FileStamp::from(parent.symlink_metadata(name).map_err(|_| stale())?) != before
    {
        return Err(stale());
    }
    Ok(hash.finalize().into())
}

fn unsupported() -> AppError {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_UNSUPPORTED_ENTRY",
        "跨卷中央库包含符号链接、挂载点或特殊文件，请先检查目录",
    )
}

#[cfg(test)]
#[test]
fn capture_rejects_a_file_edited_after_its_content_was_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority()).unwrap();
    root.write("SKILL.md", b"original").unwrap();
    let result = capture_checked(&root, || {
        root.write("SKILL.md", b"longer replacement").unwrap();
    });
    assert_eq!(result.unwrap_err().code(), "BASE_STALE");
}
