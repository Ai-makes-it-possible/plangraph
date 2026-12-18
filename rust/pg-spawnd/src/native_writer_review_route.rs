//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Command, Output},
    time::Duration,
};

pub(super) const DEFAULT_REVIEW_CLI: [&str; 3] = [
    if cfg!(windows) { "python" } else { "python3" },
    "-m",
    "plangraph.spawner.cli",
];

/// Preserve the configured transport when a caller selects a review CLI.
pub(super) fn uses_default_review_cli(argv: &[String]) -> bool {
    argv.iter().map(String::as_str).eq(DEFAULT_REVIEW_CLI)
        && std::env::var_os("PLANGRAPH_NATIVE_REVIEW_CLI").is_none()
}

/// Remaining wall-clock budget from the persisted review phase, including retries.
pub(crate) fn remaining(deadline: f64) -> Result<Duration, String> {
    let seconds = deadline - pg_worker_core::run::finalize::now();
    if seconds <= 0.0 {
        return Err("review_deadline: reviewer family coverage still outstanding".into());
    }
    Ok(Duration::from_secs_f64(seconds))
}

/// Bound a review transport call by the same deadline as the phase.
pub(crate) fn capture(command: &mut Command, deadline: f64) -> Result<Output, String> {
    pg_worker_core::host_command::capture(command, remaining(deadline)?).map_err(|error| {
        if error.kind() == std::io::ErrorKind::TimedOut {
            "review_deadline: reviewer family coverage still outstanding".into()
        } else {
            error.to_string()
        }
    })
}

/// Pin the head before invoking the shared alpha intake on the owning repository.
pub(super) fn alpha_command(host: &Host, head: &str) -> Result<Command, String> {
    let reference = format!("refs/plangraph/alpha-outbox/{head}");
    if host.merge_other.is_some() {
        host.mirror_merge_head(head, &reference)?;
    } else {
        host.git(&["update-ref", &reference, head])?;
    }
    let mut command = host.command("plangraph");
    command
        .args(["land-train", "alpha", "--repo"])
        .arg(&host.repo)
        .args(["--head", head, "--publish", "yes"]);
    Ok(command)
}

/// Start intake without inheriting the writer's command streams.
pub(super) fn detach_alpha(host: &Host, head: &str) -> Result<Value, String> {
    use std::{fs, process::Stdio};
    let mut command = alpha_command(host, head)?;
    fs::create_dir_all(&host.reviews).map_err(|error| error.to_string())?;
    let path = host.reviews.join(format!("alpha-{head}.log"));
    pg_worker_core::run::record_io::atomic_write_private(&path, b"")
        .map_err(|error| error.to_string())?;
    let log = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    let stderr = log.try_clone().map_err(|error| error.to_string())?;
    command.stdin(Stdio::null()).stdout(log).stderr(stderr);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().map_err(|error| error.to_string())?;
    Ok(json!({"writer":head,"state":"queued","log":path}))
}

/// Select native dispatch only when the supervisor returned a usable Muse route.
pub(super) fn selects_muse(preview: Option<&Value>, override_leg: Option<&str>) -> bool {
    preview.is_some_and(|route| match override_leg {
        Some(leg) => crate::muse::leg()["id"] == leg,
        None => route
            .get("muse_pair_slots")
            .unwrap_or(&route["review_seats"])
            .as_array()
            .into_iter()
            .flatten()
            .any(crate::muse::is_muse),
    })
}

impl Host {
    /// A structured empty route is eligible for deferral. Command and admission
    /// failures still enter the normal no-verdict retry path.
    pub(super) fn review_preflight(
        &self,
        command: &mut Command,
        clone: &Path,
        card: &Value,
        families: &[String],
        head: &str,
        deadline: f64,
    ) -> Result<Option<Value>, String> {
        let output = capture(
            command
                .args(&self.review_cli[1..])
                .arg("--state")
                .arg(&self.state)
                .args(["route", "--card", &card.to_string(), "--role", "review"])
                .args(
                    families
                        .iter()
                        .flat_map(|family| ["--exclude-family", family]),
                )
                .arg("--json")
                .current_dir(clone),
            deadline,
        )?;
        if !output.status.success() {
            return Err(format!(
                "review route failed: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let mut plan: Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("review route preview unreadable: {error}"))?;
        if self.lab.private(Some(&self.repo)) {
            crate::lab::guard_route(&self.lab, Some(&self.repo), &mut plan)
                .map_err(|error| error.into_error_data().message.into_owned())?;
        }
        let legs = plan["legs"]
            .as_array()
            .ok_or("review route preview did not report legs")?;
        if !legs.is_empty() || plan["placement"]["overflow_remote"] == true {
            return Ok(None);
        }
        let causes = plan["skipped"]
            .as_array()
            .filter(|causes| !causes.is_empty())
            .ok_or("empty review route has no per-leg causes")?;
        Ok(Some(
            json!({"status":"deferred_to_batch_seat","head":head,"causes":causes}),
        ))
    }
}
/// Optional card pin with the same audited reason bar as other explicit legs.
pub(super) fn review_override(card: &Value) -> Result<Option<(String, String)>, String> {
    let (leg, reason) = (&card["review_leg"], &card["review_override_reason"]);
    if leg.is_null() && reason.is_null() {
        return Ok(None);
    }
    let leg = leg
        .as_str()
        .filter(|leg| {
            leg.starts_with(|c: char| c.is_ascii_alphanumeric())
                && leg
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        })
        .ok_or("review_leg_invalid: expected a registered leg ID")?;
    let reason = reason
        .as_str()
        .map(str::trim)
        .filter(|reason| reason.chars().count() >= 10)
        .ok_or("review_leg_needs_reason: card.review_override_reason must contain at least 10 characters")?;
    Ok(Some((leg.into(), reason.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_native_writer_requires_a_supervisor_route_and_honors_pins() {
        let native = json!({"review_seats":[crate::muse::leg()]});
        let legacy = json!({"review_seats":[{"harness":"opencode","family":"muse"}]});
        assert!(selects_muse(Some(&native), None));
        assert!(!selects_muse(Some(&legacy), None));
        assert!(!selects_muse(Some(&native), Some("other-leg")));
        assert!(!selects_muse(None, Some("muse-ember-1.1")));
        assert!(selects_muse(Some(&legacy), Some("muse-ember-1.1")));
    }
}
