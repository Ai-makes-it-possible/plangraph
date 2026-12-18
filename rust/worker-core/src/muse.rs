//! Muse Code discovery, terminal events and stable refusal categories.
use serde_json::Value;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Prefer the service PATH, then check the owner installation under the user's home.
pub fn find_executable(path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    crate::env_check::find_cli("muse", path).or_else(|| {
        let home = home.filter(|path| !path.as_os_str().is_empty())?;
        let user_path = std::env::join_paths([home.join(".local/bin")]).ok()?;
        crate::env_check::find_cli("muse", Some(&user_path))
    })
}

/// Find the Muse CLI for the current host and service environment.
pub fn executable() -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    let home = ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty());
    find_executable(path.as_deref(), home.as_deref().map(Path::new))
}

/// Return the terminal frame; prompt echoes, tool results and text deltas carry no verdict.
fn terminal(log: &str) -> Option<Value> {
    for line in log.lines().rev() {
        match serde_json::from_str::<Value>(line) {
            Ok(frame)
                if frame["payload_type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("run.terminal.")) =>
            {
                return Some(frame);
            }
            Err(_) if line.contains("\"run.terminal.") => return None,
            _ => {}
        }
    }
    None
}

/// Extract the final answer only from a completed Muse run.
pub fn answer(log: &str) -> Option<String> {
    let frame = terminal(log)?;
    (frame["payload_type"] == "run.terminal.completed"
        && frame["payload"]["terminal"] == "completed")
        .then(|| {
            frame["payload"]["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
        })
        .flatten()
}

/// Classify a failed terminal or stderr without copying provider diagnostics into records.
pub fn refusal(stdout: &str, stderr: &str) -> Option<&'static str> {
    let frame = terminal(stdout);
    let payload = frame
        .as_ref()
        .filter(|frame| frame["payload_type"] != "run.terminal.completed")
        .map(|frame| frame["payload"].to_string())
        .unwrap_or_default();
    let diagnostics = format!("{stderr}\n{payload}").to_ascii_lowercase();
    if [
        "429",
        "rate limit",
        "usage limit",
        "quota exhausted",
        "too many requests",
    ]
    .iter()
    .any(|marker| diagnostics.contains(marker))
    {
        Some("muse_usage_limit")
    } else if [
        "401",
        "403",
        "unauthorized",
        "authentication",
        "invalid api key",
        "not signed in",
    ]
    .iter()
    .any(|marker| diagnostics.contains(marker))
    {
        Some("muse_auth_required")
    } else if diagnostics.contains("timed out") || diagnostics.contains("timeout") {
        Some("muse_timeout")
    } else {
        frame
            .filter(|frame| frame["payload_type"] != "run.terminal.completed")
            .map(|_| "muse_terminal_failure")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exercise the actual platform's CLI lookup for both service and user paths.
    #[test]
    fn muse_finds_the_user_install_and_prefers_the_service_path() {
        let home = tempfile::tempdir().unwrap();
        let service_bin = tempfile::tempdir().unwrap();
        let user_bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&user_bin).unwrap();
        let name = if cfg!(windows) { "muse.cmd" } else { "muse" };
        let user_muse = user_bin.join(name);
        let service_muse = service_bin.path().join(name);
        let find = || find_executable(Some(service_bin.path().as_os_str()), Some(home.path()));
        let publish = |path: &Path| {
            #[cfg(unix)]
            crate::executable_test_support::write_executable(path, "");
            #[cfg(not(unix))]
            std::fs::write(path, "").unwrap();
        };
        assert!(find().is_none());

        publish(&user_muse);
        assert_eq!(find(), Some(user_muse));

        publish(&service_muse);
        assert_eq!(find(), Some(service_muse));
    }

    #[test]
    fn muse_refusals_read_provider_errors_and_ignore_verdict_prose() {
        assert_eq!(
            refusal("", "muse: request failed: HTTP 401 Unauthorized"),
            Some("muse_auth_required")
        );
        let limit = r#"{"payload_type":"run.terminal.failed","payload":{"terminal":"failed","reason":"HTTP 429"}}"#;
        assert_eq!(
            refusal(limit, "workspace is untrusted"),
            Some("muse_usage_limit")
        );
        let verdict = r#"{"payload_type":"run.terminal.completed","payload":{"terminal":"completed","text":"The 401 error is fixed.\nVERDICT: PASS"}}"#;
        assert_eq!(refusal(verdict, ""), None);
        assert_eq!(
            answer(&format!(
                "{verdict}\n{{\"payload_type\":\"run.terminal.failed\""
            )),
            None
        );
    }
}
