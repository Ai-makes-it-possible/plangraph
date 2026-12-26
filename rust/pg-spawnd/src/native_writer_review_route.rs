//! Native writer review routing delegates to the host spawner before opening a seat.
use super::Host;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, process::Command};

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

    /// Rank admitted repository legs, preserving planner membership on credential cards.
    pub(super) fn pins(
        &self,
        plan: &Value,
        writers: &[String],
        credential: bool,
        python: &dyn Fn() -> Command,
    ) -> Result<Vec<(String, String)>, String> {
        let legs: Vec<_> = plan["legs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|leg| leg["tool_mode"] == "tools")
            .filter(|leg| {
                !credential
                    || plan["review_seats"]
                        .as_array()
                        .is_some_and(|seats| seats.iter().any(|seat| seat["id"] == leg["id"]))
            })
            .collect();
        let names = legs
            .iter()
            .filter_map(|leg| leg["family"].as_str())
            .chain(writers.iter().map(String::as_str))
            .map(str::to_owned)
            .chain(self.order.iter().map(|name| name.trim().to_owned()))
            .collect::<Vec<_>>();
        let table = pg_worker_core::writer_families::keeper_family_table(&names, python)?;
        let excluded: BTreeSet<_> = writers
            .iter()
            .filter_map(|writer| table.canonical.get(writer))
            .collect();
        let mut ranked = legs
            .into_iter()
            .filter_map(|leg| {
                let family = table.canonical.get(leg["family"].as_str()?)?;
                if excluded.contains(family) {
                    return None;
                }
                let id = leg["id"].as_str()?;
                Some((reader_rank(&self.order, leg, &table.canonical), family, id))
            })
            .collect::<Vec<_>>();
        ranked.sort_by_key(|&(rank, _, _)| rank);
        Ok(ranked
            .into_iter()
            .map(|(_, family, id)| (id.to_owned(), family.clone()))
            .collect())
    }
}

/// Resolve exact models and leg IDs, or a short family name through Keeper's aliases.
pub(crate) fn reader_rank(
    order: &[String],
    leg: &Value,
    canonical: &std::collections::HashMap<String, String>,
) -> usize {
    order
        .iter()
        .position(|name| {
            let name = name.trim();
            let exact = [leg["id"].as_str(), leg["model"].as_str()]
                .into_iter()
                .flatten()
                .any(|value| value.eq_ignore_ascii_case(name));
            let family = leg["family"]
                .as_str()
                .and_then(|family| canonical.get(family));
            exact
                || (name.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && family.is_some()
                    && family == canonical.get(name))
        })
        .unwrap_or(order.len())
}

#[derive(Debug)]
pub(super) enum ReviewPreview {
    Routed(Value),
    Deferred(Value),
    Placement,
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
        if let Some(tags) = launch["risk_tags"].as_array() {
            card["risk_tags"] = json!(tags.iter().filter_map(Value::as_str).collect::<Vec<_>>());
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
            if movable
                && output.status.code() == Some(2)
                && stderr.lines().any(|line| {
                    line.starts_with("two distinct review families unavailable: seated ")
                })
            {
                return Ok(ReviewPreview::Placement);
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
            return Ok(ReviewPreview::Placement);
        }
        let causes = plan["skipped"]
            .as_array()
            .filter(|causes| !causes.is_empty())
            .ok_or("empty review route has no per-leg causes")?;
        Ok(ReviewPreview::Deferred(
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
