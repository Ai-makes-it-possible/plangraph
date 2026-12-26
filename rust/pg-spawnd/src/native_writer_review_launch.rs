//! Launch a native writer review comparison and verify the seat receipts.
use super::{printed_record, review_group, review_record_verdict, Host};
use crate::late_review;
use pg_worker_core::writer_families::{keeper_family_table, python_command};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path, process::Command};

/// Pinned comparison, prompt and durable wait location for one review dispatch.
pub(super) struct ReviewLaunch<'a> {
    pub card: &'a Value,
    pub head: &'a str,
    pub paths: &'a [String],
    pub families: &'a [String],
    pub pin: Option<(&'a str, &'a str)>,
    pub enforce_family: Option<&'a str>,
    pub require_pair: bool,
    pub try_next: bool,
    pub prompt_path: &'a Path,
    pub pending: &'a Path,
    pub max_min: u32,
}

impl Host {
    /// Use the normal spawner admission and validate exact-head receipts, including late results.
    pub(super) fn launch_native_review(
        &self,
        request: ReviewLaunch<'_>,
        review_command: impl FnOnce(Command) -> Command,
    ) -> Result<Value, String> {
        let ReviewLaunch {
            card,
            head,
            paths,
            families,
            pin,
            enforce_family,
            require_pair,
            try_next,
            prompt_path,
            pending,
            max_min,
        } = request;
        let serialized_card = card.to_string();
        let scoped = crate::adapter::scoped_spawn_command(self.review_cli[0].as_ref(), |program| {
            self.command(program)
        })
        .map_err(|error| format!("cannot determine review spawn cgroup: {error}"))?;
        let mut command = review_command(scoped);
        command
            .args(&self.review_cli[1..])
            .arg("--state")
            .arg(&self.state)
            .args(["spawn", "--card", &serialized_card, "--role", "review"])
            .args(families.iter().flat_map(|f| ["--exclude-family", f]));
        if let Some((leg, reason)) = pin {
            command.args([
                "--leg",
                leg,
                "--override-reason",
                reason,
                "--no-fallthrough",
            ]);
        } else {
            command.arg("--seats");
        }
        let printed = command
            .arg("--prompt-file")
            .arg(prompt_path)
            .args(["--wait", &(max_min * 60).to_string(), "--json"])
            .current_dir(&self.repo)
            .output()
            .map_err(|e| e.to_string())?;
        let stderr = String::from_utf8_lossy(&printed.stderr);
        let record = printed_record(&String::from_utf8_lossy(&printed.stdout));
        if printed.status.code() == Some(10) {
            let stderr_tail = record
                .as_ref()
                .and_then(|row| {
                    let seat = review_group::seats(row)
                        .ok()
                        .and_then(|seats| seats.first());
                    seat.unwrap_or(row)["stderr_tail"].as_str()
                })
                .unwrap_or_default();
            let diagnostic = stderr_tail.lines().chain(stderr.lines()).find(|line| {
                line.strip_prefix("REVIEW ")
                    .and_then(|line| line.split_once(" FAIL client_missing "))
                    .is_some_and(|(tag, path)| {
                        !tag.is_empty()
                            && !tag.contains(char::is_whitespace)
                            && !path.trim().is_empty()
                    })
            });
            if let Some(line) = diagnostic {
                let status = if try_next {
                    "reader_unavailable"
                } else {
                    "client_missing"
                };
                return Ok(json!({"status":status,"head":head,"reason":line}));
            }
            let detail = if stderr.trim().is_empty() {
                stderr_tail.trim()
            } else {
                stderr.trim()
            };
            return Err(format!("review CLI failed with exit code 10: {detail}"));
        }
        if try_next && record.is_none() && reader_unavailable(stderr.trim()) {
            return Ok(json!({"status":"reader_unavailable","head":head,"reason":stderr.trim()}));
        }
        let record =
            record.ok_or_else(|| format!("review run returned no record: {}", stderr.trim()))?;
        let group = if record["seat_group"].is_string() {
            Some(record.clone())
        } else {
            review_group::attached(&self.state, &record)?
        };
        let expected_leg = pin.map(|(leg, _)| leg);
        if expected_leg.is_some() && group.is_some() {
            return Err("pinned review returned a seat group".into());
        }
        let primary = match group.as_ref() {
            Some(group) => &review_group::seats(group)?[0],
            None => &record,
        };
        let live = group
            .as_ref()
            .map_or_else(|| late_review::live(&record), review_group::live);
        if live {
            let started = primary["started"]
                .as_f64()
                .unwrap_or_else(pg_worker_core::run::finalize::now);
            let mut request = json!({"head":head,"run_id":primary["run_id"],"expected_leg":expected_leg,
                "expected_end":started + f64::from(max_min * 60),"changed_paths":paths,
                "required_review_pair":require_pair});
            if let Some(family) = enforce_family {
                request["reader_family"] = json!(family);
                request["writer_families"] = json!(families);
                request["python_src"] = json!(self.python_src);
            }
            if let Some(group) = group {
                let ids = review_group::run_ids(&group)?;
                // Keep only the original receipt identities. The finisher re-reads the
                // authoritative seat records before it judges any member.
                request["group"] = json!({"seat_group":group["seat_group"],
                    "pending_replacement":group["pending_replacement"],
                    "seats":ids.iter().map(|id| json!({"run_id":id})).collect::<Vec<_>>(),
                    "replaced_run":group["replaced_run"]});
                request["writer_families"] = json!(families);
                request["python_src"] = json!(self.python_src);
            }
            late_review::save_pending(pending, &request)?;
            let mut result = late_review::pending_result(&request);
            if let Err(error) = late_review::start(&self.state, pending) {
                result["reason"] = json!(format!(
                    "{}; finisher launch failed: {error}",
                    result["reason"].as_str().unwrap_or("review_running")
                ));
            }
            return Ok(result);
        }
        if primary["status"] != "completed"
            && group
                .as_ref()
                .is_none_or(|group| review_group::seats(group).is_ok_and(|seats| seats.len() == 1))
        {
            if let Some(reason) = primary["reason"].as_str() {
                if try_next && reader_unavailable(reason) {
                    return Ok(
                        json!({"status":"reader_unavailable","head":head,"reason":reason,
                                     "run_id":primary["run_id"]}),
                    );
                }
                if reason.starts_with("base_stale:") {
                    return Ok(json!({"status":"base_stale","head":head,"reason":reason,
                                     "run_id":primary["run_id"]}));
                }
            }
            return Err(format!("review run incomplete: {}", primary["reason"]));
        }
        if require_pair {
            review_group::require_pair(group.as_ref())?;
        }
        let verdict = match group {
            Some(group) => {
                let mut result = review_group::verdict(
                    &self.state,
                    &group,
                    head,
                    paths,
                    families,
                    self.python_src.as_deref(),
                )?;
                review_group::require_reader(&mut result, enforce_family)?;
                result
            }
            None => {
                let mut result =
                    review_record_verdict(&self.state, &record, head, paths, expected_leg)?;
                if let Some(family) = enforce_family {
                    let reviewer = checked_reader_family(
                        &record,
                        families,
                        family,
                        self.python_src.as_deref(),
                    )?;
                    result["reader_family"] = json!(reviewer);
                }
                result
            }
        };
        Ok(verdict)
    }
}

/// Advance an ordered route only for recognized availability stops.
fn reader_unavailable(reason: &str) -> bool {
    reason
        .split(|c: char| c.is_whitespace() || c == ':')
        .any(|word| {
            matches!(
                word,
                "quota"
                    | "quota-limited"
                    | "quota_exhausted"
                    | "rate_limit"
                    | "usage_limit"
                    | "quota_limited"
                    | "rate_limited"
                    | "client_missing"
                    | "not_served_on_host"
                    | "provider_unavailable"
                    | "provider_outage"
                    | "gateway_unavailable"
                    | "transport_unavailable"
                    | "seat_full"
            )
        })
}

/// Verify a strict selected pin against the chosen and resolved serving identities.
pub(crate) fn checked_reader_family(
    record: &Value,
    writers: &[String],
    expected: &str,
    python_src: Option<&Path>,
) -> Result<String, String> {
    if record["status"] != "completed" || record["role"] != "review" || record["exit_code"] != 0 {
        return Err("configured review seat did not complete successfully".into());
    }
    let chosen = record["chosen_leg"]["family"]
        .as_str()
        .ok_or("review seat has no family")?;
    let mut names = writers.to_vec();
    names.extend(
        [
            Some(chosen),
            record["served_family"].as_str(),
            record["served_model"].as_str(),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned),
    );
    let table = keeper_family_table(&names, &|| python_command(python_src))?;
    let writers = writers
        .iter()
        .map(|writer| {
            table
                .canonical
                .get(writer)
                .ok_or("review seat writer family missing")
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let family = table
        .canonical
        .get(chosen)
        .ok_or("review seat family missing")?;
    if writers.contains(family) || (!expected.is_empty() && family != expected) {
        return Err("review seat family is excluded or differs from its configured family".into());
    }
    let (reviewer, _) = reviewer_family(record, &table, &writers, family)?;
    if !expected.is_empty() && reviewer != expected {
        return Err("review seat serving family differs from its configured family".into());
    }
    Ok(reviewer.to_owned())
}

/// Identify the serving family from the witness, falling back to the checked assignment.
pub(crate) fn reviewer_family<'a>(
    seat: &Value,
    table: &'a pg_worker_core::writer_families::KeeperFamilyTable,
    writers: &BTreeSet<&String>,
    family: &'a String,
) -> Result<(&'a String, Option<&'a String>), String> {
    let canonical = &table.canonical;
    let served = seat["served_family"]
        .as_str()
        .filter(|name| pg_worker_core::review_text::known_identity(name));
    let served = served
        .map(|name| {
            canonical
                .get(name)
                .filter(|family| table.registered.contains(*family))
                .ok_or("review seat has an unknown served family")
        })
        .transpose()?;
    let served_model = seat["served_model"]
        .as_str()
        .and_then(|name| canonical.get(name))
        .filter(|family| pg_worker_core::review_text::known_identity(family));
    if served.is_some_and(|served| writers.contains(served)) {
        return Err("review seat served family is a writer family".into());
    }
    if served_model.is_some_and(|model| writers.contains(model)) {
        return Err("review seat served model belongs to a writer family".into());
    }
    if let (Some(served), Some(model)) = (served, served_model) {
        if served != model {
            return Err("review seat served family differs from its served model family".into());
        }
    }
    // A model witness also identifies the reviewer when the family field is absent.
    let reviewer = served.or(served_model).unwrap_or(family);
    Ok((reviewer, served))
}
