//! Token-free write validation in the admitted native Codex sandbox.
use super::{Host, Path};
use pg_worker_core::fast_check_stamp::push_with_receipt::LOCAL_HOOK_DECLINED;
use serde_json::{json, Value};
use std::{process::Command, time::Duration};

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

/// Identify the admitted directory and both Git metadata roots across a resume.
pub(super) fn publication_worktree(host: &Host) -> Result<Vec<Value>, String> {
    let mut dirs = crate::native_writer_sandbox::git_dirs(&host.cwd, Some(&host.tool_path))
        .map_err(|error| error.to_string())?;
    dirs.push(host.cwd.clone());
    dirs.into_iter()
        .map(|directory| {
            let path = directory
                .canonicalize()
                .map_err(|error| error.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let metadata = path.metadata().map_err(|error| error.to_string())?;
                Ok(json!([path, metadata.dev(), metadata.ino()]))
            }
            #[cfg(not(unix))]
            Ok(json!([path]))
        })
        .collect()
}

/// Probe actual Git and Cargo directories under the same workspace-write policy.
pub(super) fn probe_writes(
    host: &Host,
    codex: &Path,
    writer: &Command,
    capture: &mut impl FnMut(&mut Command, Duration) -> std::io::Result<std::process::Output>,
) -> Result<(), String> {
    let git_dirs = crate::native_writer_sandbox::git_dirs(&host.cwd, Some(&host.tool_path))
        .map_err(|error| format!("preflight_write: git: {error}"))?;
    let mut probe = host.command(codex);
    probe
        .env_clear()
        .envs(
            writer
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .current_dir(&host.cwd)
        .arg("sandbox");
    for flag in writer
        .get_args()
        .filter(|arg| arg.to_string_lossy().starts_with("sandbox_"))
    {
        probe.arg("-c").arg(flag);
    }
    let executable =
        std::env::current_exe().map_err(|error| format!("preflight_write: {error}"))?;
    probe
        .args(["-c", "approval_policy=never", "--"])
        .arg(executable)
        .arg("--child-check-writes");
    for path in git_dirs
        .iter()
        .cloned()
        .chain(std::iter::once(git_dirs[0].join("objects")))
    {
        probe.arg("git").arg(path);
    }
    let mut cargo = false;
    for (name, value) in writer.get_envs() {
        let Some(path) = value else {
            continue;
        };
        if name == "CARGO_TARGET_DIR" {
            cargo = true;
            probe.arg("cargo").arg(path);
        } else if name == "UV_CACHE_DIR" || name == "UV_PYTHON_INSTALL_DIR" {
            probe.arg("uv").arg(path);
        }
    }
    if !cargo {
        return Err("preflight_write: cargo target missing from writer environment".into());
    }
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
