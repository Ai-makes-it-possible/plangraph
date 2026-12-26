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
    pub enforce_family: &'a str,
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
            try_next,
            prompt_path,
            pending,
            max_min,
        } = request;
        let local = card["native_review_local"] == true
            && (!cfg!(test)
                || self
                    .review_cli
                    .get(2)
                    .is_some_and(|arg| arg == "plangraph.spawner.cli"));
        let record = if local {
            let prompt = std::fs::read_to_string(prompt_path).map_err(|error| error.to_string())?;
            let writers =
                serde_json::from_value::<Vec<String>>(card["native_review_scope_writers"].clone())
                    .map_err(|error| error.to_string())?;
            match pg_worker_core::review_split::dispatch_review_seats(
                card,
                &prompt,
                &writers,
                u64::from(max_min) * 60,
                false,
                pin.map(|(leg, _)| leg),
                false,
            ) {
                Ok(record) => record,
                Err(error) if try_next && reader_unavailable(&error) => {
                    return Ok(json!({"status":"reader_unavailable","head":head,"reason":error}))
                }
                Err(error) => return Err(error),
            }
        } else {
            let serialized_card = card.to_string();
            let scoped =
                crate::adapter::scoped_spawn_command(self.review_cli[0].as_ref(), |program| {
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
                return Ok(
                    json!({"status":"reader_unavailable","head":head,"reason":stderr.trim()}),
                );
            }
            record.ok_or_else(|| format!("review run returned no record: {}", stderr.trim()))?
        };
        let expected_leg = pin.map(|(leg, _)| leg);
        if !record["seat_fallback"].is_null() || record["pending_replacement"] == true {
            return Err("one comparison reader cannot use a replacement group".into());
        }
        let seat = if record["seats"].is_array() {
            match review_group::seats(&record)? {
                [seat] => seat,
                _ => return Err("one comparison reader returned multiple seats".into()),
            }
        } else {
            &record
        };
        if late_review::live(seat) {
            let started = seat["started"]
                .as_f64()
                .unwrap_or_else(pg_worker_core::run::finalize::now);
            let request = json!({"head":head,"run_id":seat["run_id"],"expected_leg":expected_leg,
                "expected_end":started + f64::from(max_min * 60),"changed_paths":paths,
                "scope_request":true,"comparison_pair":card["native_review_comparison_pair"],
                "reader_family":enforce_family,"writer_families":families,"python_src":self.python_src});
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
        if seat["status"] != "completed" {
            let reason = seat["reason"].as_str().unwrap_or_default();
            if try_next && reader_unavailable(reason) {
                return Ok(
                    json!({"status":"reader_unavailable","head":head,"reason":reason,
                    "next_try":seat["limited_until"],"run_id":seat["run_id"]}),
                );
            }
            if reason.starts_with("base_stale:") {
                return Ok(
                    json!({"status":"base_stale","head":head,"reason":reason,"run_id":seat["run_id"]}),
                );
            }
            return Err(format!("review run incomplete: {reason}"));
        }
        let mut verdict = review_record_verdict(&self.state, seat, head, paths, expected_leg)?;
        verdict["reader_family"] = json!(checked_reader_family(
            seat,
            families,
            enforce_family,
            self.python_src.as_deref()
        )?);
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
                    | "harness_limit"
                    | "credit_limit"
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

/// Provider capacity limits advance the same one-reader request.
#[test]
fn native_review_production_limits_allow_the_next_reader() {
    assert!(reader_unavailable("harness_limit"));
    assert!(reader_unavailable("credit_limit: trial credits used"));
    assert!(!reader_unavailable("base_stale: origin changed"));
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
