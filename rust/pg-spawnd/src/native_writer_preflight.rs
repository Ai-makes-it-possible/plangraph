//! Token-free write validation in the admitted native Codex sandbox.
use super::{context, model_args, review, Host, Path};
use pg_worker_core::fast_check_stamp::push_with_receipt::LOCAL_HOOK_DECLINED;
use serde_json::Value;
use std::{process::Command, time::Duration};

enum SandboxInvocation<'a> {
    Turn(Option<&'a str>),
    WriteProbe(&'a Path),
}

impl Host {
    /// The Codex command line and environment of one writer turn: `workspace-write` with network
    /// access and the named writable roots, and only the allowlisted environment.
    pub(super) fn writer_command(
        &self,
        codex: impl AsRef<std::ffi::OsStr>,
        session: Option<&str>,
        directory: &Path,
    ) -> Result<Command, String> {
        self.sandboxed_writer_command(codex, directory, SandboxInvocation::Turn(session))
    }

    /// Construct the resume probe with the same sandbox and leased paths as the model turn.
    fn write_probe_command(&self, codex: &Path) -> Result<Command, String> {
        let directory = self
            .record_path
            .parent()
            .ok_or("record directory missing")?;
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        self.sandboxed_writer_command(codex, directory, SandboxInvocation::WriteProbe(&executable))
    }

    /// Apply the admitted environment and scope to either an exec turn or its sandbox probe.
    fn sandboxed_writer_command(
        &self,
        codex: impl AsRef<std::ffi::OsStr>,
        directory: &Path,
        invocation: SandboxInvocation<'_>,
    ) -> Result<Command, String> {
        let pin = self.cargo_build()?;
        let cargo_target = self.prepare_turn_target(&pin)?;
        let git_dirs = crate::native_writer_sandbox::git_dirs(&self.cwd, Some(&self.tool_path))
            .map_err(|e| e.to_string())?;
        let roots = crate::native_writer_sandbox::writable_roots(
            cargo_target,
            &self.reviews,
            directory,
            &git_dirs,
        );
        let mut command = self.command(codex);
        crate::native_writer_sandbox::apply_env(&mut command, std::env::vars_os(), &self.tool_path);
        command.env(
            "PG_WRITER_PLAN_ITEMS",
            serde_json::to_string(&context::item_keys(&self.brief)).map_err(|e| e.to_string())?,
        );
        if let Some(words) = review::scrub_words() {
            command.env("PLANGRAPH_SCRUB_WORDS", words);
        }

        let settings = pg_worker_core::rust_build::RustBuild::current();
        let running = pg_worker_core::cargo_pool::busy_slots(&pin.primary).unwrap_or(1);
        let jobs = settings.jobs(pg_worker_core::cargo_pool::host_cores(), running);
        settings.apply(&mut command, jobs);
        command
            .env("PLANGRAPH_CARGO_TARGET_DIR", &pin.primary)
            .env("CARGO_TARGET_DIR", cargo_target)
            .env("CARGO_BUILD_BUILD_DIR", cargo_target)
            .current_dir(&self.cwd);
        let sandbox =
            crate::native_writer_sandbox::sandbox_args(&roots).map_err(|e| e.to_string())?;
        let probe = match invocation {
            SandboxInvocation::Turn(session) => {
                command
                    .arg("exec")
                    .arg("--cd")
                    .arg(&self.cwd)
                    .arg("--add-dir")
                    .arg(&git_dirs[1]);
                if let Some(id) = session {
                    command.args(["resume", id]);
                }
                command
                    .arg("--json")
                    .args(model_args(&self.effort))
                    .args(["-c", "approval_policy=never"])
                    .args(sandbox)
                    .arg("-o")
                    .arg(directory.join(if self.lab.enabled {
                        "lab-tmp/native.last"
                    } else {
                        "native.last"
                    }))
                    .arg("-");
                None
            }
            SandboxInvocation::WriteProbe(executable) => {
                command
                    .arg("sandbox")
                    .args(sandbox)
                    .args(["-c", "approval_policy=never", "--"])
                    .arg(executable)
                    .arg("--child-check-writes");
                // The lab grants linked metadata and objects. The shared Git root is read-only.
                for path in git_dirs.iter().skip(usize::from(self.lab.enabled)) {
                    command.arg("git").arg(path);
                }
                command
                    .arg("git")
                    .arg(git_dirs[0].join("objects"))
                    .arg("cargo")
                    .arg(cargo_target);
                if !self.lab.enabled {
                    let uv: Vec<_> = command
                        .get_envs()
                        .filter_map(|(key, value)| match key.to_str() {
                            Some("UV_CACHE_DIR" | "UV_PYTHON_INSTALL_DIR") => {
                                value.map(ToOwned::to_owned)
                            }
                            _ => None,
                        })
                        .collect();
                    for path in uv {
                        command.arg("uv").arg(path);
                    }
                }
                Some(executable)
            }
        };
        if self.lab.enabled {
            return self.lab_writer_command(command, roots, directory, cargo_target, probe);
        }
        Ok(command)
    }
}

/// Use the parent Git process's hook exit to distinguish a local refusal from a lost reply.
pub(super) fn trace_push_failure(trace: &str, failure: String) -> String {
    let events: Vec<Value> = trace
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let Some(session) = events.first().and_then(|event| event["sid"].as_str()) else {
        return failure;
    };
    let events = events.iter().filter(|event| event["sid"] == session);
    let hook = events
        .clone()
        .find(|event| {
            event["event"] == "child_start"
                && event["child_class"] == "hook"
                && event["hook_name"] == "pre-push"
        })
        .and_then(|event| event["child_id"].as_u64());
    if events.clone().any(|event| {
        event["event"] == "exit" && event["code"].as_i64().is_some_and(|code| code != 0)
    }) && hook.is_some_and(|hook| {
        events.clone().any(|event| {
            event["event"] == "child_exit"
                && event["child_id"] == hook
                && event["code"].as_i64().is_some_and(|code| code != 0)
        })
    }) {
        format!("{LOCAL_HOOK_DECLINED}{failure}")
    } else {
        failure
    }
}

/// Probe actual Git and Cargo directories under the same workspace-write policy.
pub(super) fn probe_writes(
    host: &Host,
    codex: &Path,
    capture: &mut impl FnMut(&mut Command, Duration) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
    let mut probe = host
        .write_probe_command(codex)
        .map_err(|error| format!("preflight_write: {error}"))?;
    let output = capture(&mut probe, Duration::from_secs(30))
        .map_err(|error| format!("preflight_write: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr
        .lines()
        .find(|line| line.starts_with("preflight_write:"))
        .unwrap_or("preflight_write: Codex sandbox could not complete the write probe")
        .into())
}

/// Exercise create/remove in each named directory from inside the Codex sandbox.
pub(crate) fn child_check_writes(args: &[String]) -> Result<(), String> {
    let (targets, incomplete) = args.as_chunks::<2>();
    if targets.is_empty() || !incomplete.is_empty() {
        return Err("preflight_write: invalid probe targets".into());
    }
    for [kind, path] in targets {
        if !matches!(kind.as_str(), "git" | "cargo" | "uv") || !Path::new(path).is_absolute() {
            return Err("preflight_write: invalid probe target".into());
        }
        tempfile::Builder::new()
            .prefix(".pg-write-probe-")
            .tempfile_in(path)
            .and_then(tempfile::NamedTempFile::close)
            .map_err(|error| format!("preflight_write: {kind}: {error}"))?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "native_writer_preflight_tests.rs"]
mod preflight_tests;
