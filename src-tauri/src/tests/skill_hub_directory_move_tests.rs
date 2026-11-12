use std::{ffi::OsStr, fs};

use cap_std::{ambient_authority, fs::Dir};
use tempfile::tempdir;

use crate::skill_hub::{directory_move::rename_directory_noreplace, security::cap_identity};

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
