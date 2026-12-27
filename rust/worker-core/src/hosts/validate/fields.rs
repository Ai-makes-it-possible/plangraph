use super::*;

/// Report the host or repository containing an unrecognized registry key.
pub(in crate::hosts) fn validate_fields(value: &serde_json::Value) -> Result<(), HostsError> {
    fn check(
        value: &serde_json::Value,
        kind: &str,
        host: &str,
        repo: &str,
    ) -> Result<(), HostsError> {
        let allowed: &[&str] = match kind {
            "registry" => &["version", "self", "hosts", "public_repos"],
            "host" => &[
                "id",
                "class",
                "aliases",
                "transport",
                "ssh_target",
                "wsl_distro",
                "placement_fallback",
                "orchestration_only",
                "writer_places",
                "remote_placement",
                "env",
                "os",
                "state_dir",
                "caps",
                "warmup",
                "session_mb",
                "roles",
                "repos",
                "serves",
            ],
            "caps" => &[
                "max_runs",
                "max_writers",
                "max_seats",
                "max_sessions",
                "mem_floor_mb",
                "max_load_per_core",
                "min_free_gb",
            ],
            "warmup" => &["warmup_s", "ramp_mb"],
            "repo" => &[
                "root",
                "live_dir",
                "health_checks",
                "worktrees_root",
                "remote",
                "python",
                "import_roots",
                "cache_env",
            ],
            _ => unreachable!(),
        };
        if let Some(object) = value.as_object() {
            for key in object.keys() {
                if !allowed.contains(&key.as_str()) {
                    return Err(HostsError::UnknownField(v(
                        host,
                        repo,
                        key,
                        "unknown field",
                    )));
                }
            }
        }
        Ok(())
    }
    check(value, "registry", "-", "-")?;
    if let Some(hosts) = value["hosts"].as_array() {
        for host in hosts {
            let id = host["id"].as_str().unwrap_or("-");
            check(host, "host", id, "-")?;
            check(&host["caps"], "caps", id, "-")?;
            check(&host["warmup"], "warmup", id, "-")?;
            if let Some(repos) = host["repos"].as_object() {
                for (repo, entry) in repos {
                    check(entry, "repo", id, repo)?;
                }
            }
        }
    }
    Ok(())
}
