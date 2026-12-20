//! Read management telemetry without materializing the credential in the supervisor.
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::Path,
    process::{Command, Stdio},
};
use url::Url;

pub(super) const TOKEN_ENV: &str = "PLANGRAPH_GATEWAY_LOG_TOKEN";
pub(super) const TOKEN_FILE_ENV: &str = "PLANGRAPH_GATEWAY_LOG_TOKEN_FILE";
const MAX_BODY: usize = 4 * 1024 * 1024;

/// Find the gateway from the operator's environment or the managed host setting.
pub(super) fn configured_endpoint() -> Option<String> {
    for name in ["OMNIROUTE_BASE_URL", "PLANGRAPH_GATEWAY_URL"] {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    let file = regular_file(&crate::prompt::config_root().join("omniroute-base-url"))?;
    let mut text = String::new();
    file.take(8193).read_to_string(&mut text).ok()?;
    (text.len() <= 8192 && !text.trim().is_empty()).then_some(text)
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

/// Hand the HTTP client a descriptor only for an owner-only management credential file.
#[cfg(unix)]
fn credential_file() -> Option<File> {
    use std::os::unix::fs::MetadataExt;
    let path = std::env::var_os(TOKEN_FILE_ENV)
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| Path::new(&home).join(".config/plangraph/omniroute-mgmt.key"))
        })?;
    let file = regular_file(&path)?;
    let metadata = file.metadata().ok()?;
    (metadata.uid() == unsafe { libc::geteuid() }
        && metadata.mode() & 0o777 == 0o600
        && (1..=8192).contains(&metadata.len()))
    .then_some(file)
}

/// Windows uses the environment credential because Unix file mode bits are unavailable.
#[cfg(not(unix))]
fn credential_file() -> Option<File> {
    None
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
    if let Some(file) = credential_file() {
        command
            .args(["--variable", "%PLANGRAPH_GATEWAY_LOG_TOKEN@-"])
            .stdin(Stdio::from(file));
    } else {
        command
            .args(["--variable", "%PLANGRAPH_GATEWAY_LOG_TOKEN"])
            .stdin(Stdio::null());
    }
    let mut child = command
        .args([
            "--expand-oauth2-bearer",
            "{{PLANGRAPH_GATEWAY_LOG_TOKEN:trim}}",
            "--url",
        ])
        .arg(url.as_str())
        .env_remove("SSLKEYLOGFILE")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "gateway call-log HTTP client unavailable")?;
    let mut response = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("curl stdout was piped")
        .take((MAX_BODY + 1) as u64)
        .read_to_end(&mut response);
    if read.is_err() || response.len() > MAX_BODY {
        let _ = child.kill();
        let _ = child.wait();
        return Err("gateway call-log response could not be read within its byte limit");
    }
    let status = child.wait().map_err(|_| "gateway call log unreadable")?;
    if status.code() == Some(2) {
        return Err("gateway log credential unavailable or curl lacks variable support");
    }
    if !status.success() {
        return Err("gateway call log unreadable");
    }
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
