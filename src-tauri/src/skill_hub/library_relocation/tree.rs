use std::{
    ffi::OsString,
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{
    Dir, DirBuilder, DirBuilderExt, File, Metadata, MetadataExt, OpenOptions, OpenOptionsExt,
};
use rustix::fs as unix;
use sha2::{Digest, Sha256};

use crate::{
    domain::errors::AppError,
    skill_hub::{domain::CrossVolumeRelocation, import_persistence::FileStamp},
};

use super::{io, stale, sync_dir};

const ACL_TYPE_EXTENDED: libc::c_int = 0x100;

unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, acl_type: libc::c_int) -> *mut libc::c_void;
    fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
}

enum Visit<'a> {
    Enter(&'a Dir),
    File(&'a Dir, &'a Path, &'a Metadata),
    Leave(&'a Dir),
}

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
    root: FileStamp,
}

pub(super) fn capture(root: &Dir) -> Result<CrossVolumeRelocation, AppError> {
    Ok(verify(root)?.summary)
}

pub(super) struct VerifiedTree {
    pub(super) summary: CrossVolumeRelocation,
    inventory: Inventory,
    root_attributes: [u8; 32],
}

impl VerifiedTree {
    pub(super) fn recheck(&self, root: &Dir, renamed: bool) -> Result<(), AppError> {
        let current = walk(root, |path, visit| {
            if renamed
                && path.as_os_str().is_empty()
                && let Visit::Enter(directory) = visit
                && attributes_digest(directory, false)? != self.root_attributes
            {
                return Err(stale());
            }
            Ok(())
        })?;
        if current.metadata != self.inventory.metadata
            || (!renamed && current.root != self.inventory.root)
        {
            return Err(stale());
        }
        Ok(())
    }
}

pub(super) fn verify(root: &Dir) -> Result<VerifiedTree, AppError> {
    verify_checked(root, || {})
}

fn verify_checked(root: &Dir, after_content: impl FnOnce()) -> Result<VerifiedTree, AppError> {
    let mut content = Sha256::new_with_prefix(b"promptdock-relocation-content-v2");
    let mut root_attributes = [0_u8; 32];
    let inventory = walk(root, |path, visit| {
        match visit {
            Visit::Enter(directory) => {
                let attributes = attributes_digest(directory, false)?;
                if path.as_os_str().is_empty() {
                    root_attributes = attributes;
                }
                content.update(attributes);
            }
            Visit::File(parent, name, metadata) => {
                let mut file = open_file(parent, name, metadata)?;
                content.update(attributes_digest(&file, true)?);
                content.update(metadata.len().to_le_bytes());
                content.update(read_file(&mut file, parent, name, metadata, |_| Ok(()))?);
            }
            Visit::Leave(_) => return Ok(()),
        }
        record_name(&mut content, path);
        Ok(())
    })?;
    after_content();
    // A completed file can still change while a later file is being read.
    // Re-read the whole namespace and its metadata before returning the plan.
    let final_inventory = walk(root, |_, _| Ok(()))?;
    if final_inventory.metadata != inventory.metadata || final_inventory.root != inventory.root {
        return Err(stale());
    }
    let content_sha256 = content.finalize();
    let source = Sha256::new_with_prefix(b"promptdock-relocation-source-v1")
        .chain_update(inventory.metadata)
        .chain_update(content_sha256);
    let summary = CrossVolumeRelocation {
        file_count: inventory.file_count,
        directory_count: inventory.directory_count,
        total_bytes: inventory.total_bytes,
        content_sha256: format!("{content_sha256:x}"),
        source_sha256: format!("{:x}", source.finalize()),
    };
    Ok(VerifiedTree {
        summary,
        inventory,
        root_attributes,
    })
}

pub(super) fn copy_verified(
    source: &Dir,
    candidate: &Dir,
    frozen: &CrossVolumeRelocation,
) -> Result<CrossVolumeRelocation, AppError> {
    if capture(source)? != *frozen {
        return Err(stale());
    }
    let mut destinations = Vec::new();
    walk(source, |path, visit| {
        let parent = destinations.last();
        match visit {
            Visit::Enter(_) => {
                let next = if let Some(parent) = parent {
                    create_private_child(parent, path.file_name().ok_or_else(stale)?)?
                } else {
                    candidate.try_clone().map_err(|_| io())?
                };
                destinations.push(next);
            }
            Visit::File(source_parent, name, metadata) => {
                let destination_parent = parent.ok_or_else(stale)?;
                let mut input = open_file(source_parent, name, metadata)?;
                let mut options = OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .follow(FollowSymlinks::No);
                let mut output = destination_parent
                    .open_with(name, &options)
                    .map_err(|_| io())?;
                read_file(&mut input, source_parent, name, metadata, |bytes| {
                    output.write_all(bytes).map_err(|_| io())
                })?;
                copy_attributes(&input, &output)?;
                output.sync_all().map_err(|_| io())?;
            }
            Visit::Leave(source_directory) => {
                let destination_directory = destinations.pop().ok_or_else(stale)?;
                copy_attributes(source_directory, &destination_directory)?;
                sync_dir(&destination_directory).map_err(|_| io())?;
            }
        }
        Ok(())
    })?;
    let copied = capture(candidate)?;
    if copied.content_sha256 != frozen.content_sha256 || capture(source)? != *frozen {
        return Err(stale());
    }
    Ok(copied)
}

pub(super) fn create_private_child(parent: &Dir, name: &std::ffi::OsStr) -> Result<Dir, AppError> {
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    parent.create_dir_with(name, &builder).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            super::conflict()
        } else {
            io()
        }
    })?;
    let child = parent.open_dir_nofollow(name).map_err(|_| stale())?;
    let metadata = child.dir_metadata().map_err(|_| stale())?;
    if metadata.mode() & 0o7777 != 0o700
        || FileStamp::from(metadata)
            != FileStamp::from(parent.symlink_metadata(name).map_err(|_| stale())?)
    {
        return Err(stale());
    }
    Ok(child)
}

fn walk(
    root: &Dir,
    mut inspect: impl FnMut(&Path, Visit<'_>) -> Result<(), AppError>,
) -> Result<Inventory, AppError> {
    let metadata = root.dir_metadata().map_err(|_| io())?;
    let device = metadata.dev();
    let mut source = Sha256::new_with_prefix(b"promptdock-relocation-metadata-v1");
    // A same-parent publish changes the root ctime. Its identity and portable
    // attributes are still checked, as are the stamps of all descendants.
    source.update(metadata.dev().to_le_bytes());
    source.update(metadata.ino().to_le_bytes());
    record_stat(&mut source, &unix::fstat(root).map_err(|_| io())?);
    let root_stamp = FileStamp::from(metadata.clone());
    let mut directories = vec![Directory::open(
        root.try_clone().map_err(|_| io())?,
        PathBuf::new(),
        metadata,
    )?];
    inspect(Path::new(""), Visit::Enter(root))?;
    let (mut file_count, mut directory_count, mut total_bytes) = (0_u64, 0_u64, 0_u64);

    // Keep only the ancestor chain open and enumerate children in a stable order.
    while let Some(current) = directories.last_mut() {
        let Some(name) = current.names.next() else {
            inspect(&current.path, Visit::Leave(&current.handle))?;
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
        if metadata.is_dir() {
            let child = current
                .handle
                .open_dir_nofollow(&name)
                .map_err(|_| stale())?;
            directory_count = directory_count.checked_add(1).ok_or_else(io)?;
            let child = Directory::open(child, path, metadata)?;
            inspect(&child.path, Visit::Enter(&child.handle))?;
            directories.push(child);
        } else {
            inspect(
                &path,
                Visit::File(&current.handle, Path::new(&name), &metadata),
            )?;
            file_count = file_count.checked_add(1).ok_or_else(io)?;
            total_bytes = total_bytes.checked_add(metadata.len()).ok_or_else(io)?;
        }
    }

    Ok(Inventory {
        file_count,
        directory_count,
        total_bytes,
        metadata: source.finalize().into(),
        root: root_stamp,
    })
}

fn record_path(hash: &mut Sha256, path: &Path, metadata: &Metadata) {
    record_name(hash, path);
    hash.update([u8::from(metadata.is_dir())]);
    hash.update((metadata.mode() & 0o7777).to_le_bytes());
}

fn record_name(hash: &mut Sha256, path: &Path) {
    let name = path.as_os_str().as_bytes();
    hash.update((name.len() as u64).to_le_bytes());
    hash.update(name);
}

fn record_metadata(hash: &mut Sha256, path: &Path, metadata: &Metadata) {
    record_path(hash, path, metadata);
    hash.update(metadata.dev().to_le_bytes());
    hash.update(metadata.ino().to_le_bytes());
    hash.update(metadata.len().to_le_bytes());
    hash.update(metadata.ctime().to_le_bytes());
    hash.update(metadata.ctime_nsec().to_le_bytes());
}

fn open_file(parent: &Dir, name: &Path, metadata: &Metadata) -> Result<File, AppError> {
    let mut options = OpenOptions::new();
    // A racing replacement with a FIFO must never block the preview worker.
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    let file = parent.open_with(name, &options).map_err(|_| stale())?;
    if FileStamp::from(file.metadata().map_err(|_| stale())?) != FileStamp::from(metadata.clone()) {
        return Err(stale());
    }
    Ok(file)
}

fn read_file(
    file: &mut File,
    parent: &Dir,
    name: &Path,
    metadata: &Metadata,
    mut write: impl FnMut(&[u8]) -> Result<(), AppError>,
) -> Result<[u8; 32], AppError> {
    let expected_size = metadata.len();
    let before = FileStamp::from(metadata.clone());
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
        write(&buffer[..length])?;
    }
    if size != expected_size
        || FileStamp::from(file.metadata().map_err(|_| stale())?) != before
        || FileStamp::from(parent.symlink_metadata(name).map_err(|_| stale())?) != before
    {
        return Err(stale());
    }
    Ok(hash.finalize().into())
}

fn copy_attributes(source: &impl AsFd, target: &impl AsFd) -> Result<(), AppError> {
    // Both descriptors refer to opened entries and the target was created exclusively.
    let result = unsafe {
        libc::fcopyfile(
            source.as_fd().as_raw_fd(),
            target.as_fd().as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    };
    if result != 0 {
        return Err(io());
    }
    Ok(())
}

fn attributes_digest(entry: &impl AsFd, file: bool) -> Result<[u8; 32], AppError> {
    let stat = unix::fstat(entry).map_err(|_| io())?;
    // Hard links need a destination link graph and ACLs need an exact round-trip check.
    // Reject them until those semantics can be verified on the destination volume.
    if (file && stat.st_nlink != 1) || has_acl(entry)? || stat.st_flags != 0 {
        return Err(unsupported());
    }
    let mut hash = Sha256::new();
    hash.update([u8::from(file)]);
    record_stat(&mut hash, &stat);
    let length = unix::flistxattr(entry, &mut [] as &mut [u8]).map_err(|_| io())?;
    let mut names = vec![0_u8; length];
    if length > 0 && unix::flistxattr(entry, &mut names[..]).map_err(|_| stale())? != length {
        return Err(stale());
    }
    let mut names: Vec<_> = names
        .split(|&byte| byte == 0)
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    hash.update((names.len() as u64).to_le_bytes());
    for name in names {
        let name = std::ffi::OsStr::from_bytes(name);
        record_name(&mut hash, Path::new(name));
        let length = unix::fgetxattr(entry, name, &mut [] as &mut [u8]).map_err(|_| stale())?;
        hash.update((length as u64).to_le_bytes());
        hash.update(attribute_digest(entry, name, length)?);
    }
    Ok(hash.finalize().into())
}

fn record_stat(hash: &mut Sha256, stat: &unix::Stat) {
    hash.update(stat.st_mode.to_le_bytes());
    hash.update(stat.st_uid.to_le_bytes());
    hash.update(stat.st_gid.to_le_bytes());
    hash.update(stat.st_mtime.to_le_bytes());
    hash.update(stat.st_mtime_nsec.to_le_bytes());
    hash.update(stat.st_flags.to_le_bytes());
}

fn attribute_digest(
    entry: &impl AsFd,
    name: &std::ffi::OsStr,
    length: usize,
) -> Result<[u8; 32], AppError> {
    if name == "com.apple.ResourceFork" {
        let length = u32::try_from(length).map_err(|_| unsupported())?;
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        let mut offset = 0;
        while offset < length {
            let size = (length - offset).min(buffer.len() as u32);
            // Darwin permits offset reads for resource forks. The buffer is valid for size bytes.
            let read = unsafe {
                libc::fgetxattr(
                    entry.as_fd().as_raw_fd(),
                    c"com.apple.ResourceFork".as_ptr(),
                    buffer.as_mut_ptr().cast(),
                    size as usize,
                    offset,
                    0,
                )
            };
            if read != size as isize {
                return Err(stale());
            }
            digest.update(&buffer[..size as usize]);
            offset += size;
        }
        return Ok(digest.finalize().into());
    }
    // Darwin supports offset reads only for resource forks.
    if length > 1024 * 1024 {
        return Err(unsupported());
    }
    let mut value = vec![0_u8; length];
    if unix::fgetxattr(entry, name, &mut value[..]).map_err(|_| stale())? != length {
        return Err(stale());
    }
    Ok(Sha256::digest(value).into())
}

fn has_acl(entry: &impl AsFd) -> Result<bool, AppError> {
    // Darwin returns an owned ACL or null with errno set.
    let acl = unsafe { acl_get_fd_np(entry.as_fd().as_raw_fd(), ACL_TYPE_EXTENDED) };
    if !acl.is_null() {
        // SAFETY: acl_get_fd_np allocated this ACL and we no longer use it.
        unsafe { acl_free(acl) };
        return Ok(true);
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ENOENT | libc::EOPNOTSUPP) => Ok(false),
        _ => Err(io()),
    }
}

fn unsupported() -> AppError {
    AppError::skill_hub(
        "LIBRARY_RELOCATION_UNSUPPORTED_ENTRY",
        "跨卷中央库包含链接、挂载点、特殊文件或暂不支持的文件属性，请先检查目录",
    )
}

#[cfg(test)]
#[test]
fn capture_rejects_a_file_edited_after_its_content_was_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), cap_std::ambient_authority()).unwrap();
    root.write("SKILL.md", b"original").unwrap();
    let result = verify_checked(&root, || {
        root.write("SKILL.md", b"longer replacement").unwrap();
    });
    assert_eq!(result.err().unwrap().code(), "BASE_STALE");
}
