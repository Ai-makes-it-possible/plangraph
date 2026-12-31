//! Read the installed host-sync release on every checkout registered for this repository.
use super::{executable, ARTIFACT_RECEIPT_ENV};
use crate::deploy_manifest::stamp::object_id;
use crate::host_sync::{is_executable, resolve_bin_dir, Env, Options};
use pg_worker_core::{
    host_command,
    hosts::{HostEntry, HostRegistry},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const FLEET_BUDGET: Duration = Duration::from_secs(12);
const PROGRAM: &str = "plangraph";

/// Print the fleet readback, preserving unavailable hosts as null entries.
pub(in crate::host_sync) fn run(args: &[OsString]) -> i32 {
    let [path] = args else {
        eprintln!("usage: host-sync --release-receipts REGISTRY");
        return 2;
    };
    let gathered = match read(Path::new(path), FLEET_BUDGET) {
        Ok(gathered) => gathered,
        Err(error) => {
            eprintln!("release host registry: {error}");
            return 1;
        }
    };
    println!("{}", json!(gathered));
    0
}

/// Verify one current receipt per registered checkout under one shared deadline.
pub(crate) fn read(
    path: &Path,
    allowance: Duration,
) -> Result<BTreeMap<String, Option<Value>>, String> {
    let deadline = Instant::now() + allowance.min(FLEET_BUDGET);
    let registry = HostRegistry::load(path).map_err(|error| error.to_string())?;
    Ok(collect(&registry, deadline)
        .into_iter()
        .map(|(host, report)| (host.to_owned(), report))
        .collect())
}

/// Read each registered checkout through the same host-sync verification command.
fn collect(registry: &HostRegistry, deadline: Instant) -> BTreeMap<&str, Option<Value>> {
    let local_id = registry
        .resolve(&registry.self_host)
        .map(|host| host.id.as_str());
    collect_with(registry, |host, root| {
        let mut command = if local_id == Some(host.id.as_str()) {
            local_receipt_command(host, root)?
        } else {
            let mut remote = host_command::ssh(&host.ssh_route()?).ok()?;
            let checkout = if let Some(distro) = &host.wsl_distro {
                // Windows SSH joins argv, so only a plain checkout path can cross it.
                if !root
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
                {
                    return None;
                }
                remote.args(
                    host_command::wsl_exec(distro, host.env.get("PATH").map(String::as_str))
                        .ok()?,
                );
                root.to_owned()
            } else {
                format!("'{}'", root.replace('\'', "'\\''"))
            };
            remote
                .args(["env", &format!("{ARTIFACT_RECEIPT_ENV}=1"), PROGRAM])
                .args(receipt_args(&checkout));
            remote
        };
        let bytes = host_command::output_before(&mut command, FLEET_BUDGET, Some(deadline)).ok()?;
        let result: Value = serde_json::from_slice(&bytes).ok()?;
        let build = result["build_head"].as_str().filter(|sha| object_id(sha))?;
        // Older hosts only attest the build. A bare checkout advance never attests a new revision.
        let revision = match result.get("activated_head") {
            Some(head) => head.as_str().filter(|sha| object_id(sha))?,
            None => build,
        };
        let binaries = result["binaries"]
            .as_object()
            .filter(|binaries| !binaries.is_empty())?;
        if result["status"] != "current"
            || result["schema"] != 1
            || !binaries.values().all(|digest| {
                digest
                    .as_str()
                    .is_some_and(|digest| digest.len() == 64 && object_id(digest))
            })
        {
            return None;
        }
        let mut report = json!({"revision": revision, "binaries": binaries});
        if let (Some(stamp), Some(boot)) = (
            result["installed_at_ms"].as_u64(),
            result["activation_boot"]
                .as_str()
                .filter(|boot| !boot.is_empty()),
        ) {
            report["activation"] = json!(pg_worker_core::run::chain_record_pick::content_digest(
                json!([binaries, stamp, boot])
            ));
        }
        for key in ["process_reader_current", "process_reader_artifact_current"] {
            if let Some(current) = result[key].as_bool() {
                report[key] = json!(current);
            }
        }
        if result["unit_health"].is_object() {
            report["unit_health"] = result["unit_health"].clone();
        }
        Some(report)
    })
}

/// Resolve the installed executable even when the collector runs inside Keeper.
fn local_receipt_command(host: &HostEntry, root: &str) -> Option<Command> {
    let env = Env::from_process();
    let path = host.env.get("PATH").map(OsStr::new).or(env.path.as_deref());
    let release_bin = resolve_bin_dir(&Options::default(), &env).ok();
    let executable = executable(PROGRAM);
    let binary = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(release_bin)
        .map(|dir| dir.join(&executable))
        .find(|binary| is_executable(binary))?;
    let mut command = Command::new(binary);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command
        .args(receipt_args(root))
        .env(ARTIFACT_RECEIPT_ENV, "1");
    Some(command)
}

/// Use the same current-release arguments on every registered host.
fn receipt_args(root: &str) -> [&str; 4] {
    ["host-sync", "--check-release", root, "--current"]
}

/// Start each host query before waiting so all share the same fleet window.
fn collect_with(
    registry: &HostRegistry,
    query: impl Fn(&HostEntry, &str) -> Option<Value> + Sync,
) -> BTreeMap<&str, Option<Value>> {
    std::thread::scope(|scope| {
        let query = &query;
        let jobs: Vec<_> = registry
            .hosts
            .iter()
            .filter_map(|host| {
                let root = &host.repos.get("plangraph")?.root;
                let job =
                    std::thread::Builder::new().spawn_scoped(scope, move || query(host, root));
                Some((host.id.as_str(), job))
            })
            .collect();
        jobs.into_iter()
            .map(|(id, job)| (id, job.ok().and_then(|job| job.join().ok()).flatten()))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Keeper interpreter and Rust test harness both need an installed client.
    #[cfg(unix)]
    #[test]
    fn local_receipt_uses_the_registry_path_from_a_non_cli_process() {
        let bin = tempfile::tempdir().unwrap();
        let revision = "a".repeat(40);
        let digest = "b".repeat(64);
        let receipt = json!({
            "status": "current", "schema": 1, "build_head": revision,
            "binaries": {"plangraph": digest},
        });
        pg_worker_core::executable_test_support::write_executable(
            bin.path().join("plangraph"),
            format!("#!/bin/sh\n[ \"$*\" = 'host-sync --check-release /fixture/repo --current' ] || exit 2\n[ \"${ARTIFACT_RECEIPT_ENV}\" = 1 ] || exit 2\nprintf '%s\\n' '{receipt}'\n"),
        );
        let mut entry = host("local");
        entry["env"] = json!({"PATH": bin.path()});
        let registry = serde_json::from_value(json!({
            "version": 1, "self": "local", "hosts": [entry],
        }))
        .unwrap();
        let result = collect(&registry, Instant::now() + Duration::from_secs(2));
        assert_eq!(
            result["local"],
            Some(json!({
                "revision": revision, "binaries": {"plangraph": digest},
            }))
        );
    }

    /// Keeper proves units from the health each host reports beside its binaries.
    #[cfg(unix)]
    #[test]
    fn the_fleet_read_keeps_the_unit_health_a_host_reports() {
        let bin = tempfile::tempdir().unwrap();
        let health = json!({"job.service": {"failed": true}});
        let receipt = json!({"status": "current", "schema": 1, "build_head": "a".repeat(40),
            "binaries": {"plangraph": "b".repeat(64)}, "unit_health": health});
        pg_worker_core::executable_test_support::write_executable(
            bin.path().join("plangraph"),
            format!("#!/bin/sh\nprintf '%s\\n' '{receipt}'\n"),
        );
        let mut entry = host("local");
        entry["env"] = json!({"PATH": bin.path()});
        let registry =
            serde_json::from_value(json!({"version": 1, "self": "local", "hosts": [entry]}))
                .unwrap();
        let result = collect(&registry, Instant::now() + Duration::from_secs(2));
        assert_eq!(result["local"].as_ref().unwrap()["unit_health"], health);
    }

    /// A newer coverage revision preserves the same install identity until the host reboots.
    #[cfg(unix)]
    #[test]
    fn fleet_coverage_and_activation_have_separate_identities() {
        let bin = tempfile::tempdir().unwrap();
        let mut entry = host("local");
        entry["env"] = json!({"PATH": bin.path()});
        let registry =
            serde_json::from_value(json!({"version": 1, "self": "local", "hosts": [entry]}))
                .unwrap();
        let read = |head: &str, boot: &str| {
            let wire = json!({"status":"current","schema":1,"build_head":"a".repeat(40),
                "activated_head":head, "activation_boot":boot,"installed_at_ms":1,
                "binaries":{"plangraph":"b".repeat(64)}});
            pg_worker_core::executable_test_support::write_executable(
                bin.path().join("plangraph"),
                format!("#!/bin/sh\nprintf '%s\\n' '{wire}'\n"),
            );
            collect(&registry, Instant::now() + Duration::from_secs(2))
                .remove("local")
                .flatten()
                .unwrap()
        };
        let first = read(&"a".repeat(40), "before");
        let docs = read(&"c".repeat(40), "before");
        let reboot = read(&"c".repeat(40), "after");
        assert_ne!(first["revision"], docs["revision"]);
        assert_eq!(first["activation"], docs["activation"]);
        assert_ne!(docs["activation"], reboot["activation"]);
    }

    /// A fixture checkout in the fleet registry.
    fn host(id: &str) -> Value {
        json!({
            "id": id, "aliases": [], "transport": "local", "os": "linux", "state_dir": "/fixture/state",
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
            "repos": {"plangraph": {"root": "/fixture/repo", "worktrees_root": "/fixture/lanes",
                "remote": "origin", "import_roots": [], "cache_env": {}}}
        })
    }

    /// One slow receipt does not keep a healthy host from starting.
    #[test]
    fn slow_host_does_not_prevent_later_receipt_queries_from_starting() {
        let registry = serde_json::from_value(json!({"version":1, "self":"first",
            "hosts":[host("first"), host("second")]}))
        .unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let receive = std::sync::Mutex::new(receive);
        let reports = collect_with(&registry, |host, _| {
            if host.id == "first" {
                receive
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(1))
                    .ok()?;
            } else {
                send.send(()).unwrap();
            }
            Some(json!("current"))
        });
        assert_eq!(reports["first"], Some(json!("current")));
        assert_eq!(reports["second"], Some(json!("current")));
    }
}
