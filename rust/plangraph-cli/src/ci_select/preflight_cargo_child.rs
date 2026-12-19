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
        let timeout = self.timeout();
        let opts = Opts {
            timeout: Some(Duration::from_secs_f64(timeout)),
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
                    stopped.set(self.stop_reason());
                }
                stopped.get().is_some()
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
        if let Some(reason) = stopped.get().or_else(|| self.stop_reason()) {
            return (
                reason,
                1,
                format!("{output}\nCargo preflight: {reason}\n"),
                None,
            );
        }
        if result.timed_out {
            let named = host_facts::running(&json!(output)).map_or_else(String::new, |binary| {
                format!(" (running test binary: {binary})")
            });
            return (
                "child_failed",
                1,
                format!("check exceeded {timeout} second timeout{named}\n"),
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
            let mut hangs = String::new();
            if self
                .request
                .command
                .starts_with(&["cargo".into(), "nextest".into(), "run".into()])
            {
                for (binary, test) in host_facts::hangs(&json!(output)) {
                    hangs.push_str(&format!("HUNG {binary}::{test}\n"));
                }
            }
            return (
                if code == 0 {
                    "completed"
                } else {
                    "child_failed"
                },
                code,
                hangs + &output,
                None,
            );
        };
        let (artifact, mut text) = artifact(&output, executable);
        if code != 0 {
            return ("child_failed", code, text, None);
        }
        let staged = artifact
            .ok_or_else(|| {
                io::Error::other(format!("{executable} build reported no usable executable"))
            })
            .and_then(|path| stage(&path, &self.binding.stage));
        if let Err(error) = staged.as_ref() {
            text.push_str(&format!("{error}\n"));
        }
        if let Some(keydir) = keydir {
            let _ = fs::File::open(keydir)
                .and_then(|dir| dir.set_modified(std::time::SystemTime::now()));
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

    /// Apply the preflight build or test timeout policy using the existing host facts.
    fn timeout(&self) -> f64 {
        let (load, cores) = host_facts::load();
        let bins = if matches!(self.request.command[1].as_str(), "test" | "nextest") {
            host_facts::binaries(&json!([&self.request.command]), &self.request.cwd)
        } else {
            0
        };
        host_facts::rust_bound(bins as f64, load, cores as f64, 600.0, 3600.0)
    }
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
    let dir = tempfile::tempdir_in(root)?;
    let name = executable
        .file_name()
        .ok_or_else(|| io::Error::other("invalid Cargo executable"))?;
    fs::copy(executable, dir.path().join(name))?;
    Ok(dir.keep().join(name))
}
