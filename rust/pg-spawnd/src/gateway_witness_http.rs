//! Read management telemetry without putting credentials on a command line.
use serde_json::Value;
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use url::Url;

pub(super) const TOKEN_ENV: &str = "PLANGRAPH_GATEWAY_LOG_TOKEN";
pub(super) const TOKEN_FILE_ENV: &str = "PLANGRAPH_GATEWAY_LOG_TOKEN_FILE";
const MAX_BODY: usize = 4 * 1024 * 1024;

/// Find the gateway from the operator's environment or the managed host setting.
pub(crate) fn configured_endpoint() -> Option<String> {
    for name in ["OMNIROUTE_BASE_URL", "PLANGRAPH_GATEWAY_URL"] {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    let path = managed_file(&crate::prompt::config_root(), "omniroute-base-url")?;
    let file = regular_file(&path)?;
    let mut text = String::new();
    file.take(8193).read_to_string(&mut text).ok()?;
    (text.len() <= 8192 && !text.trim().is_empty()).then_some(text)
}

/// Managed defaults must resolve outside the current working directory.
fn managed_file(root: &Path, name: &str) -> Option<PathBuf> {
    root.is_absolute().then(|| root.join(name))
}

/// Open a regular file without following symlinks or waiting on a FIFO on Unix.
fn regular_file(path: &Path) -> Option<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

/// Resolve an operator file override, including a home-relative spelling.
#[cfg(unix)]
fn credential_path(explicit: Option<&Path>, home: Option<&Path>, root: &Path) -> Option<PathBuf> {
    match explicit.filter(|path| !path.as_os_str().is_empty()) {
        Some(path) => match path.strip_prefix("~") {
            Ok(suffix) => Some(home?.join(suffix)),
            Err(_) => Some(path.to_path_buf()),
        },
        None => managed_file(root, "omniroute-mgmt.key"),
    }
}

/// Open an owner-only credential file from the same config root as the endpoint.
#[cfg(unix)]
fn credential_file() -> Option<File> {
    private_file(&default_credential_path()?)
}

/// Open a regular owner-only credential without following a symlink.
#[cfg(unix)]
pub(crate) fn open_private_credential(path: &Path) -> Option<File> {
    use std::os::unix::fs::MetadataExt;
    let file = regular_file(path)?;
    let metadata = file.metadata().ok()?;
    (metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o577 == 0o400)
        .then_some(file)
}

/// Refuse credentials where owner-only access cannot be checked.
#[cfg(not(unix))]
pub(crate) fn open_private_credential(_path: &Path) -> Option<File> {
    None
}

/// Hand curl a descriptor only for a regular, owner-only management credential.
#[cfg(unix)]
pub(super) fn private_file(path: &Path) -> Option<File> {
    use std::os::unix::fs::MetadataExt;
    let file = open_private_credential(path)?;
    let metadata = file.metadata().ok()?;
    (metadata.mode() & 0o777 == 0o600 && (1..=8192).contains(&metadata.len())).then_some(file)
}

/// The management key file of this host when nothing else names one.
#[cfg(unix)]
pub(super) fn default_credential_path() -> Option<PathBuf> {
    credential_path(
        std::env::var_os(TOKEN_FILE_ENV).as_deref().map(Path::new),
        std::env::var_os("HOME").as_deref().map(Path::new),
        &crate::prompt::config_root(),
    )
}

/// Without Unix mode bits no file can be shown to be private.
#[cfg(not(unix))]
pub(super) fn default_credential_path() -> Option<PathBuf> {
    None
}

/// Windows uses the environment credential because Unix file mode bits are unavailable.
#[cfg(not(unix))]
fn credential_file() -> Option<File> {
    None
}

enum Credential {
    Value(OsString),
    File(File),
}

/// Prefer a nonblank environment value, with the private file as a lazy fallback. A blank
/// token is not a credential.
fn credential(token: Option<OsString>, file: impl FnOnce() -> Option<File>) -> Option<Credential> {
    let blank = |bytes: &[u8]| bytes.iter().all(u8::is_ascii_whitespace);
    if let Some(token) = token.filter(|value| !blank(value.as_encoded_bytes())) {
        return Some(Credential::Value(token));
    }
    let mut file = file()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    file.rewind().ok()?;
    (!blank(&bytes)).then_some(Credential::File(file))
}

/// Whether a gateway call would have a credential to send.
pub(super) fn has_credential() -> bool {
    credential(std::env::var_os(TOKEN_ENV), credential_file).is_some()
}

/// Hand the gateway credential to curl without putting it on the command line.
fn authenticate(
    command: &mut Command,
    token: Option<OsString>,
    file: impl FnOnce() -> Option<File>,
) -> Result<(), &'static str> {
    match credential(token, file).ok_or("gateway log credential unavailable")? {
        Credential::Value(token) => command
            .env(TOKEN_ENV, token)
            .args(["--variable", "%PLANGRAPH_GATEWAY_LOG_TOKEN"])
            .stdin(Stdio::null()),
        Credential::File(file) => command
            .env_remove(TOKEN_ENV)
            .args(["--variable", "PLANGRAPH_GATEWAY_LOG_TOKEN@-"])
            .stdin(Stdio::from(file)),
    };
    command.env_remove(TOKEN_FILE_ENV).args([
        "--expand-oauth2-bearer",
        "{{PLANGRAPH_GATEWAY_LOG_TOKEN:trim}}",
    ]);
    Ok(())
}

/// Let curl expand a named environment variable or read its fallback descriptor privately.
pub(super) fn fetch(url: &Url) -> Result<Value, &'static str> {
    let mut command = Command::new("curl");
    command.args([
        "-q",
        "--silent",
        "--fail",
        "--globoff",
        "--proto",
        "=http,https",
        "--noproxy",
        "*",
        "--max-time",
        "5",
        "--write-out",
        "\n%{http_code}",
    ]);
    authenticate(&mut command, std::env::var_os(TOKEN_ENV), credential_file)?;
    let mut child = command
        .arg("--url")
        .arg(url.as_str())
        .env_remove("SSLKEYLOGFILE")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "gateway call-log HTTP client unavailable")?;
    let response = read_response(child.stdout.take().expect("curl stdout was piped"));
    if response.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| "gateway call log unreadable")?;
    let response = response?;
    if status.code() == Some(2) {
        return Err("gateway call-log curl could not expand the credential");
    }
    if !status.success() {
        return Err("gateway call log unreadable");
    }
    decode_response(&response)
}

/// Bound curl's stdout before waiting for the process to finish.
fn read_response(reader: impl Read) -> Result<Vec<u8>, &'static str> {
    let mut response = Vec::new();
    let result = reader
        .take((MAX_BODY + 1) as u64)
        .read_to_end(&mut response);
    if result.is_err() || response.len() > MAX_BODY {
        return Err("gateway call-log response could not be read within its byte limit");
    }
    Ok(response)
}

/// Check the appended HTTP status before interpreting the bounded response body.
fn decode_response(response: &[u8]) -> Result<Value, &'static str> {
    let mut parts = response.rsplitn(2, |byte| *byte == b'\n');
    let status = parts
        .next()
        .and_then(|raw| std::str::from_utf8(raw).ok())
        .and_then(|raw| raw.parse::<u16>().ok());
    if !status.is_some_and(|status| (200..300).contains(&status)) {
        return Err("gateway call log did not return HTTP success");
    }
    serde_json::from_slice(parts.next().unwrap_or_default())
        .map_err(|_| "gateway call log returned invalid JSON")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{io, os::unix::fs::PermissionsExt};

    /// The managed key and endpoint share the config root and reject a relative default.
    #[test]
    fn gateway_credential_paths_follow_config_root_and_expand_home() {
        let home = tempfile::tempdir().unwrap();
        let config = tempfile::tempdir().unwrap();
        assert_eq!(
            credential_path(None, Some(home.path()), config.path()),
            Some(config.path().join("omniroute-mgmt.key"))
        );
        assert_eq!(
            credential_path(
                Some(Path::new("~/manual.key")),
                Some(home.path()),
                config.path()
            ),
            Some(home.path().join("manual.key"))
        );
        assert_eq!(credential_path(None, None, Path::new("plangraph")), None);
        assert_eq!(
            managed_file(Path::new("plangraph"), "omniroute-base-url"),
            None
        );
    }

    /// Curl expands an environment override before considering its private descriptor.
    #[test]
    fn gateway_curl_uses_nonempty_env_then_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("fixture.key");
        std::fs::write(&key, " file-fixture \n").unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(private_file(&key).is_none());
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        let symlink = dir.path().join("alias.key");
        std::os::unix::fs::symlink(&key, &symlink).unwrap();
        assert!(private_file(&symlink).is_none());

        for (token, expected) in [
            (Some(" env-fixture "), "env-fixture"),
            (None, "file-fixture"),
            (Some(""), "file-fixture"),
            (Some("   "), "file-fixture"),
        ] {
            let mut command = Command::new("curl");
            command.args(["-q", "--silent"]);
            authenticate(&mut command, token.map(OsString::from), || {
                assert_eq!(
                    expected, "file-fixture",
                    "override must skip opening the key"
                );
                private_file(&key)
            })
            .unwrap();
            // Exercise real curl expansion and descriptor wiring without a network request.
            let output = command
                .args([
                    "--expand-write-out",
                    "{{PLANGRAPH_GATEWAY_LOG_TOKEN:trim}}",
                    "--url",
                    "file:///dev/null",
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "curl exited {}", output.status);
            assert_eq!(output.stdout, expected.as_bytes());
        }
    }

    /// Reject HTTP redirects and oversized responses before treating output as JSON.
    #[test]
    fn gateway_curl_checks_status_and_response_limit() {
        assert_eq!(decode_response(b"[]\n200"), Ok(serde_json::json!([])));
        for response in [b"[]\n302".as_slice(), b"[]\n500", b"[]\ninvalid"] {
            assert_eq!(
                decode_response(response),
                Err("gateway call log did not return HTTP success")
            );
        }
        assert_eq!(
            decode_response(b"not JSON\n200"),
            Err("gateway call log returned invalid JSON")
        );
        assert_eq!(
            read_response(io::repeat(b'x').take(MAX_BODY as u64))
                .unwrap()
                .len(),
            MAX_BODY
        );
        assert_eq!(
            read_response(io::repeat(b'x').take((MAX_BODY + 1) as u64)),
            Err("gateway call-log response could not be read within its byte limit")
        );
    }
}
