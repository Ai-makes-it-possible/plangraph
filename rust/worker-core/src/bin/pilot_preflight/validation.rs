//! Validate pilot settings without printing their values.

use super::{emit, setting, Settings};
use std::{
    ffi::{CString, OsStr},
    fs,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
};

pub(super) const REQUIRED: [&str; 8] = [
    "PLANGRAPH_TEMPORAL_HTTP",
    "PG_KEEPER_URL",
    "PG_KEEPER_TOKEN",
    "PG_JAIL_BIN",
    "PG_HARNESS_VERSIONS",
    "PG_BUILD_ID",
    "PG_CARD_ALLOWLIST",
    "PG_TEMPORAL_ADDR",
];

/// Check every setting so a single preflight run reports all invalid settings.
pub(super) fn preflight(settings: &Settings) -> bool {
    let mut good = true;
    for key in REQUIRED {
        let valid = valid_setting(settings, key);
        good &= emit(
            key,
            valid,
            if valid {
                "present and valid"
            } else {
                "missing, empty or malformed"
            },
        );
    }
    good
}

/// Check one required setting and delegate credentials to their shared validation.
pub(super) fn valid_setting(settings: &Settings, key: &str) -> bool {
    if key == "PG_KEEPER_TOKEN" {
        return credential_valid(settings);
    }
    let value = setting(settings, key);
    if value.trim().is_empty() || value.contains(['\0', '\r', '\n']) {
        return false;
    }
    match key {
        "PLANGRAPH_TEMPORAL_HTTP" | "PG_KEEPER_URL" => http_url(value),
        "PG_JAIL_BIN" => executable(Path::new(value)),
        "PG_CARD_ALLOWLIST" => card_keys_valid(value),
        "PG_HARNESS_VERSIONS" => pins(value).is_some(),
        "PG_BUILD_ID" => {
            value.len() <= 63
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        }
        "PG_TEMPORAL_ADDR" if !value.contains("://") => http_url(&format!("http://{value}")),
        "PG_TEMPORAL_ADDR" => http_url(value),
        _ => false,
    }
}

/// Accept HTTP endpoints with a host, an optional nonzero port, and no userinfo or fragment.
fn http_url(value: &str) -> bool {
    if value.bytes().any(|byte| byte < 33) || value.contains('\\') {
        return false;
    }
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
        || rest
            .split(['/', '?', '#'])
            .next()
            .is_none_or(|part| part.is_empty() || part.contains('@'))
    {
        return false;
    }
    url::Url::parse(value)
        .is_ok_and(|url| url.has_host() && url.port() != Some(0) && url.fragment().is_none())
}

/// Parse unique name=version pins with exactly one separator.
pub(super) fn pins(value: &str) -> Option<Vec<(&str, &str)>> {
    let mut pins = Vec::new();
    for pair in value.split(',') {
        let (name, version) = pair.split_once('=')?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
            || version.trim().is_empty()
            || version.contains(['=', '\r', '\n', '\0'])
            || pins.iter().any(|(pinned, _)| *pinned == name)
        {
            return None;
        }
        pins.push((name, version));
    }
    Some(pins)
}

/// Validate the pilot key namespace and original list size bounds.
pub(super) fn card_keys_valid(value: &str) -> bool {
    let path = Path::new(value);
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    fs::read_to_string(path).is_ok_and(|text| {
        let mut count = 0;
        for key in text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            count += 1;
            if count > 20
                || !key.strip_prefix("pilot:PILOT-").is_some_and(|id| {
                    !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                })
            {
                return false;
            }
        }
        count > 0
    })
}

/// Verify the selected credential source without echoing paths or values.
pub(super) fn credential_valid(settings: &Settings) -> bool {
    let valid = |credential: &str| {
        !credential.is_empty() && !credential.chars().any(|ch| ch.is_whitespace() || ch < ' ')
    };
    match settings.get(OsStr::new("PG_TOKEN_FILE")) {
        Some(token) => {
            let path = Path::new(token);
            path.is_absolute()
                && path
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o7777 == 0o600)
                && fs::read_to_string(path).is_ok_and(|text| valid(text.trim()))
        }
        None => valid(setting(settings, "PG_KEEPER_TOKEN")),
    }
}

/// Test the caller's access to a filesystem object.
fn access(path: &Path, mode: libc::c_int) -> bool {
    CString::new(path.as_os_str().as_bytes()).is_ok_and(|name| {
        // SAFETY: CString guarantees a valid NUL-terminated path for the duration of access.
        unsafe { libc::access(name.as_ptr(), mode) == 0 }
    })
}

/// Check the jail's executable bit and the caller's actual access.
pub(super) fn executable(path: &Path) -> bool {
    path.is_absolute() && path.is_file() && access(path, libc::X_OK)
}

/// Check the resolved regular writable DB against the Linux mount inventory.
pub(super) fn persistent(path: &Path) -> bool {
    path.canonicalize().is_ok_and(|path| {
        let tmp = Path::new("/tmp")
            .canonicalize()
            .unwrap_or_else(|_| "/tmp".into());
        path.is_file()
            && access(&path, libc::W_OK)
            && !path.starts_with(tmp)
            && fs::read_to_string("/proc/self/mountinfo")
                .is_ok_and(|mounts| persistent_mount(&path, &mounts))
    })
}

/// Check the filesystem with the shared mount parser, including bind overmounts.
pub(super) fn persistent_mount(path: &Path, table: &str) -> bool {
    pg_worker_core::filesystem_type_at(table.as_bytes(), path).is_ok_and(|kind| {
        matches!(
            kind.as_deref(),
            Some(b"ext2" | b"ext3" | b"ext4" | b"xfs" | b"btrfs" | b"zfs" | b"f2fs")
        )
    })
}
