//! One keeper row describes one terminal spawner run, regardless of leg fallthrough.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::Write};

#[cfg(test)]
#[path = "attempt_outcome_tests.rs"]
mod tests;

// The watchdog settles this input-specific failure. CLI and I/O errors stay retryable.
const UNPROJECTABLE_EXIT: i32 = 3;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejected {
    leg: String,
    reason: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    leg: String,
    effort: Option<String>,
    u_core: Option<f64>,
    p_source: Option<String>,
    n: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baselines {
    static_v0: Option<String>,
    strongest: Option<String>,
    cheapest: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    eligible_n: usize,
    rejected: Vec<Rejected>,
    top5: Vec<Candidate>,
    chosen: Option<String>,
    explore: bool,
    pin: bool,
    baselines: Baselines,
}

fn route_from_json(value: Value) -> Result<Route, String> {
    let route: Route = serde_json::from_value(value).map_err(|error| error.to_string())?;
    let valid_name = |value: &str| !value.trim().is_empty() && value.len() <= 512;
    if route.top5.len() > route.eligible_n.min(5)
        || route.top5.iter().any(|row| !valid_name(&row.leg))
        || route
            .rejected
            .iter()
            .any(|row| !valid_name(&row.leg) || !valid_name(&row.reason))
        || route.chosen.as_deref().is_some_and(|id| !valid_name(id))
    {
        return Err("invalid attempt route entries".into());
    }
    Ok(route)
}

fn route(plan: &Value, chosen: &Value, native: bool) -> Result<Route, String> {
    let candidates: BTreeMap<_, _> = plan["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row["leg"].as_str()?, row)))
        .collect();
    let legs: Vec<_> = plan["legs"].as_array().into_iter().flatten().collect();
    let rejected: Vec<_> = plan["skipped"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["leg"].is_string() && row["reason"].is_string())
        .map(|row| json!({"leg":row["leg"],"reason":row["reason"]}))
        .collect();
    let mut scores: Vec<_> = legs
        .iter()
        .filter_map(|leg| {
            let id = leg["id"].as_str()?;
            let row = candidates.get(id).copied().unwrap_or(&Value::Null);
            Some(json!({
                "leg":id, "effort":leg["effort"], "u_core":row["u_core"],
                "p_source":row["p_source"], "n":row["n"]
            }))
        })
        .collect();
    scores.sort_by(|a, b| {
        let value = |row: &Value| row["u_core"].as_f64().unwrap_or(f64::NEG_INFINITY);
        value(b).total_cmp(&value(a))
    });
    scores.truncate(5);
    let baseline = |metric: &str, descending| {
        legs.iter()
            .filter_map(|leg| {
                let id = leg["id"].as_str()?;
                let value = candidates.get(id)?[metric].as_f64()?;
                Some((if descending { -value } else { value }, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)))
            .map(|(_, id)| id)
    };
    route_from_json(json!({
        "eligible_n": legs.len(), "rejected": rejected, "top5": scores, "chosen": chosen,
        "explore": plan["explore"].as_bool().unwrap_or(false),
        "pin": native || plan["p_source"] == "override",
        "baselines": {"static_v0":plan["static_v0"], "strongest":baseline("intelligence",true),
                      "cheapest":baseline("cost_per_task",false)}
    }))
}

pub(crate) fn terminal(run: &Value) -> bool {
    run["ended"].is_number()
        && !matches!(
            run["status"].as_str(),
            None | Some("running" | "queued" | "queue_claimed" | "dry_run")
        )
}

/// Classify the saved outcome, using native writer exit details before the shared rules.
fn exit_class(run: &Value, native: bool, note: &str) -> &'static str {
    let status = run["status"].as_str();
    let code = run["exit_code"].as_i64();
    if status == Some("completed") && code == Some(0) {
        return "ok";
    }
    if native {
        let reason = run["reason"].as_str().unwrap_or("");
        // The batch runner uses 4 for any failed step and saves its reason in the run record.
        let batch_failure = code == Some(4) && run["batch_steps_file"].is_string();
        match (status, code) {
            (Some("stopped"), _) => return "cancelled",
            (Some("refused"), Some(3)) => return "contract_defect",
            (_, Some(11)) => return "usage_limit",
            (_, Some(3)) => return "check_fail",
            (_, Some(4)) if !batch_failure => return "outage",
            _ if reason == "blocked_no_diff" => return "needs_input",
            _ if reason.starts_with(crate::native_writer::FAST_CHECKS_BUSY) => return "outage",
            _ if reason.starts_with("fast checks failed")
                || (batch_failure && reason.starts_with("plangraph fast-checks failed (")) =>
            {
                return "check_fail";
            }
            _ if !run["push_pending"].is_null()
                || reason.starts_with("push ")
                || reason.starts_with("no_commit: push fix left HEAD at ")
                || (batch_failure
                    && reason.starts_with("git exited ")
                    && reason.contains("error: failed to push some refs")) =>
            {
                return "merge_refused";
            }
            _ => {}
        }
    }
    match (status, note.split(':').next().unwrap_or("")) {
        (Some("succeeded"), _) if code == Some(0) => "ok",
        (Some("cancelled" | "killed"), _) => "cancelled",
        (Some("timeout" | "timed_out"), _) => "timeout",
        (Some("stalled" | "stalled_no_leg"), _) => "stall",
        (_, "usage_limit" | "credit_limit" | "quota_limited") => "usage_limit",
        (_, "outage" | "not_served_on_host") => "outage",
        (_, "check_fail") => "check_fail",
        (_, "writer_no_changes") => "no_change",
        (Some("refused"), _) => "contract_defect",
        _ => "worker_crash",
    }
}

/// Project a saved terminal run using the strongest available evidence for its leg and model.
pub(crate) fn project(run: Value) -> Result<Value, String> {
    if !terminal(&run) {
        return Ok(Value::Null);
    }
    let last = run["attempts"].as_array().and_then(|rows| {
        rows.iter().rev().find(|row| {
            row["leg"].is_object()
                && !matches!(
                    row["status"].as_str(),
                    None | Some("skipped" | "dry_run" | "running")
                )
                && row["served_witness_reason"] != "leg refused before launch"
        })
    });
    let native = run["run_kind"] == "native-codex";
    let harness = run["harness"]
        .as_str()
        .unwrap_or(if native { "codex" } else { "unwitnessed" });
    let plan = &run["plan"];
    let planned_legs = plan["legs"].as_array();
    let routed = planned_legs.is_some_and(|legs| !legs.is_empty());
    let fallback = json!({
        "id": if native { Some("native-codex") } else {
            run["leg"].as_str().or((!routed).then_some(harness))
        },
        "harness": harness, "effort": run["effort"]
    });
    let (leg, witness) = if let Some(last) = last {
        (&last["leg"], last)
    } else if run["chosen_leg"].is_object() {
        (&run["chosen_leg"], &run)
    } else {
        // The launcher sets launching_leg before seat admission. Only the child supplies a PID.
        let launching = run["launching_leg"]
            .as_str()
            .filter(|_| {
                run["job_id"].as_str().is_some_and(|id| !id.is_empty())
                    && run["pid"].as_u64().is_some_and(|pid| pid > 0)
            })
            .and_then(|id| planned_legs?.iter().find(|leg| leg["id"] == id));
        (launching.unwrap_or(&fallback), &run)
    };
    for name in ["run_id", "host", "role"] {
        if !run[name].as_str().is_some_and(|value| !value.is_empty()) {
            return Err(format!("spawn record missing {name}"));
        }
    }
    let effort = &plan["effort"];
    let note = witness["skip_reason"]
        .as_str()
        .or_else(|| run["reason"].as_str())
        .unwrap_or("");
    // Keeper counts characters and refuses the entire row if a model ID exceeds its field limit.
    let requested_model = leg["model"]
        .as_str()
        .or_else(|| run["requested_model"].as_str())
        .or_else(|| run["model"].as_str())
        .filter(|model| model.chars().nth(512).is_none());
    // A refusal before the start records no start time. The keeper requires one, and a refused
    // delivery is never sent again: such a run lasted no time.
    let started = Some(&run["started"])
        .filter(|at| at.is_number())
        .unwrap_or(&run["ended"]);
    Ok(json!({
        "attempt_id":run["run_id"], "role":run["role"], "host":run["host"],
        "card_key":run["item_key"].as_str().filter(|key| crate::records::valid_item(key)),
        "harness":leg["harness"].as_str().unwrap_or(harness),
        "leg":leg["id"].as_str().or_else(|| fallback["id"].as_str()).unwrap_or("unwitnessed"),
        "requested_model":requested_model,
        "served_model":witness["served_model"].as_str().unwrap_or("unwitnessed"), "effort":leg["effort"],
        "level":effort["level"], "level_reason":effort["reason"],
        "bucket":effort["bucket"],
        "task_class":effort["task_class"].as_str().or_else(|| run["task_class"].as_str()).unwrap_or("adhoc"),
        "risk_band":effort["risk_band"],
        "plan_hash":crate::pyjson::card_hash(plan), "route":route(plan, &leg["id"], native)?,
        "started":started, "ended":run["ended"], "exit_class":exit_class(&run, native, note),
        "tokens_in":witness["usage"]["input_tokens"], "tokens_out":witness["usage"]["output_tokens"],
        "cost":witness["usage"]["cost"]
    }))
}

pub(crate) fn execute(verb: &str, args: Vec<String>, out: &mut dyn Write) -> Result<(), String> {
    if !args.is_empty() {
        return Err(format!("{verb} takes JSON on stdin"));
    }
    let input = serde_json::from_reader(std::io::stdin().lock()).map_err(|e| e.to_string())?;
    let value = match verb {
        "project-spawn-attempt" => project(input).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(UNPROJECTABLE_EXIT);
        }),
        "validate-attempt-route" => json!(route_from_json(input)?),
        _ => return Err("unknown attempt command".into()),
    };
    writeln!(out, "{value}").map_err(|e| e.to_string())
}
