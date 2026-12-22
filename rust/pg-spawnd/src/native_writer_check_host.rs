//! Dispatch the writer's shared checks and transport their exact-head receipt.
use super::{output, Host, Path, Value, PIN_ENV};
use pg_worker_core::fast_check_stamp::refusal::Refusal;
use serde_json::json;
use std::{
    process::{Command, ExitStatus, Output},
    time::Duration,
};

/// Interpret the check exit code reported by host-run when it wraps a remote failure.
pub(crate) fn shared_check_error(
    status: &ExitStatus,
    remote_stdout: Option<&str>,
    output: &str,
) -> Option<String> {
    if status.success() {
        return None;
    }
    let remote_code = remote_stdout
        .filter(|_| status.code() == Some(1))
        .and_then(host_run_code);
    let refusal = remote_code
        .or(status.code())
        .and_then(|code| Refusal::from_process(code, output));
    Some(refusal.map_or_else(
        || format!("plangraph fast-checks failed ({status}):\n{output}"),
        |reason| reason.diagnostic(output),
    ))
}

/// A completed single-command host-run appends its exit code and completion summary.
fn host_run_code(stdout: &str) -> Option<i32> {
    let mut lines = stdout.trim_end().lines().rev();
    lines
        .next()?
        .strip_prefix("host-run done commands=1 failed=")?
        .parse::<u32>()
        .ok()?;
    lines.find_map(|line| line.strip_prefix("== rc=")?.parse().ok())
}

/// Run the writer check in a bounded process group while keeping its Cargo environment.
pub(crate) fn run_local_check(
    command: &mut Command,
    budget: Duration,
    log: &str,
    log_path: &Path,
) -> Result<Output, String> {
    // Keep the owned-worktree queue wait small relative to the execution budget.
    command.env("PG_FAST_CHECK_SLOT_WAIT_S", "60");
    pg_worker_core::host_command::capture_task(command, budget).map_err(|error| {
        let failure = if error.kind() == std::io::ErrorKind::TimedOut {
            Refusal::CheckDeadline.diagnostic(format_args!(
                "local fast checks exceeded their {}s budget: {error}",
                budget.as_secs()
            ))
        } else {
            format!("local fast checks: {error}")
        };
        let diagnostic = format!("{log}== plangraph fast-checks --owned-worktree\n{failure}\n");
        match pg_worker_core::run::record_io::atomic_write_private(log_path, diagnostic.as_bytes())
        {
            Ok(()) => failure,
            Err(error) => format!("{failure}\ncheck log unavailable: {error}"),
        }
    })
}

impl Host {
    /// Resolve the registered repository before querying the shared placement policy.
    pub(super) fn choose_check_host(
        &self,
        writer: &str,
        exclude: Option<&str>,
    ) -> Result<Value, String> {
        let path = crate::worker_liveness::registry_path()?;
        self.choose_check_host_from(writer, exclude, &path)
    }

    /// Query the fleet policy using the same registry for validation and dispatch.
    fn choose_check_host_from(
        &self,
        writer: &str,
        exclude: Option<&str>,
        path: &Path,
    ) -> Result<Value, String> {
        let registry =
            pg_worker_core::hosts::HostRegistry::load(path).map_err(|error| error.to_string())?;
        let local = registry.self_host();
        if registry
            .resolve(writer)
            .is_none_or(|host| host.id != local.id)
        {
            return Err("writer host does not match the local fleet registry".into());
        }
        let checkout = self
            .repo
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let (repo, _) = local
            .repos
            .iter()
            .find(|(_, entry)| {
                Path::new(&entry.root)
                    .canonicalize()
                    .is_ok_and(|root| root == checkout)
            })
            .ok_or("writer repository is not in the fleet registry")?;
        let mut command = self.command("plangraph");
        command
            .args(["fast-checks", "--dispatch", "--registry"])
            .arg(path)
            .args(["--repo", repo, "--writer-state"])
            .arg(&self.state)
            .current_dir(&self.cwd);
        if let Some(exclude) = exclude {
            command.args(["--exclude-host", exclude]);
        }
        self.apply_cargo_target(&mut command)?;
        let decision = output(&mut command)?;
        let decision: Value = serde_json::from_str(&decision).map_err(|error| error.to_string())?;
        let host = decision["host"]
            .as_str()
            .and_then(|id| registry.resolve(id))
            .ok_or("placement selected an unknown host")?;
        if exclude
            .and_then(|name| registry.resolve(name))
            .is_some_and(|excluded| excluded.id == host.id)
        {
            return Err("placement selected the excluded host".into());
        }
        let reason = decision["reason"]
            .as_str()
            .ok_or("placement reason missing")?;
        let remote = (host.id != local.id).then_some(host.id.as_str());
        Ok(json!({"host":host.id, "reason":reason, "remote":remote}))
    }

    /// Keep the worker as fallback when fleet placement cannot make a decision.
    pub(super) fn check_placement(&self, record: &Value) -> Value {
        let writer = record["host"].as_str().unwrap_or("local");
        self.choose_check_host(writer, None).unwrap_or_else(|error| {
            json!({"host":writer, "reason":format!("writer fallback: {error}"), "remote":null})
        })
    }

    /// Run the shared checks on the chosen host, then export only a passing receipt.
    pub(super) fn remote_fast_checks(
        &self,
        host: &str,
        head: &str,
        previous: Option<&str>,
    ) -> Result<Output, String> {
        let base = self.git(&["rev-parse", "--verify", "refs/remotes/origin/main"])?;
        let writer_base = self.git(&["rev-parse", "--verify", &self.base_pin()])?;
        let oid = |value: &str| {
            matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
        };
        if !oid(head) || !oid(&base) || !oid(&writer_base) {
            return Err("host-run fast checks require full commit IDs".into());
        }
        let previous = previous.unwrap_or("[]").replace('\'', "'\\''");
        let remote_command = format!(
            "test \"$(git rev-parse HEAD)\" = {head} && PG_FAST_CHECK_PREVIOUS_RED='{previous}' PLANGRAPH_CARGO_TARGET_DIR=\"$CARGO_TARGET_DIR\" plangraph fast-checks --owned-worktree --retry-unchanged --retry-base {writer_base} --base {base} && plangraph fast-checks --export-stamp {head}"
        );
        let run_key = format!("{}-{}-{}", self.run_id, &head[..12], std::process::id());
        self.command("plangraph")
            .args([
                "host-run",
                "--host",
                host,
                "--run-key",
                &run_key,
                "--full-output",
            ])
            .arg(&self.cwd)
            .arg(remote_command)
            .env_remove(PIN_ENV)
            .env_remove("CARGO_BUILD_BUILD_DIR")
            .output()
            .map_err(|error| error.to_string())
    }
}

/// Decode the single receipt line without accepting an output for any other head.
pub(super) fn transported_receipt(stdout: &str, head: &str) -> Result<String, String> {
    let mut rows = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("PG_FAST_CHECK_RECEIPT "));
    let encoded = rows
        .next()
        .ok_or("remote fast checks returned no receipt")?;
    if rows.next().is_some() {
        return Err("remote fast checks returned multiple receipts".into());
    }
    let receipt: String = serde_json::from_str(encoded).map_err(|error| error.to_string())?;
    if !receipt.starts_with(&format!("head {head}\n"))
        || !pg_worker_core::fast_check_stamp::text_is_green(&receipt, head)
    {
        return Err(format!("invalid remote receipt for {head}"));
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replacement dispatch carries the exclusion and propagates an empty eligible set.
    #[cfg(unix)]
    #[test]
    fn check_host_replacement_passes_exclusion_to_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let (mut host, repo, _) = super::super::sandbox_tests::fixture_host(&dir);
        let registry = dir.path().join("hosts.json");
        let writer = json!({
            "id":"fixture-writer", "class":"restricted", "aliases":[], "transport":"local",
            "os":"linux", "state_dir":dir.path(), "roles":[], "session_mb":1,
            "caps":{"max_runs":4,"max_writers":2,"max_seats":2,"max_sessions":5,"mem_floor_mb":6144},
            "warmup":{"warmup_s":1,"ramp_mb":{}},
            "repos":{"fixture":{"root":repo,"worktrees_root":dir.path(),"remote":"origin","import_roots":[],"cache_env":{}}}
        });
        let mut remote = writer.clone();
        remote["id"] = json!("fixture-remote");
        remote["transport"] = json!("ssh");
        remote["remote_placement"] = json!(true);
        std::fs::write(
            &registry,
            json!({"version":1,"self":"fixture-writer","hosts":[writer,remote]}).to_string(),
        )
        .unwrap();
        pg_worker_core::executable_test_support::write_script(dir.path(), "plangraph", concat!(
            "#!/bin/sh\ncase \" $* \" in\n",
            "  *' --exclude-host fixture-remote '*) echo 'no eligible host for fast checks' >&2; exit 1;;\n",
            "  *) echo '{\"host\":\"fixture-writer\",\"reason\":\"writer fallback\"}';;\nesac\n"
        ));
        host.tool_path = std::env::join_paths(
            std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&host.tool_path)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        let error = host
            .choose_check_host_from("fixture-writer", Some("fixture-remote"), &registry)
            .unwrap_err();
        assert!(
            error.contains("no eligible host for fast checks"),
            "{error}"
        );
    }

    /// Bound a local check even when the subprocess stops making progress.
    #[cfg(target_os = "linux")]
    #[test]
    fn local_fast_check_exits_when_the_writer_budget_expires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("check.log");
        let error = run_local_check(
            Command::new("sh").args(["-c", "printf 'fixture output\\n'; sleep 5"]),
            Duration::from_millis(250),
            "fixture gates\n",
            &path,
        )
        .unwrap_err();
        assert_eq!(Refusal::classify(&error), Some(Refusal::CheckDeadline));
        assert!(
            !crate::native_writer::wait::check_capacity(&error),
            "{error}"
        );
        let log = std::fs::read_to_string(path).unwrap();
        assert!(
            log.contains("fixture gates") && log.contains(&error),
            "{log}"
        );
        assert!(log.contains("fixture output"), "{log}");
    }

    /// An imported receipt must be green and must cover the head the writer will publish.
    #[test]
    fn transported_fast_check_receipt_rejects_another_head() {
        let head = "a".repeat(40);
        let other = "b".repeat(40);
        let check = pg_worker_core::fast_check_stamp::Check {
            label: "fmt".into(),
            rc: 0,
            seconds: 0.0,
        };
        let receipt = pg_worker_core::fast_check_stamp::render(&head, &[check]);
        let output = format!(
            "host output\nPG_FAST_CHECK_RECEIPT {}\n",
            serde_json::to_string(&receipt).unwrap()
        );
        assert_eq!(transported_receipt(&output, &head).unwrap(), receipt);
        assert!(transported_receipt(&output, &other).is_err());
    }

    /// Both retryable exit statuses keep their retry disposition.
    #[cfg(unix)]
    #[test]
    fn busy_exit_maps_to_fast_checks_busy_and_other_exits_to_failed() {
        use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

        let error =
            |code| shared_check_error(&ExitStatus::from_raw(code << 8), None, "fixture stderr");
        assert_eq!(
            error(75).as_deref(),
            Some("fast_checks_busy: fixture stderr")
        );
        assert_eq!(
            error(pg_worker_core::fast_check_stamp::HOST_BUSY_EXIT).as_deref(),
            Some("host_busy: fixture stderr")
        );
        let wrapper = ExitStatus::from_raw(1 << 8);
        assert_eq!(
            shared_check_error(
                &wrapper,
                Some("== rc=76\nhost-run done commands=1 failed=1"),
                "fixture stderr"
            )
            .as_deref(),
            Some("host_busy: fixture stderr")
        );
        assert_eq!(
            shared_check_error(
                &wrapper,
                Some("fast-checks: host_busy: affected tests timed out\n== rc=76\nhost-run done commands=1 failed=1"),
                "fixture stderr",
            )
            .as_deref(),
            Some("host_busy: fixture stderr")
        );
        let failed = error(1).unwrap();
        assert!(
            failed.starts_with("plangraph fast-checks failed ("),
            "{failed}"
        );
        assert!(failed.ends_with("fixture stderr"), "{failed}");
        let incomplete = shared_check_error(&wrapper, Some("== rc=76"), "fixture stderr").unwrap();
        assert!(
            incomplete.starts_with("plangraph fast-checks failed"),
            "{incomplete}"
        );
        assert_eq!(error(0), None);
    }

    /// The remote host-run wrapper reports a loaded-host timeout through its status line.
    #[cfg(unix)]
    #[test]
    fn remote_host_busy_uses_the_reported_check_exit() {
        let directory = tempfile::tempdir().unwrap();
        let (mut host, _, _) = super::super::sandbox_tests::fixture_host(&directory);
        let head = host.git(&["rev-parse", "HEAD"]).unwrap();
        host.git(&["update-ref", "refs/remotes/origin/main", &head])
            .unwrap();
        host.git(&["update-ref", &host.base_pin(), &head]).unwrap();
        std::fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
        pg_worker_core::executable_test_support::write_script(
            directory.path(),
            "plangraph",
            "#!/bin/sh\nprintf '== rc=76\\nhost-run done commands=1 failed=1\\n'\nexit 1\n",
        );
        host.tool_path = std::env::join_paths(
            std::iter::once(directory.path().to_path_buf())
                .chain(std::env::split_paths(&host.tool_path)),
        )
        .unwrap()
        .into_string()
        .unwrap();
        let error = host
            .fast_checks_with_scrub_at(&head, None, &json!({"remote":"fixture"}))
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("host_busy:"), "{error}");
    }
}
