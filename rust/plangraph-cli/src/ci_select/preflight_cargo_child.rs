//! Run and stage a compiler child while its caller owns the target lease.
use pg_worker_core::{
    cargo_build_target,
    stall::{self, ChildEvent, Opts},
    test_process,
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::{Duration, Instant},
};

use super::{failure, platform, Admission, Outcome, RETRY};
use crate::ci_select::host_facts;

impl Admission {
    /// Stop stale children through the shared process supervisor and record the reap time.
    pub(super) fn compile(
        &mut self,
        command: Command,
        keydir: Option<&Path>,
        pin: &cargo_build_target::Placement,
    ) -> Outcome {
        let remaining = self
            .request
            .deadline
            .saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return failure("child_failed", "Cargo deadline expired before spawn");
        }
        let opts = Opts {
            timeout: Some(remaining),
            grace: Duration::from_millis(250),
            max_output: 32 * 1024 * 1024,
            ..Opts::default()
        };
        let observed = Cell::new((None, None));
        let cleanup = Cell::new(None);
        let stopped = Cell::new(None);
        let next_check = Cell::new(Instant::now());
        if let Some(reason) = self.stop_reason() {
            return failure(reason, "Cargo admission stopped");
        }
        let result = stall::supervise_observed(
            command,
            &opts,
            &|| {
                let now = Instant::now();
                if now >= next_check.get() {
                    next_check.set(now + RETRY);
                    stopped.set(stopped.get().or_else(|| self.stop_reason()));
                }
                stopped.get().is_some() || Instant::now() >= self.request.deadline
            },
            |event| match event {
                ChildEvent::Spawned(pid) => {
                    observed.set((Some(pid), None));
                    self.emit("active", "spawned", Some(pid));
                }
                ChildEvent::Reaped(status) => {
                    observed.set((
                        observed.get().0,
                        Some((platform::now(), signed_exit(status))),
                    ));
                    cleanup.set(test_process::cleanup().err());
                }
            },
        );
        (self.pid, self.exit) = observed.get();
        if let Some(error) = cleanup.into_inner() {
            return failure("child_failed", error);
        }
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                return failure(
                    if self.pid.is_some() {
                        "child_failed"
                    } else {
                        "spawn_failed"
                    },
                    error,
                )
            }
        };
        let output = String::from_utf8_lossy(&result.output);
        let (artifact, text) = self.step.executable().map_or_else(
            || (None, output.clone().into_owned()),
            |name| artifact(&output, name),
        );
        if let Some(reason) = stopped.get().or_else(|| self.stop_reason()) {
            return (
                reason,
                1,
                format!("{text}\nCargo preflight: {reason}\n"),
                None,
            );
        }
        if result.timed_out || result.cancelled {
            let named = host_facts::running(&json!(output)).map_or_else(String::new, |binary| {
                format!(" (running test binary: {binary})")
            });
            return (
                "child_failed",
                1,
                format!("Cargo preflight deadline exceeded{named}\n"),
                None,
            );
        }
        if pin.mount.is_some() {
            if let Err(error) = pin.revalidate() {
                return failure("admission_failed", error);
            }
        }
        let code = self.exit.and_then(|exit| exit.1).unwrap_or(1);
        let Some(executable) = self.step.executable() else {
            return (
                if code == 0 {
                    "completed"
                } else {
                    "child_failed"
                },
                code,
                text,
                None,
            );
        };
        let mut text = text;
        if code != 0 {
            return ("child_failed", code, text, None);
        }
        let staged = artifact
            .ok_or_else(|| {
                io::Error::other(format!("{executable} build reported no usable executable"))
            })
            .and_then(|path| {
                let root = self
                    .request
                    .stage
                    .as_deref()
                    .ok_or_else(|| io::Error::other("preflight staging unavailable"))?;
                stage(&path, root)
            });
        if let Err(error) = staged.as_ref() {
            text.push_str(&format!("{error}\n"));
        }
        if let Some(keydir) = keydir {
            if let Err(error) = refresh_key(keydir) {
                text.push_str(&format!("pg-policy cache timestamp: {error}\n"));
            }
        }
        if let Some(reason) = self.stop_reason() {
            return (
                reason,
                1,
                format!("{text}\nCargo preflight: {reason}\n"),
                None,
            );
        }
        match staged {
            Ok(path) => ("completed", 0, text, Some(path)),
            Err(_) => ("staging_failed", 1, text, None),
        }
    }
}

/// A Windows directory handle needs backup semantics to set its modification time.
fn refresh_key(path: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        options
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .access_mode(FILE_WRITE_ATTRIBUTES);
    }
    options
        .open(path)?
        .set_modified(std::time::SystemTime::now())
}

/// Preserve signed Unix signal outcomes in receipts and CLI results.
fn signed_exit(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status
            .code()
            .or_else(|| status.signal().map(|signal| -signal))
    }
    #[cfg(not(unix))]
    {
        status.code()
    }
}

/// Parse the intended binary and retain human diagnostics from Cargo's JSON stream.
fn artifact(output: &str, executable: &str) -> (Option<PathBuf>, String) {
    let mut path = None;
    let mut text = String::new();
    for line in output.lines().filter(|line| !line.is_empty()) {
        if let Ok(message) = serde_json::from_str::<Value>(line) {
            match message["reason"].as_str() {
                Some("compiler-artifact")
                    if message["target"]["name"] == executable
                        && message["target"]["kind"]
                            .as_array()
                            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "bin")) =>
                {
                    path = message["executable"].as_str().map(PathBuf::from);
                }
                Some("compiler-message") => {
                    if let Some(rendered) = message["message"]["rendered"].as_str() {
                        text.push_str(rendered);
                        text.push('\n');
                    }
                }
                _ => (),
            }
        } else {
            text.push_str(line);
            text.push('\n');
        }
    }
    (path, text)
}

/// Copy a Cargo executable to preflight-owned storage before releasing the target.
fn stage(executable: &Path, root: &Path) -> io::Result<PathBuf> {
    let name = executable
        .file_name()
        .ok_or_else(|| io::Error::other("invalid Cargo executable"))?;
    let mut options = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        options.mode(0o700);
    }
    options.create(root)?;
    let binary = root.join(name);
    fs::copy(executable, &binary)?;
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_stream_only_returns_the_named_binary_and_human_diagnostics() {
        let output = r#"{"reason":"compiler-message","message":{"rendered":"warning: noise"}}
{"reason":"compiler-artifact","target":{"name":"other","kind":["bin"]},"executable":"/wrong"}
{"reason":"compiler-artifact","target":{"name":"pg-policy","kind":["bin"]},"executable":"/right"}
plain line"#;
        let (binary, text) = artifact(output, "pg-policy");
        assert_eq!(binary, Some(PathBuf::from("/right")));
        assert_eq!(text, "warning: noise\nplain line\n");
        assert_eq!(artifact("", "pg-policy"), (None, String::new()));
    }

    #[test]
    fn refreshing_a_policy_key_updates_the_directory_timestamp() {
        let root = tempfile::tempdir().unwrap();
        let before = fs::metadata(root.path()).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        refresh_key(root.path()).unwrap();
        assert!(fs::metadata(root.path()).unwrap().modified().unwrap() > before);
    }
}
