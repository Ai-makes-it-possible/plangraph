//! Readiness and cost records shared by the selector and existing landing callers.
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

use chrono::DateTime;
use serde_json::{json, Value};

use super::{args::Args, entry::REPLAY_RUNS, evidence, gate, host_facts, preflight, selection};

/// Validate five identical successful or skipped observations.
fn stable(states: &Value) -> bool {
    states.as_array().is_some_and(|states| {
        states.len() == REPLAY_RUNS
            && matches!(states[0].as_str(), Some("pass" | "skip"))
            && states.windows(2).all(|pair| pair[0] == pair[1])
    })
}

/// Show malformed or differing receipt fields while keeping their data in the diagnostic.
fn quoted(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => format!("'{text}'"),
        Some(Value::Null) | None => "None".into(),
        Some(Value::Bool(value)) => if *value { "True" } else { "False" }.into(),
        Some(value) => value.to_string(),
    }
}

/// Explain any missing, mismatched or unstable environment replay receipts.
fn replay_problems(facts: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(inventory) = facts["replay_inventory"].as_object() else {
        return problems;
    };
    for (environment, inventory) in inventory {
        let name = format!("replay receipt {environment}");
        let base = &facts["replay_base"];
        let head = &facts["replay_head"];
        let receipt = &facts["replay_receipts"][environment];
        if !receipt.is_object() {
            problems.push(format!(
                "{name} missing for base {} and head {}",
                base.as_str().unwrap_or_default(),
                head.as_str().unwrap_or_default()
            ));
            continue;
        }
        for (field, expected) in [
            ("base", base.clone()),
            ("head", head.clone()),
            ("environment", json!(environment)),
            ("inventory", inventory.clone()),
            ("runs", json!(REPLAY_RUNS)),
        ] {
            if receipt.get(field) != Some(&expected) {
                problems.push(format!(
                    "{name} {field} differs (expected {}, got {})",
                    quoted(Some(&expected)),
                    quoted(receipt.get(field))
                ));
            }
        }
        let rust: BTreeSet<_> = list(&inventory["rust"])
            .iter()
            .map(|test| {
                format!(
                    "{}::{}",
                    test[1].as_str().unwrap_or_default(),
                    test[2].as_str().unwrap_or_default()
                )
            })
            .collect();
        let python: Vec<_> = list(&inventory["python"])
            .iter()
            .filter_map(Value::as_str)
            .map(|path| format!("{path}::"))
            .collect();
        if !receipt["observations"].as_object().is_some_and(|observed| {
            rust.iter().all(|test| observed.contains_key(test))
                && python
                    .iter()
                    .all(|path| observed.keys().any(|name| name.starts_with(path)))
                && observed.iter().all(|(name, states)| {
                    (rust.contains(name) || python.iter().any(|path| name.starts_with(path)))
                        && stable(states)
                })
        }) {
            problems.push(format!(
                "{name} needs five stable observations for each changed test"
            ));
        }
        let evidence = receipt["record"]
            .as_str()
            .filter(|record| !record.is_empty())
            .map_or_else(String::new, |record| format!(" (evidence {record})"));
        if receipt["ok"] != true {
            problems.push(format!("{name} did not pass{evidence}"));
        }
        for test in list(&receipt["flaky"]).iter().filter_map(Value::as_str) {
            problems.push(format!("FLAKY ({environment}): {test}{evidence}"));
        }
    }
    problems
}

/// Read an optional list in a collected facts record.
pub(super) fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Order attempts by run ID and attempt number.
fn attempt_key(attempt: &Value) -> (u64, u64) {
    (
        attempt["run_id"].as_u64().unwrap_or_default(),
        attempt["attempt"].as_u64().unwrap_or_default(),
    )
}

/// Evaluate the latest completed attempt and require a disposition for earlier failures.
fn attempt_problems(facts: &Value) -> Vec<String> {
    let mut done: Vec<_> = list(&facts["attempts"])
        .iter()
        .filter(|a| a["conclusion"].as_str().is_some_and(|s| !s.is_empty()))
        .collect();
    done.sort_by_key(|a| attempt_key(a));
    let Some((last, earlier)) = done.split_last() else {
        return vec!["no completed attempt on this head".into()];
    };
    let (_, attempt) = attempt_key(last);
    let conclusion = last["conclusion"].as_str().unwrap_or_default();
    if conclusion != "success" {
        return vec![format!(
            "latest completed attempt {attempt} is {conclusion}"
        )];
    }
    let flakes: BTreeSet<_> = list(&facts["flake_dispositions"])
        .iter()
        .map(|value| {
            if let Some(attempt) = value.as_u64() {
                (0, attempt)
            } else {
                (
                    value[0].as_u64().unwrap_or_default(),
                    value[1].as_u64().unwrap_or_default(),
                )
            }
        })
        .collect();
    earlier
        .iter()
        .filter(|a| a["conclusion"] != "success" && !flakes.contains(&attempt_key(a)))
        .map(|a| {
            format!(
                "attempt {} was {} and attempt {attempt} green: no flake disposition recorded",
                attempt_key(a).1,
                a["conclusion"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

/// Build the reasons why the exact part head is still ineligible.
fn readiness(facts: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    if facts["fast_checks"] != true {
        problems.push("seconds-fast checks did not pass on this head".into());
    }
    if facts["entry_set"] != true {
        problems.push("entry set did not pass on this head".into());
    }
    if facts["windows_required"] == true {
        if facts["windows"].is_null() {
            problems.push("native Windows entry run missing".into());
        } else if facts["windows"] != true {
            problems.push("native Windows entry run failed".into());
        }
    }
    problems.extend(attempt_problems(facts));
    problems.extend(replay_problems(facts));
    problems
}

/// Measure the elapsed seconds between two recorded GitHub job timestamps.
fn elapsed(start: &str, end: &str) -> Result<i64, String> {
    let date = |text| DateTime::parse_from_rfc3339(text).map_err(|e| e.to_string());
    Ok((date(end)? - date(start)?).num_seconds())
}

/// Assemble the queue, runtime, and wall-clock costs from completed jobs.
fn part_cost(jobs: &[Value], pr: u64, head: &str) -> Result<Value, String> {
    let first = jobs
        .iter()
        .filter_map(|job| job["created_at"].as_str())
        .min()
        .ok_or("missing job created time")?;
    let last = jobs
        .iter()
        .filter_map(|job| job["completed_at"].as_str())
        .max()
        .ok_or("missing job completion time")?;
    let mut rows = Vec::new();
    let (mut queue, mut run) = (0, 0);
    for job in jobs {
        let value = |key| {
            job[key]
                .as_str()
                .ok_or_else(|| format!("missing job {key}"))
        };
        let queued = elapsed(value("created_at")?, value("started_at")?)?;
        let running = elapsed(value("started_at")?, value("completed_at")?)?;
        queue += queued;
        run += running;
        let runner = if list(&job["labels"])
            .iter()
            .any(|label| label == "self-hosted")
        {
            "warm"
        } else {
            "cold"
        };
        rows.push(json!({"name": value("name")?, "queue_seconds": queued, "run_seconds": running, "runner": runner}));
    }
    Ok(
        json!({"pr": pr, "head": head, "jobs": rows, "queue_seconds": queue, "run_seconds": run, "wall_seconds": elapsed(first, last)?}),
    )
}

/// Append a complete JSON line to the landing cost journal.
fn write_cost(path: &Path, record: &Value) -> Result<(), String> {
    let dir = path.parent().ok_or("missing telemetry directory")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(format!("{record}\n").as_bytes()))
        .map_err(|e| e.to_string())
}

/// Calculate and append the job cost of a part or candidate.
pub(super) fn record_cost(argv: &[String]) -> Result<(), String> {
    let args = Args::parse(argv, &[], &["jobs-json", "pr", "head", "telemetry-dir"])?;
    let pr = args.required("pr")?.parse().map_err(|_| "invalid --pr")?;
    let raw = fs::read(args.required("jobs-json")?).map_err(|e| e.to_string())?;
    let jobs: Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
    let rows = if jobs.is_object() {
        &jobs["jobs"]
    } else {
        &jobs
    };
    let record = part_cost(list(rows), pr, args.required("head")?)?;
    let directory = args
        .optional("telemetry-dir")
        .map(PathBuf::from)
        .or_else(|| env::var_os("PLANGRAPH_TELEMETRY_DIR").map(PathBuf::from))
        .or_else(|| {
            super::preflight_session::home(|key| env::var_os(key).filter(|value| !value.is_empty()))
                .map(|home| PathBuf::from(home).join(".local/share/plangraph/telemetry"))
        })
        .ok_or("missing telemetry directory")?;
    write_cost(&directory.join("part-cost.jsonl"), &record)?;
    println!("{record}");
    Ok(())
}

/// Supply JSON results to callers that used to import the Python selector.
pub(super) fn data(args: &[String]) -> Result<(), String> {
    let [operation] = args else {
        return Err("usage: plangraph ci data OPERATION".into());
    };
    let input: Value = serde_json::from_reader(io::stdin().lock()).map_err(|e| e.to_string())?;
    let text = |key| input[key].as_str().unwrap_or_default();
    let number = |key| input[key].as_f64().unwrap_or_default();
    let output = match operation.as_str() {
        "select" => {
            let paths = list(&input)
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>();
            json!(selection::KEYS
                .into_iter()
                .zip(selection::select(&paths))
                .collect::<std::collections::BTreeMap<_, _>>())
        }
        "gate" => json!(gate::problems(
            &input["needs"],
            input["require_full"] == true
        )),
        "unlisted-rust-inputs" => json!(list(&input)
            .iter()
            .filter_map(Value::as_str)
            .filter(
                |path| !super::inputs::contains(path) || !selection::select(&[(*path).into()])[2]
            )
            .collect::<Vec<_>>()),
        "policy" => json!({"always": gate::ALWAYS, "suites": selection::SUITES}),
        "full-required" => json!(gate::full_required(
            text("event"),
            text("base"),
            text("head"),
            list(&input["labels"])
        )),
        "landing-description" => json!(evidence::describe(
            text("run"),
            text("attempt"),
            text("tested"),
            text("head")
        )),
        "stable" => json!(stable(&input)),
        "readiness" => json!(readiness(&input)),
        "replay-problems" => json!(replay_problems(&input)),
        "part-cost" => part_cost(
            list(&input["jobs"]),
            input["pr"].as_u64().unwrap_or_default(),
            text("head"),
        )?,
        "record-cost" => {
            write_cost(Path::new(text("path")), &input["record"])?;
            Value::Null
        }
        "load" => json!(host_facts::load()),
        "busy" => host_facts::busy(number("load"), number("cores")),
        "rust-bound" => json!(host_facts::rust_bound(
            number("binaries"),
            number("load"),
            number("cores"),
            number("floor"),
            input["ceiling"].as_f64().unwrap_or(3600.0)
        )),
        "test-binaries" => json!(host_facts::binaries(
            &input["commands"],
            Path::new(text("root"))
        )),
        "running-test-binary" => json!(host_facts::running(&input)),
        "nextest-hangs" => json!(host_facts::hangs(&input)),
        "preflight-failure" => json!(preflight::failure(&input)),
        "preflight-begin" => super::preflight_session::begin(input)?,
        "preflight-stage" => super::preflight_session::stage(),
        "preflight-caller-timeout" => super::preflight_cargo::caller_timeout(input)?,
        "preflight-policy" => super::preflight_cargo::policy(input)?,
        "preflight-policy-command" => {
            let root = input
                .as_str()
                .filter(|root| !root.is_empty())
                .ok_or("preflight-policy-command requires a checkout path")?;
            super::preflight_cargo::policy_command(Path::new(root))
        }
        "preflight-train" => super::preflight_cargo::train(input)?,
        "merge-path-policy" => json!([
            preflight::shadow_required_policy(&input)?,
            preflight::merge_path_policy()
        ]),
        "policy-target" => {
            match super::policy_key::target(Path::new(text("root")), Path::new(text("target"))) {
                Ok(target) => json!(target),
                Err(error) => {
                    eprintln!("pg-policy cache key unavailable: {error}");
                    Value::Null
                }
            }
        }
        "preflight-scrub-base" => {
            let base = preflight::scrub_base(Path::new(text("root")), text("base"), text("head"))?;
            eprintln!("preflight scrub base {base}");
            json!(base)
        }
        _ => return Err(format!("unknown CI data operation {operation}")),
    };
    println!("{output}");
    Ok(())
}

#[cfg(test)]
#[path = "facts_tests.rs"]
mod tests;
