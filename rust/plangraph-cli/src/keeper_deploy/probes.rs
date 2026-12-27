//! Read the live Keeper and exercise the deployment smoke probes.
use super::*;
impl Deploy {
    /// Require an all-project live read before restarting a Keeper that serves claims.
    pub(super) fn require_idle(&self, checkout: &Path) -> Result<(), String> {
        let read = |verb| {
            let mut command = Command::new(&self.client);
            command.current_dir(checkout).args([
                "keeper",
                "--as",
                &self.close_role,
                verb,
                "--json",
            ]);
            let step = format!("Keeper restart {verb}");
            let output = if verb == "snapshot" {
                host_command::capture_with_stdout_limit(
                    &mut command,
                    STEP_LIMIT,
                    SNAPSHOT_STDOUT_LIMIT,
                )
            } else {
                host_command::capture(&mut command, STEP_LIMIT)
            };
            let output = checked_output(output, &step)?;
            // The snapshot CLI reports its offline fallback on stderr.
            if !output.stderr.is_empty() {
                return Err(format!("{step}: cannot verify a live response"));
            }
            serde_json::from_slice::<Value>(&output.stdout)
                .map_err(|_| format!("{step}: invalid response"))
        };
        let identity = read("whoami")?;
        if !matches!(identity["role"].as_str(), Some("router" | "system"))
            || identity["projects"] != serde_json::json!([])
        {
            return Err("Keeper restart requires an unscoped router or system reader".into());
        }
        let snapshot = read("snapshot")?;
        if !snapshot["head_seq"].is_u64() || snapshot.get("filter").is_some() {
            return Err("Keeper restart requires a complete snapshot".into());
        }
        let items = snapshot["items"]
            .as_array()
            .ok_or("Keeper restart snapshot omitted items")?;
        let now = chrono::Utc::now();
        for item in items {
            let state = item["state"]
                .as_str()
                .ok_or("Keeper restart snapshot omitted item state")?;
            if state == "claimed"
                && item["lease_until"]
                    .as_str()
                    .and_then(|lease| chrono::DateTime::parse_from_rfc3339(lease).ok())
                    .is_none_or(|lease| lease > now)
            {
                return Err("Keeper restart held while there are live claims".into());
            }
        }
        Ok(())
    }

    /// Exercise a real claim/release, the origin decisions source, and the dry-run Keeper route.
    pub(super) fn smoke(&self, deadline: Instant) -> Result<(), String> {
        let client = |role: &str| {
            let mut command = Command::new(&self.client);
            command
                .current_dir(&self.checkout)
                .args(["keeper", "--as", role]);
            command
        };
        let probe = |command: &mut Command, step| {
            checked(
                command,
                deadline.saturating_duration_since(Instant::now()),
                step,
            )
        };
        probe(
            client(&self.claim_role).args(["claim", &self.probe_item, "--lease", "2m"]),
            "claim probe",
        )?;
        probe(
            client(&self.claim_role).args(["release", &self.probe_item]),
            "release probe",
        )?;
        let repo = self.decisions_repo.as_deref().unwrap_or(&self.checkout);
        probe(
            Command::new("git").current_dir(repo).args([
                "fetch",
                "--no-tags",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ]),
            "fetch origin decisions",
        )?;
        let origin = format!("refs/remotes/origin/main:{}", self.decisions_path.display());
        let decisions = probe(
            Command::new("git")
                .current_dir(repo)
                .args(["cat-file", "blob", &origin]),
            "read origin decisions",
        )?;
        if decisions.trim().is_empty() {
            return Err("read origin decisions: empty document".into());
        }
        probe(
            client(&self.close_role).args([
                "close-merged",
                &self.close_item,
                &self.decision,
                "--from-open",
            ]),
            "close_merged dry-run probe",
        )?;
        Ok(())
    }
}
