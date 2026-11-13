use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr,
};

use core_foundation::{
    base::{CFType, CFTypeRef, TCFType},
    dictionary::{CFDictionary, CFDictionaryRef},
    string::{CFString, CFStringRef},
    url::{CFURL, CFURLRef},
};

use crate::skill_hub::security::{validate_directory_root, verify_stored_root};

// Designated requirement observed on the OpenAI Codex desktop bundle.
const REQUIREMENT: &str = r#"identifier "com.openai.codex" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "2DC432GLL2""#;

const CHECK_ALL_ARCHITECTURES: u32 = 1;
const CHECK_NESTED_CODE: u32 = 1 << 3;
const STRICT_VALIDATE: u32 = 1 << 4;
const NO_NETWORK_ACCESS: u32 = 1 << 29;
const SIGNING_INFORMATION: u32 = 1 << 1;
const CODE_UNSIGNED: i32 = -67062;
const REQUIREMENT_FAILED: i32 = -67050;
const BAD_BUNDLE_FORMAT: i32 = -67028;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecStaticCodeCreateWithPath(path: CFURLRef, flags: u32, code: *mut CFTypeRef) -> i32;
    fn SecRequirementCreateWithString(
        text: CFStringRef,
        flags: u32,
        requirement: *mut CFTypeRef,
    ) -> i32;
    fn SecStaticCodeCheckValidity(code: CFTypeRef, flags: u32, requirement: CFTypeRef) -> i32;
    fn SecCodeCopySigningInformation(
        code: CFTypeRef,
        flags: u32,
        info: *mut CFDictionaryRef,
    ) -> i32;
    static kSecCodeInfoMainExecutable: CFStringRef;
    static kSecCodeInfoPList: CFStringRef;
}

pub(super) struct Probe {
    pub canonical_path: Option<String>,
    pub result: Result<VerifiedBundle, Rejected>,
}

pub(super) struct VerifiedBundle {
    pub bundle_identity: String,
    pub executable_identity: String,
    pub version: Option<String>,
}

type Rejected = (&'static str, String);
type SigningInfo = CFDictionary<CFString, CFType>;

fn failed(reason: impl Into<String>) -> Rejected {
    ("failed", reason.into())
}

fn unsupported(reason: impl Into<String>) -> Rejected {
    ("unsupported", reason.into())
}

pub(super) fn inspect(path: &Path) -> Probe {
    let mut canonical_path = None;
    let result = inspect_bundle(path, &mut canonical_path);
    Probe {
        canonical_path,
        result,
    }
}

fn inspect_bundle(path: &Path, canonical: &mut Option<String>) -> Result<VerifiedBundle, Rejected> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return Err(unsupported("app_bundle_required"));
    }
    let display = path.to_str().ok_or_else(|| failed("path_not_unicode"))?;
    let root = validate_directory_root(display.to_owned(), "Codex 安装包").map_err(|error| {
        if matches!(error.code(), "SYMLINK_UNSUPPORTED" | "ROOT_UNVERIFIED") {
            unsupported(error.code())
        } else {
            failed(error.code())
        }
    })?;
    let path = &root.canonical_path;
    *canonical = Some(
        path.to_str()
            .ok_or_else(|| failed("path_not_unicode"))?
            .into(),
    );

    let url = CFURL::from_path(path, true).ok_or_else(|| failed("bundle_url_invalid"))?;
    let code = security_object("static_code", |output| {
        // The URL lives through the call. The result is owned by the caller.
        unsafe { SecStaticCodeCreateWithPath(url.as_concrete_TypeRef(), 0, output) }
    })?;
    let requirement_text = CFString::new(REQUIREMENT);
    let requirement = security_object("requirement", |output| unsafe {
        SecRequirementCreateWithString(requirement_text.as_concrete_TypeRef(), 0, output)
    })?;
    let mut info = ptr::null();
    // Keep the same static code object for both verification and sealed metadata.
    let status = unsafe {
        SecStaticCodeCheckValidity(
            code.as_CFTypeRef(),
            CHECK_ALL_ARCHITECTURES | CHECK_NESTED_CODE | STRICT_VALIDATE | NO_NETWORK_ACCESS,
            requirement.as_CFTypeRef(),
        )
    };
    match status {
        0 => {}
        CODE_UNSIGNED | REQUIREMENT_FAILED | BAD_BUNDLE_FORMAT => {
            return Err(unsupported(format!("signature_source:{status}")));
        }
        _ => return Err(failed(format!("signature_validation:{status}"))),
    }
    let status = unsafe {
        SecCodeCopySigningInformation(code.as_CFTypeRef(), SIGNING_INFORMATION, &mut info)
    };
    if status != 0 || info.is_null() {
        return Err(failed(format!("signing_metadata:{status}")));
    }
    // The exported keys are process-lifetime CFStrings, and the dictionary is owned.
    let (info, executable_key, plist_key) = unsafe {
        (
            SigningInfo::wrap_under_create_rule(info),
            CFString::wrap_under_get_rule(kSecCodeInfoMainExecutable),
            CFString::wrap_under_get_rule(kSecCodeInfoPList),
        )
    };
    let executable = info
        .find(&executable_key)
        .and_then(|value| value.downcast::<CFURL>())
        .and_then(|url| url.to_path())
        .ok_or_else(|| failed("main_executable_missing"))?;
    let executable_identity = executable_identity(path, &executable)?;
    verify_stored_root(path, &root.identity).map_err(|error| failed(error.code()))?;
    let plist = info
        .find(&plist_key)
        .and_then(|value| value.downcast::<CFDictionary>())
        .map(|dict| {
            // The sealed plist dictionary has string keys and CFType values.
            unsafe { SigningInfo::wrap_under_get_rule(dict.as_concrete_TypeRef()) }
        });
    let package_type = plist
        .as_ref()
        .and_then(|dict| string_value(dict, "CFBundlePackageType"));
    if package_type.as_deref() != Some("APPL") {
        return Err(unsupported("app_bundle_required"));
    }
    let version = plist.as_ref().and_then(bundle_version);
    Ok(VerifiedBundle {
        bundle_identity: root.identity,
        executable_identity,
        version,
    })
}

fn security_object(
    step: &str,
    create: impl FnOnce(*mut CFTypeRef) -> i32,
) -> Result<CFType, Rejected> {
    let mut object = ptr::null();
    let status = create(&mut object);
    if status == BAD_BUNDLE_FORMAT {
        return Err(unsupported(format!("{step}:{status}")));
    }
    if status != 0 || object.is_null() {
        return Err(failed(format!("{step}:{status}")));
    }
    // Security's Create functions return a retained Core Foundation object.
    Ok(unsafe { CFType::wrap_under_create_rule(object) })
}

fn executable_identity(bundle: &Path, executable: &Path) -> Result<String, Rejected> {
    let canonical: PathBuf = executable
        .canonicalize()
        .map_err(|_| failed("main_executable_unreadable"))?;
    let macos = bundle.join("Contents/MacOS");
    if canonical != executable || canonical.parent() != Some(macos.as_path()) {
        return Err(unsupported("main_executable_outside_bundle_layout"));
    }
    let metadata =
        fs::symlink_metadata(&canonical).map_err(|_| failed("main_executable_unreadable"))?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(unsupported("main_executable_not_regular"));
    }
    Ok(format!("handle:{}:{}", metadata.dev(), metadata.ino()))
}

fn string_value(info: &SigningInfo, key: &str) -> Option<String> {
    info.find(&CFString::new(key))
        .and_then(|value| value.downcast::<CFString>())
        .map(|value| value.to_string())
}

fn bundle_version(info: &SigningInfo) -> Option<String> {
    string_value(info, "CFBundleShortVersionString").filter(|value| {
        !value.is_empty()
            && value.len() <= 128
            && value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+' | b'_')
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_invalid_signed_version_can_remain_unknown() {
        let key = CFString::new("CFBundleShortVersionString");
        let empty = SigningInfo::from_CFType_pairs(&[]);
        assert_eq!(bundle_version(&empty), None);
        let invalid =
            SigningInfo::from_CFType_pairs(&[(key.clone(), CFString::new(" ").as_CFType())]);
        assert_eq!(bundle_version(&invalid), None);
        let signed =
            SigningInfo::from_CFType_pairs(&[(key, CFString::new("26.1106.51428").as_CFType())]);
        assert_eq!(bundle_version(&signed).as_deref(), Some("26.1106.51428"));
    }

    #[test]
    fn app_name_and_self_reported_codex_plist_do_not_prove_installation() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Codex.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <plist version="1.0"><dict>
                <key>CFBundlePackageType</key><string>APPL</string>
                <key>CFBundleExecutable</key><string>Codex</string>
                <key>CFBundleIdentifier</key><string>com.openai.codex</string>
                <key>CFBundleShortVersionString</key><string>26.1106.51428</string>
            </dict></plist>"#,
        )
        .unwrap();
        let executable = app.join("Contents/MacOS/Codex");
        fs::copy("/usr/bin/true", &executable).unwrap();
        fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        let result = inspect(&app).result;
        assert!(matches!(result, Err(("unsupported" | "failed", ref reason))
                if reason.starts_with("signature_source:")
                    || reason.starts_with("signature_validation:")));
    }
}
