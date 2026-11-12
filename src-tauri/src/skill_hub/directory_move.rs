use std::{
    ffi::OsStr,
    io,
    path::{Component, Path},
};

use cap_std::fs::Dir;

use super::security::cap_identity;

pub(crate) fn rename_directory_noreplace(
    source_parent: &Dir,
    source_name: &OsStr,
    expected_identity: &str,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    for name in [source_name, target_name] {
        if !matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }

    rename(
        source_parent,
        source_name,
        expected_identity,
        target_parent,
        target_name,
    )
}

#[cfg(target_os = "macos")]
fn rename(
    source_parent: &Dir,
    source_name: &OsStr,
    expected_identity: &str,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    let source = source_parent.try_clone()?.into_std_file();
    let target = target_parent.try_clone()?.into_std_file();
    let metadata = source_parent.symlink_metadata(source_name)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || cap_identity(&metadata) != expected_identity
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    rustix::fs::renameat_with(
        &source,
        source_name,
        &target,
        target_name,
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map_err(Into::into)
}

#[cfg(windows)]
fn rename(
    source_parent: &Dir,
    source_name: &OsStr,
    expected_identity: &str,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::io::AsRawHandle,
        ptr,
    };

    use cap_fs_ext::{FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
    use cap_std::fs::{MetadataExt as WindowsMetadataExt, OpenOptions, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_READ_ATTRIBUTES,
        FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
        SetFileInformationByHandle,
    };

    // Keep the source and destination anchored to the validated parent handles.
    // Opening the source for DELETE binds the rename to the object we verify below.
    windows_component(source_name)?;
    let mut wide = windows_component(target_name)?;
    let source_parent_metadata = source_parent.dir_metadata()?;
    let target_metadata = target_parent.dir_metadata()?;
    if source_parent_metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || target_metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = OpenOptions::new();
    options
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH,
        )
        .follow(FollowSymlinks::No);
    let source = source_parent.open_with(source_name, &options)?;
    let metadata = source.metadata()?;
    if !metadata.is_dir()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || cap_identity(&metadata) != expected_identity
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if metadata.dev() != target_metadata.dev() {
        return Err(io::ErrorKind::CrossesDevices.into());
    }

    let byte_len = u32::try_from(wide.len().saturating_mul(size_of::<u16>()))
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    wide.push(0);
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let length = offset + wide.len() * size_of::<u16>();
    let length = length.max(size_of::<FILE_RENAME_INFO>());
    let input_len = u32::try_from(length).map_err(|_| io::ErrorKind::InvalidInput)?;
    // A Vec of records provides the required alignment and enough tail room.
    let mut storage =
        vec![FILE_RENAME_INFO::default(); length.div_ceil(size_of::<FILE_RENAME_INFO>())];
    let target = target_parent.try_clone()?.into_std_file();
    let header = &mut storage[0];
    header.Anonymous.ReplaceIfExists = false;
    header.RootDirectory = target.as_raw_handle();
    header.FileNameLength = byte_len;
    let input = storage.as_mut_ptr();

    // SAFETY: The buffer has the SDK layout, alignment and room for the whole
    // UTF-16 name including its terminator. Both handles remain live for the call.
    let result = unsafe {
        ptr::copy_nonoverlapping(
            wide.as_ptr(),
            input.cast::<u8>().add(offset).cast::<u16>(),
            wide.len(),
        );
        SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfo,
            input.cast(),
            input_len,
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(windows)]
fn windows_component(name: &OsStr) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    let wide: Vec<_> = name.encode_wide().collect();
    let forbidden: &[u8] = b"<>:\"/\\|?*";
    if wide
        .iter()
        .any(|&unit| unit < 32 || u8::try_from(unit).is_ok_and(|ascii| forbidden.contains(&ascii)))
        || wide
            .last()
            .is_some_and(|&last| last == u16::from(b'.') || last == u16::from(b' '))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(wide)
}
