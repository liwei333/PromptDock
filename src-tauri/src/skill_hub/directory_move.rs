use std::{
    ffi::OsStr,
    io,
    path::{Component, Path},
};

use cap_std::fs::Dir;

use super::security::cap_identity;

#[cfg(any(target_os = "macos", test))]
pub(crate) fn rename_directory_noreplace(
    source_parent: &Dir,
    source_name: &OsStr,
    expected_identity: &str,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    require_component(source_name)?;
    require_component(target_name)?;

    rename(
        source_parent,
        source_name,
        expected_identity,
        target_parent,
        target_name,
    )
}

fn require_component(name: &OsStr) -> io::Result<()> {
    if !matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == name)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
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

#[cfg(all(windows, test))]
fn rename(
    source_parent: &Dir,
    source_name: &OsStr,
    expected_identity: &str,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    windows_component(target_name)?;
    let source = open_directory_for_rename(source_parent, source_name, expected_identity)?;
    rename_open_directory_noreplace(&source, target_parent, target_name)
}

#[cfg(windows)]
pub(crate) fn open_directory_for_rename(
    parent: &Dir,
    name: &OsStr,
    expected_identity: &str,
) -> io::Result<Dir> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::{OpenOptions, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH,
        FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    windows_component(name)?;
    if super::security::is_cap_link_like(&parent.dir_metadata()?) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut options = OpenOptions::new();
    options
        .access_mode(DELETE | FILE_GENERIC_READ)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_WRITE_THROUGH,
        )
        .follow(FollowSymlinks::No);
    let source = parent.open_with(name, &options)?;
    let metadata = source.metadata()?;
    if !metadata.is_dir()
        || super::security::is_cap_link_like(&metadata)
        || cap_identity(&metadata) != expected_identity
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Dir::from_std_file(source.into_std()))
}

#[cfg(windows)]
pub(crate) fn rename_open_directory_noreplace(
    source: &Dir,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    use cap_fs_ext::MetadataExt;
    use std::os::windows::io::AsHandle;

    let source_metadata = source.dir_metadata()?;
    let target_metadata = target_parent.dir_metadata()?;
    if super::security::is_cap_link_like(&source_metadata)
        || super::security::is_cap_link_like(&target_metadata)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if source_metadata.dev() != target_metadata.dev() {
        return Err(io::ErrorKind::CrossesDevices.into());
    }

    rename_windows_handle_noreplace(source.as_handle(), target_parent, target_name)
}

#[cfg(windows)]
pub(super) fn rename_windows_handle_noreplace(
    source: std::os::windows::io::BorrowedHandle<'_>,
    target_parent: &Dir,
    target_name: &OsStr,
) -> io::Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::io::AsRawHandle,
        ptr,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
    };

    let mut wide = windows_component(target_name)?;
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
    let header = &mut storage[0];
    header.Anonymous.ReplaceIfExists = false;
    header.RootDirectory = target_parent.as_raw_handle();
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
pub(super) fn windows_component(name: &OsStr) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    require_component(name)?;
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

#[cfg(windows)]
pub(super) fn directory_names(
    directory: &Dir,
    limit: usize,
) -> io::Result<Vec<std::ffi::OsString>> {
    use std::{
        ffi::OsString,
        mem::offset_of,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        Storage::FileSystem::{
            FILE_FULL_DIR_INFO, FileFullDirectoryInfo, FileFullDirectoryRestartInfo,
            GetFileInformationByHandleEx,
        },
    };

    // The API requires an eight-byte-aligned buffer for directory records.
    let mut buffer = vec![0_u64; 2048];
    let bytes = buffer.as_mut_ptr().cast::<u8>();
    let byte_len = std::mem::size_of_val(buffer.as_slice());
    let name_offset = offset_of!(FILE_FULL_DIR_INFO, FileName);
    let length_offset = offset_of!(FILE_FULL_DIR_INFO, FileNameLength);
    let mut class = FileFullDirectoryRestartInfo;
    let mut names = Vec::new();
    loop {
        // SAFETY: The handle and aligned writable buffer stay alive for the query.
        if unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                bytes.cast(),
                byte_len as u32,
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(names)
            } else {
                Err(error)
            };
        }
        class = FileFullDirectoryInfo;
        // SAFETY: All bytes were initialized before the OS wrote the records.
        let mut records = unsafe { std::slice::from_raw_parts(bytes, byte_len) };
        loop {
            let field = |offset| -> io::Result<usize> {
                let data: [u8; 4] = records
                    .get(offset..offset + 4)
                    .and_then(|slice| slice.try_into().ok())
                    .ok_or(io::ErrorKind::InvalidData)?;
                Ok(u32::from_le_bytes(data) as usize)
            };
            let next = field(0)?;
            let length = field(length_offset)?;
            if length == 0 || length % 2 != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let end = name_offset
                .checked_add(length)
                .ok_or(io::ErrorKind::InvalidData)?;
            if next != 0 && (next < end || next % 8 != 0 || next >= records.len()) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let wide = records
                .get(name_offset..end)
                .ok_or(io::ErrorKind::InvalidData)?
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            let name = OsString::from_wide(&wide);
            if name != "." && name != ".." {
                require_component(&name)?;
                if names.len() == limit {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                names.push(name);
            }
            if next == 0 {
                break;
            }
            records = &records[next..];
        }
    }
}
