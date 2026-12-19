//! Read the installed host-sync release on every checkout registered for this repository.
use super::ARTIFACT_RECEIPT_ENV;
use crate::deploy_manifest::stamp::object_id;
use pg_worker_core::{
    host_command,
    hosts::{HostEntry, HostRegistry},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

const FLEET_BUDGET: Duration = Duration::from_secs(12);
pub(super) const RECEIPT_NAMES_ENV: &str = "PLANGRAPH_RELEASE_RECEIPT_NAMES";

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
        let names = std::iter::once(host.id.as_str())
            .chain(host.aliases.iter().map(String::as_str))
            .filter(|name| super::rollout::receipt_name(name))
            .collect::<Vec<_>>()
            .join(",");
        let mut command = if local_id == Some(host.id.as_str()) {
            let mut local = Command::new(std::env::current_exe().ok()?);
            local
                .args(["host-sync", "--check-release", root, "--current"])
                .env(ARTIFACT_RECEIPT_ENV, "1")
                .env(RECEIPT_NAMES_ENV, &names);
            local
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
            remote.args([
                "env",
                &format!("{ARTIFACT_RECEIPT_ENV}=1"),
                &format!("{RECEIPT_NAMES_ENV}={names}"),
                "plangraph",
                "host-sync",
                "--check-release",
                &checkout,
                "--current",
            ]);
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
        for key in [
            "process_reader_current",
            "process_reader_artifact_current",
            "rollout_host",
        ] {
            if let Some(value) = result.get(key).filter(|value| !value.is_null()) {
                report[key] = value.clone();
            }
        }
        Some(report)
    })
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

    #[test]
    fn slow_host_does_not_prevent_later_receipt_queries_from_starting() {
        let host = |id| {
            json!({
                "id": id, "aliases": [], "transport": "local", "os": "linux", "state_dir": "/fixture/state",
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
                "repos": {"plangraph": {"root": "/fixture/repo", "worktrees_root": "/fixture/lanes",
                    "remote": "origin", "import_roots": [], "cache_env": {}}}
            })
        };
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
