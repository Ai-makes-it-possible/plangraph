//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct ReaderSettings {
    count: usize,
    order: Vec<String>,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            count: 1,
            order: Vec::new(),
        }
    }
}

impl ReaderSettings {
    /// Read the host's current review preferences through the spawner settings reader.
    pub(super) fn load() -> Result<Self, String> {
        Self::read(&crate::prompt::config_root().join("reliability.json"))
    }

    /// A missing policy uses defaults, while invalid settings cannot downgrade a pair.
    fn read(path: &Path) -> Result<Self, String> {
        let config: Value = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("invalid reliability.json: {error}"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("cannot read reliability.json: {error}")),
        };
        if !config.is_object() {
            return Err("reliability.json must contain an object".into());
        }
        let Some(value) = config.get("native_writer_review") else {
            return Ok(Self::default());
        };
        let settings = Self::deserialize(value)
            .map_err(|error| format!("native_writer_review setting: {error}"))?;
        if !matches!(settings.count, 1 | 2)
            || settings.order.iter().any(|name| name.trim().is_empty())
        {
            return Err(
                "native_writer_review setting needs count 1 or 2 and nonempty reader names".into(),
            );
        }
        Ok(settings)
    }

    /// Whether the operator specified a preference over the admitted route order.
    pub(super) fn ordered(&self) -> bool {
        !self.order.is_empty()
    }

    /// Pass this round's preference to the split-review supervisor.
    pub(super) fn order(&self) -> &[String] {
        &self.order
    }

    /// Check host policy before admitting a writer with an explicit single seat.
    pub(super) fn check_pin(&self) -> Result<(), String> {
        if self.count == 2 {
            return Err("review_leg_conflicts_with_required_review_pair".into());
        }
        Ok(())
    }
}
#[derive(Debug)]
pub(super) enum ReviewPreview {
    Routed(Value),
    Deferred(Value),
    Placement(Value),
}

/// A credential review or an explicitly requested pair requires independent readers.
pub(super) fn requires_pair(card: &Value) -> bool {
    card["required_review_pair"] == true || credential_review(card)
}

/// Whether the admitted card must preserve the planner's credential seat chain.
pub(super) fn credential_review(card: &Value) -> bool {
    card["risk_tags"].as_array().is_some_and(|tags| {
        tags.iter()
            .any(|tag| matches!(tag.as_str(), Some("auth" | "secrets")))
    })
}

impl Host {
    /// Apply the live reader count and preserve the admitted card's stricter policy.
    pub(super) fn apply_review_card_policy(
        &self,
        writer: &Value,
        card: &mut Value,
        readers: &ReaderSettings,
    ) -> Result<(), String> {
        let path = self.record_path.with_file_name("native-request.json");
        let request = if writer["native_request_sha256"].is_string() {
            crate::native_writer_scope::read_verified_request(writer, &path)?
        } else if writer["native_request_sha256"].is_null()
            && !path.try_exists().map_err(|error| error.to_string())?
        {
            Value::Null
        } else {
            return Err("native request has no verified launch digest".into());
        };
        let launch = &request["card"];
        card["required_review_pair"] =
            json!(launch["required_review_pair"] == true || readers.count == 2);
        for field in ["risk_tags", "paths", "write_set"] {
            if let Some(value) = launch.get(field) {
                card[field] = value.clone();
            }
        }
        if let Some(digest) = writer.get("native_request_sha256") {
            card["native_request_sha256"] = digest.clone();
        }
        Ok(())
    }

    /// Defer an empty route, or let fleet admission try a movable exact-head review.
    pub(super) fn review_preflight(
        &self,
        command: &mut Command,
        clone: &Path,
        card: &Value,
        families: &[String],
        head: &str,
    ) -> Result<ReviewPreview, String> {
        let private = self.lab.private(Some(&self.repo));
        let movable = !private
            && command
                .get_envs()
                .any(|(name, value)| name == "PLANGRAPH_PLACED_HOST" && value.is_none());
        let output = command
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
            .current_dir(clone)
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // A local planner cannot attest to seat availability on the eventual worker.
            // Spawn places the same card and checks its seating policy on the chosen host.
            if output.status.code() == Some(2)
                && stderr.lines().any(|line| {
                    line.starts_with("two distinct review families unavailable: seated ")
                })
            {
                return Ok(if movable {
                    ReviewPreview::Placement(json!({"reasons":["required_review_pair"],
                        "skipped":[{"reason":stderr.trim()}]}))
                } else {
                    ReviewPreview::Deferred(json!({"head":head,"reason":stderr.trim()}))
                });
            }
            return Err(format!(
                "review route preview failed ({}):\nstdout: {}\nstderr: {}",
                output.status,
                String::from_utf8_lossy(&output.stdout).trim(),
                stderr.trim()
            ));
        }
        let mut plan: Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("review route preview unreadable: {error}"))?;
        if private {
            crate::lab::guard_route(&self.lab, Some(&self.repo), &mut plan)
                .map_err(|error| error.into_error_data().message.into_owned())?;
        }
        let legs = plan["legs"]
            .as_array()
            .ok_or("review route preview did not report legs")?;
        if !legs.is_empty() {
            return Ok(ReviewPreview::Routed(plan));
        }
        if plan["placement"]["overflow_remote"] == true {
            return Ok(ReviewPreview::Placement(plan));
        }
        let causes = plan["skipped"]
            .as_array()
            .cloned()
            .filter(|causes| !causes.is_empty())
            .unwrap_or_else(|| vec![json!({"reason":"no admitted review leg"})]);
        Ok(ReviewPreview::Deferred(
            json!({"status":"deferred_to_batch_seat","head":head,"causes":causes}),
        ))
    }

    /// Ask the proposed worker for its admitted route before sending the comparison.
    pub(super) fn placed_review_route(
        &self,
        placement: &Value,
        card: &Value,
        paths: &[String],
        families: &[String],
    ) -> Result<Option<Value>, String> {
        let Ok(registry) = crate::worker_liveness::registry() else {
            return Ok(None);
        };
        let preferred = placement["host"]
            .as_str()
            .and_then(|name| registry.resolve(name));
        let workers = preferred.into_iter().chain(
            registry
                .hosts
                .iter()
                .filter(|worker| preferred.is_none_or(|preferred| preferred.id != worker.id)),
        );
        let repository = pg_worker_core::lane_repo::destination(&self.repo, "origin")?;
        for worker in workers.filter(|worker| {
            worker.remote_placement
                && !worker.orchestration_only
                && worker.id != registry.self_host().id
        }) {
            let Some(repo) = registry
                .public_repos
                .iter()
                .filter_map(|id| worker.repo(id))
                .find(|repo| {
                    pg_worker_core::lane_repo::parse(&repo.remote).as_ref() == Some(&repository)
                })
            else {
                continue;
            };
            if let Ok(Some(route)) = placed_route(worker, repo, card, paths, families) {
                return Ok(Some(route));
            }
        }
        Ok(None)
    }
}

/// Ask one authorized worker for the same review policy against its registered repository.
fn placed_route(
    worker: &pg_worker_core::hosts::HostEntry,
    repo: &pg_worker_core::hosts::RepoEntry,
    card: &Value,
    paths: &[String],
    families: &[String],
) -> Result<Option<Value>, String> {
    let mut proposed = card.clone();
    let fields = proposed
        .as_object_mut()
        .ok_or("review card is unreadable")?;
    fields.remove("diff_ref");
    let changes = fields
        .get("paths")
        .or_else(|| fields.get("write_set"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(paths.iter().map(String::as_str))
        .collect::<Vec<_>>();
    fields.insert("paths".into(), json!(changes));
    fields.insert("repo".into(), json!(repo.root));
    let input = json!({"role":"review","card":proposed,"writer_families":families});
    let mut command = crate::worker_liveness::remote(worker)?;
    command.args(["pg-spawnd", "review-route"]);
    let (code, bytes, last) = crate::adapter::run_command_input(
        command,
        std::time::Duration::from_secs(30),
        Some(&input.to_string()),
    )
    .map_err(|error| error.into_error_data().message.into_owned())?;
    if code != 0 {
        if last.contains("two distinct review families unavailable") {
            return Ok(None);
        }
        return Err(format!("placed review route refused: {last}"));
    }
    let route: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    Ok(route["legs"]
        .as_array()
        .is_some_and(|legs| !legs.is_empty())
        .then_some(route))
}
/// Optional card pin with the same audited reason bar as other explicit legs.
pub(super) fn review_override(card: &Value) -> Result<Option<(String, String)>, String> {
    let (leg, reason) = (&card["review_leg"], &card["review_override_reason"]);
    if leg.is_null() && reason.is_null() {
        return Ok(None);
    }
    if requires_pair(card) {
        return Err("review_leg_conflicts_with_required_review_pair".into());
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

#[cfg(all(test, unix))]
#[path = "native_writer_review_route_tests.rs"]
mod tests;
