use std::{ffi::OsStr, fs};

use cap_std::{ambient_authority, fs::Dir};
use tempfile::tempdir;

use crate::skill_hub::{directory_move::rename_directory_noreplace, security::cap_identity};

#[cfg(windows)]
pub(super) fn assert_local_ntfs_volume(volume_file: &fs::File) {
    use std::{io, os::windows::io::AsRawHandle, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_OPENED, GetFinalPathNameByHandleW, GetVolumeInformationByHandleW,
        VOLUME_NAME_GUID,
    };

    let mut volume_path = vec![0_u16; 32_768];
    // SAFETY: The file handle and writable UTF-16 buffer remain live for the call.
    let path_len = unsafe {
        GetFinalPathNameByHandleW(
            volume_file.as_raw_handle(),
            volume_path.as_mut_ptr(),
            volume_path.len() as u32,
            FILE_NAME_OPENED | VOLUME_NAME_GUID,
        )
    } as usize;
    assert_ne!(
        path_len,
        0,
        "TEMP must be on a local volume: {}",
        io::Error::last_os_error()
    );
    assert!(path_len < volume_path.len());
    assert!(String::from_utf16_lossy(&volume_path[..path_len]).starts_with(r"\\?\Volume{"));

    let mut filesystem = [0_u16; 32];
    // SAFETY: The file handle and writable UTF-16 buffer remain live for
    // the call. The unused optional outputs are null.
    let read_volume = unsafe {
        GetVolumeInformationByHandleW(
            volume_file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    };
    assert_ne!(read_volume, 0, "{}", io::Error::last_os_error());
    let len = filesystem.iter().position(|&unit| unit == 0).unwrap();
    let filesystem = String::from_utf16(&filesystem[..len]).unwrap();
    assert_eq!(filesystem, "NTFS", "TEMP must be on NTFS for this test");
}

#[cfg(windows)]
#[test]
#[ignore = "NTFS runtime diagnostic; run explicitly on the Windows acceptance machine"]
fn windows_ntfs_directory_flush_diagnostics() {
    use std::{io, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    use crate::skill_hub::{
        directory_move::create_windows_directory_noreplace, import_persistence::sync_dir,
    };

    let temp = tempdir().unwrap();
    let parent = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let candidate = create_windows_directory_noreplace(&parent, OsStr::new("candidate")).unwrap();
    let payload = temp.path().join("candidate/SKILL.md");
    fs::write(&payload, b"directory flush fixture").unwrap();
    assert_local_ntfs_volume(&fs::File::open(&payload).unwrap());

    let expected = cap_identity(&candidate.dir_metadata().unwrap());
    let report = |operation, result: io::Result<()>| match result {
        Ok(()) => eprintln!("{operation}: success"),
        Err(error) => eprintln!("{operation}: {:?} ({error})", error.raw_os_error()),
    };
    for (name, directory, path) in [
        ("ambient parent", &parent, temp.path().to_path_buf()),
        (
            "write-through child",
            &candidate,
            temp.path().join("candidate"),
        ),
    ] {
        eprintln!("{name} backend sync_dir: {:?}", sync_dir(directory));
        let file = directory.try_clone().unwrap().into_std_file();
        report(format!("{name} existing handle flush"), file.sync_all());
        match fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => {
                let opened = Dir::from_std_file(file);
                assert_eq!(
                    cap_identity(&opened.dir_metadata().unwrap()),
                    cap_identity(&directory.dir_metadata().unwrap()),
                );
                report(
                    format!("{name} GENERIC_WRITE handle flush"),
                    opened.into_std_file().sync_all(),
                );
            }
            Err(error) => report(format!("{name} GENERIC_WRITE open"), Err(error)),
        }
    }
    assert_eq!(cap_identity(&candidate.dir_metadata().unwrap()), expected);
    assert_eq!(fs::read(payload).unwrap(), b"directory flush fixture");
}

#[test]
fn directory_move_preserves_identity_and_refuses_existing_destination() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join("old/candidate")).unwrap();
    fs::create_dir_all(temp.path().join("new/skill")).unwrap();
    fs::write(temp.path().join("old/candidate/SKILL.md"), b"candidate").unwrap();
    fs::write(temp.path().join("new/skill/foreign"), b"occupied").unwrap();
    let old = Dir::open_ambient_dir(temp.path().join("old"), ambient_authority()).unwrap();
    let new = Dir::open_ambient_dir(temp.path().join("new"), ambient_authority()).unwrap();
    let identity = cap_identity(&old.symlink_metadata("candidate").unwrap());
    let move_candidate = || {
        rename_directory_noreplace(
            &old,
            OsStr::new("candidate"),
            &identity,
            &new,
            OsStr::new("skill"),
        )
    };
    assert!(move_candidate().is_err());
    assert_eq!(
        fs::read(temp.path().join("new/skill/foreign")).unwrap(),
        b"occupied"
    );
    assert_eq!(
        fs::read(temp.path().join("old/candidate/SKILL.md")).unwrap(),
        b"candidate"
    );

    fs::rename(temp.path().join("new/skill"), temp.path().join("new/other")).unwrap();
    move_candidate().unwrap();
    assert!(!temp.path().join("old/candidate").exists());
    assert_eq!(
        cap_identity(&new.symlink_metadata("skill").unwrap()),
        identity
    );
    assert_eq!(
        fs::read(temp.path().join("new/skill/SKILL.md")).unwrap(),
        b"candidate"
    );
}

#[test]
fn directory_move_rejects_replaced_source_and_non_component_names() {
    let temp = tempdir().unwrap();
    fs::create_dir(temp.path().join("candidate")).unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let identity = cap_identity(&root.symlink_metadata("candidate").unwrap());
    fs::rename(temp.path().join("candidate"), temp.path().join("owned")).unwrap();
    fs::create_dir(temp.path().join("candidate")).unwrap();
    assert!(
        rename_directory_noreplace(
            &root,
            OsStr::new("candidate"),
            &identity,
            &root,
            OsStr::new("target")
        )
        .is_err()
    );
    assert!(
        rename_directory_noreplace(
            &root,
            OsStr::new("owned"),
            &identity,
            &root,
            OsStr::new("nested/target")
        )
        .is_err()
    );
    assert!(!temp.path().join("target").exists());
    assert!(temp.path().join("owned").is_dir());
    assert!(temp.path().join("candidate").is_dir());
}

#[cfg(windows)]
#[test]
fn directory_move_respects_windows_sharing_and_rejects_stream_names() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let temp = tempdir().unwrap();
    let candidate = temp.path().join("candidate");
    fs::create_dir(&candidate).unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let identity = cap_identity(&root.symlink_metadata("candidate").unwrap());
    let move_to = |target: &str| {
        rename_directory_noreplace(
            &root,
            OsStr::new("candidate"),
            &identity,
            &root,
            OsStr::new(target),
        )
    };
    for invalid in ["target:stream", "target.", "target "] {
        assert_eq!(
            move_to(invalid).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&candidate)
        .unwrap();
    assert!(move_to("target").is_err());
    assert!(candidate.is_dir());
    assert!(!temp.path().join("target").exists());
    drop(lock);
    move_to("target").unwrap();
}

#[cfg(windows)]
#[test]
fn directory_move_and_root_validation_reject_windows_junctions() {
    use std::process::Command;

    use crate::skill_hub::security::{validate_library_root, verify_stored_root};

    let temp = tempdir().unwrap();
    let original = temp.path().join("original");
    let junction = temp.path().join("junction");
    fs::create_dir(&original).unwrap();
    fs::write(original.join("keep"), b"original").unwrap();
    let validated = validate_library_root(original.to_str().unwrap().into()).unwrap();
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ItemType Junction -Path $env:PROMPTDOCK_TEST_JUNCTION -Target $env:PROMPTDOCK_TEST_JUNCTION_TARGET -ErrorAction Stop | Out-Null",
        ])
        .env("PROMPTDOCK_TEST_JUNCTION", &junction)
        .env("PROMPTDOCK_TEST_JUNCTION_TARGET", &original)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(validate_library_root(junction.to_str().unwrap().into()).is_err());
    assert!(verify_stored_root(&junction, &validated.identity).is_err());

    let parent = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    assert!(
        crate::skill_hub::directory_move::create_windows_directory_noreplace(
            &parent,
            OsStr::new("junction"),
        )
        .is_err()
    );
    assert!(
        rename_directory_noreplace(
            &parent,
            OsStr::new("junction"),
            &validated.identity,
            &parent,
            OsStr::new("unexpected"),
        )
        .is_err()
    );
    assert!(!temp.path().join("unexpected").exists());
    assert_eq!(fs::read(original.join("keep")).unwrap(), b"original");
}

#[cfg(windows)]
#[test]
fn verified_windows_directory_handle_can_read_and_rename_without_reopening_source() {
    use std::io::Read;

    use crate::skill_hub::directory_move::{
        open_directory_for_rename, rename_open_directory_noreplace,
    };

    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join("candidate/sub")).unwrap();
    fs::write(temp.path().join("candidate/sub/SKILL.md"), b"verified").unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let identity = cap_identity(&root.symlink_metadata("candidate").unwrap());
    let candidate = open_directory_for_rename(&root, OsStr::new("candidate"), &identity).unwrap();
    assert!(fs::rename(temp.path().join("candidate"), temp.path().join("other")).is_err());
    use crate::skill_hub::import_persistence::directory_entry_names;
    assert_eq!(directory_entry_names(&candidate, 1).unwrap(), ["sub"]);
    assert_eq!(directory_entry_names(&candidate, 1).unwrap(), ["sub"]);
    let mut content = Vec::new();
    candidate
        .open("sub/SKILL.md")
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, b"verified");
    rename_open_directory_noreplace(&candidate, &root, OsStr::new("published")).unwrap();
    assert_eq!(cap_identity(&candidate.dir_metadata().unwrap()), identity);
    drop(candidate);
    assert!(!temp.path().join("candidate").exists());
    assert_eq!(
        fs::read(temp.path().join("published/sub/SKILL.md")).unwrap(),
        b"verified"
    );
}

#[test]
fn directory_proof_detects_a_same_size_replacement_before_rename() {
    use crate::skill_hub::import_persistence::TreeStamps;

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    fs::create_dir(temp.path().join("sub")).unwrap();
    let skill = temp.path().join("sub/SKILL.md");
    fs::write(&skill, b"before").unwrap();
    let proof = TreeStamps::capture(&root, ["sub/SKILL.md"].into_iter()).unwrap();
    proof.recheck(&root).unwrap();
    fs::rename(&skill, temp.path().join("original")).unwrap();
    fs::write(&skill, b"edited").unwrap();
    assert!(proof.recheck(&root).is_err());
}

#[cfg(windows)]
#[test]
fn windows_proof_detects_same_file_edit_after_last_write_time_is_restored() {
    use crate::skill_hub::import_persistence::TreeStamps;
    use std::{
        io::Write,
        time::{Duration, SystemTime},
    };

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let path = temp.path().join("SKILL.md");
    fs::write(&path, b"before").unwrap();
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();
    drop(file);
    let original_time = fs::metadata(&path).unwrap().modified().unwrap();
    let original_id = cap_identity(&root.symlink_metadata("SKILL.md").unwrap());
    let proof = TreeStamps::capture(&root, ["SKILL.md"].into_iter()).unwrap();
    proof.recheck(&root).unwrap();

    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.write_all(b"edited").unwrap();
    file.set_modified(original_time).unwrap();
    drop(file);
    let after = root.symlink_metadata("SKILL.md").unwrap();
    assert_eq!(cap_identity(&after), original_id);
    assert_eq!(after.len(), 6);
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        original_time
    );
    assert!(proof.recheck(&root).is_err());
}

#[cfg(windows)]
#[test]
fn windows_handle_enumeration_reads_all_batches_and_restarts_after_limit_error() {
    use crate::skill_hub::import_persistence::directory_entry_names;

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let expected: Vec<_> = (0..96)
        .map(|index| std::ffi::OsString::from(format!("{index:03}-{}.md", "x".repeat(120))))
        .collect();
    for name in &expected {
        fs::write(temp.path().join(name), b"").unwrap();
    }
    assert!(directory_entry_names(&root, expected.len() - 1).is_err());
    let mut found = directory_entry_names(&root, expected.len()).unwrap();
    found.sort();
    assert_eq!(found, expected);
}

#[test]
fn immutable_checkpoint_rejects_oversized_bytes_before_publication() {
    use crate::skill_hub::import_persistence::{
        ImmutablePublishFault, PersistenceError, publish_immutable_file,
    };

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let result = publish_immutable_file(
        &root,
        "intent.json",
        ".intent-",
        b"oversized",
        4,
        ImmutablePublishFault::None,
        || panic!("oversized payload reached publication"),
    );
    assert_eq!(result.unwrap_err(), PersistenceError::Invalid);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn immutable_checkpoint_preserves_competing_winner_and_reopens_after_readback_failure() {
    use crate::skill_hub::import_persistence::{
        ImmutablePublishFault, PersistenceError, publish_immutable_file,
    };

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let winner = publish_immutable_file(
        &root,
        "intent.json",
        ".intent-",
        b"ours",
        64,
        ImmutablePublishFault::None,
        || {
            fs::write(temp.path().join("intent.json"), b"winner").unwrap();
            Ok(())
        },
    )
    .unwrap();
    assert!(!winner.created);
    assert_eq!(winner.bytes, b"winner");

    let interrupted = publish_immutable_file(
        &root,
        "verified.json",
        ".verified-",
        b"verified",
        64,
        ImmutablePublishFault::ReadBack,
        || Ok(()),
    )
    .unwrap_err();
    assert_eq!(interrupted, PersistenceError::Io);
    let identity = cap_identity(&root.symlink_metadata("verified.json").unwrap());
    drop(root);
    let reopened = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let recovered = publish_immutable_file(
        &reopened,
        "verified.json",
        ".verified-",
        b"verified",
        64,
        ImmutablePublishFault::None,
        || panic!("already published marker was recreated"),
    )
    .unwrap();
    assert!(!recovered.created);
    assert_eq!(recovered.bytes, b"verified");
    assert_eq!(
        cap_identity(&reopened.symlink_metadata("verified.json").unwrap()),
        identity
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[test]
fn immutable_checkpoint_retries_after_process_exits_before_rename() {
    use std::process::Command;

    use crate::skill_hub::import_persistence::{ImmutablePublishFault, publish_immutable_file};

    const FIXTURE: &str = "PROMPTDOCK_TEST_INTERRUPTED_CHECKPOINT_DIR";
    if let Some(path) = std::env::var_os(FIXTURE) {
        let root = Dir::open_ambient_dir(path, ambient_authority()).unwrap();
        publish_immutable_file(
            &root,
            "intent.json",
            ".intent-",
            b"intent",
            64,
            ImmutablePublishFault::None,
            || std::process::exit(77),
        )
        .unwrap();
        panic!("child failed to reach the publication boundary");
    }

    let temp = tempdir().unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::immutable_checkpoint_retries_after_process_exits_before_rename"),
        ])
        .env(FIXTURE, temp.path())
        .output()
        .unwrap();
    assert_eq!(
        status.status.code(),
        Some(77),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(!temp.path().join("intent.json").exists());
    let mut entries = fs::read_dir(temp.path()).unwrap();
    let old_temporary = entries.next().unwrap().unwrap().path();
    assert!(entries.next().is_none());
    assert_eq!(fs::read(&old_temporary).unwrap(), b"intent");

    let reopened = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let result = publish_immutable_file(
        &reopened,
        "intent.json",
        ".intent-",
        b"intent",
        64,
        ImmutablePublishFault::None,
        || Ok(()),
    )
    .unwrap();
    assert!(result.created);
    assert_eq!(result.bytes, b"intent");
    assert_eq!(fs::read(old_temporary).unwrap(), b"intent");
}

#[cfg(windows)]
#[test]
fn windows_write_through_directory_creation_keeps_existing_entries() {
    use crate::skill_hub::{
        directory_move::create_windows_directory_noreplace, import_persistence::open_or_create_dir,
    };

    let temp = tempdir().unwrap();
    let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let child = create_windows_directory_noreplace(&root, OsStr::new("candidate")).unwrap();
    assert!(child.dir_metadata().unwrap().is_dir());
    fs::write(temp.path().join("candidate/keep"), b"original").unwrap();
    let identity = cap_identity(&child.dir_metadata().unwrap());
    let error = create_windows_directory_noreplace(&root, OsStr::new("CANDIDATE"))
        .err()
        .unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(create_windows_directory_noreplace(&root, OsStr::new("candidate/nested")).is_err());
    let reused = open_or_create_dir(&root, "candidate", true).unwrap();
    assert_eq!(cap_identity(&reused.dir_metadata().unwrap()), identity);
    assert_eq!(
        fs::read(temp.path().join("candidate/keep")).unwrap(),
        b"original"
    );
    assert!(!temp.path().join("candidate/nested").exists());
    let nested = open_or_create_dir(&reused, "nested", true).unwrap();
    assert!(nested.dir_metadata().unwrap().is_dir());
    for invalid in [
        "candidate/nested",
        "candidate/missing",
        "NUL.txt",
        "com¹.log",
    ] {
        assert_eq!(
            open_or_create_dir(&root, invalid, true).err().unwrap(),
            crate::skill_hub::import_persistence::PersistenceError::Invalid,
        );
        assert_eq!(
            create_windows_directory_noreplace(&root, OsStr::new(invalid))
                .err()
                .unwrap()
                .kind(),
            std::io::ErrorKind::InvalidInput,
        );
    }
}
