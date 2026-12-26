use crate::{
    adapter::Adapter,
    errors::{RefusalKind, ToolError},
};
use serde_json::{Map, Value};
use std::{path::Path, time::Duration};
pub(crate) type Args = Map<String, Value>;

#[cfg(test)]
#[path = "placement_validation_tests.rs"]
mod validation_tests;

pub(crate) fn parameter(message: impl Into<String>) -> ToolError {
    ToolError::Refused {
        kind: RefusalKind::Parameter,
        message: message.into(),
        legs: vec![],
    }
}
fn strings(args: &Args, key: &str, flag: &str, out: &mut Vec<String>) -> Result<(), ToolError> {
    if let Some(value) = args.get(key) {
        let values = value
            .as_array()
            .filter(|v| v.iter().all(Value::is_string))
            .ok_or_else(|| parameter(format!("{key} must be an array of strings")))?;
        for value in values {
            out.extend([flag.into(), value.as_str().unwrap().into()]);
        }
    }
    Ok(())
}
fn boolean(args: &Args, key: &str, flag: &str, out: &mut Vec<String>) -> Result<(), ToolError> {
    if let Some(value) = args.get(key) {
        if value
            .as_bool()
            .ok_or_else(|| parameter(format!("{key} must be a bool")))?
        {
            out.push(flag.into());
        }
    }
    Ok(())
}
pub(crate) fn run(
    state: &Path,
    argv: Vec<String>,
    timeout: Duration,
    probe: bool,
) -> Result<String, ToolError> {
    let (code, bytes, line) = Adapter(state).run(&argv, timeout)?;
    let object = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(Value::is_object);
    let printed = || String::from_utf8_lossy(&bytes).trim().to_owned();
    match code {
        0 => object
            .map(|_| printed())
            .ok_or_else(|| ToolError::Internal("route adapter returned invalid output".into())),
        1 if probe => object.map(|_| printed()).ok_or_else(|| parameter(line)),
        1 => Err(ToolError::Value(line)),
        2 | 3 => Err(ToolError::Refused {
            kind: if code == 2 {
                RefusalKind::Spawn
            } else {
                RefusalKind::Benchmark
            },
            message: object
                .as_ref()
                .and_then(|value| value["error"].as_str())
                .filter(|_| {
                    code == 2
                        && argv
                            .windows(2)
                            .any(|pair| pair[0] == "--role" && pair[1] == "research")
                })
                .map(pg_worker_core::redact::redact)
                .unwrap_or_else(|| {
                    if line.is_empty() {
                        "spawn refused".into()
                    } else {
                        line
                    }
                }),
            legs: vec![],
        }),
        n => Err(ToolError::Internal(format!(
            "route adapter failed (exit {n})"
        ))),
    }
}
/// Build planner arguments, translating a validated registered comparison into the adapter's form.
pub(crate) fn route_args(args: &Args) -> Result<Vec<String>, ToolError> {
    crate::leg_ref::check_review_role(args)?;
    let mut card = args
        .get("card")
        .ok_or_else(|| ToolError::Key("card".into()))?
        .clone();
    let lab = crate::lab::Lab::load().map_err(parameter)?;
    if lab.enabled {
        crate::lab::guard_prompt_with(&lab, &card, &crate::prompt::repos())?;
    }
    crate::lab::protect_card(&mut card, &lab)?;
    let reference = &card["diff_ref"];
    if reference.get("repo_id").is_some() {
        let diff = serde_json::from_value::<pg_worker_core::workspace::DiffRef>(reference.clone())
            .map_err(|_| parameter("invalid registered-repository diff_ref"))?;
        crate::prompt_git::validate(&diff)
            .map_err(|_| parameter("invalid registered-repository diff_ref"))?;
        let repos = crate::prompt::repos();
        let repo = repos
            .get(&diff.repo_id)
            .ok_or_else(|| parameter("unknown registered repository in diff_ref"))?;
        card["diff_ref"] = serde_json::json!({
            "repo": repo.root, "base": diff.base_sha, "head": diff.head_sha,
        });
        if let Some(paths) = diff.paths {
            card["diff_ref"]["paths"] = serde_json::json!(paths);
        }
    }
    let card = card.to_string();
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or(if args.contains_key("role") {
            ""
        } else {
            "implement"
        });
    if !["implement", "review", "orchestrate", "research"].contains(&role) {
        return Err(parameter(
            "role must be implement, review, orchestrate or research",
        ));
    }
    let mut argv = vec![
        "route".into(),
        "--card".into(),
        card.clone(),
        "--role".into(),
        role.into(),
    ];
    strings(args, "writer_families", "--exclude-family", &mut argv)?;
    if let Some(value) = args.get("review_of") {
        argv.extend([
            "--review-of".into(),
            value
                .as_str()
                .ok_or_else(|| parameter("review_of must be a string"))?
                .into(),
        ]);
    }
    boolean(args, "require_bench", "--require-bench", &mut argv)?;
    if let Some(value) = args.get("bench_db") {
        argv.extend([
            "--bench-db".into(),
            value
                .as_str()
                .ok_or_else(|| parameter("bench_db must be a string"))?
                .into(),
        ]);
    }
    if card.len() > 24000 {
        return Err(parameter("card too large for the route adapter"));
    }
    argv.push("--json".into());
    Ok(argv)
}
pub(crate) fn route(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = &crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    let mut argv = route_args(args)?;
    let fallback = std::env::current_dir().map_err(|e| ToolError::Internal(e.to_string()))?;
    let repo = args["card"]
        .get("repo")
        .or_else(|| args["card"].get("cwd"))
        .or_else(|| args["card"]["diff_ref"].get("repo"))
        .and_then(Value::as_str)
        .map(Path::new)
        .unwrap_or(&fallback);
    let mode = crate::work_mode_config::configured_mode(repo).map_err(parameter)?;
    if mode == pg_worker_core::work_mode::WorkMode::Auto {
        argv.push("--writer-snapshot".into());
    }
    crate::place::observe_route(
        state,
        args.get("role")
            .and_then(Value::as_str)
            .unwrap_or("implement"),
    );
    let text = crate::cli_review::select(args, run(state, argv, Duration::from_secs(30), false)?)?;
    let lab = crate::lab::Lab::load().map_err(parameter)?;
    let text = if lab.enabled {
        let repos = crate::prompt::repos();
        let mut route: Value = serde_json::from_str(&text)
            .map_err(|_| ToolError::Internal("invalid route plan".into()))?;
        crate::lab::guard_route(&lab, crate::lab::repo(&args["card"], &repos), &mut route)?;
        route.to_string()
    } else {
        text
    };
    let text = resolve_work_mode(mode, &text)?;
    let text = crate::seat_admission::stamp_route(text, crate::seat_admission::clock())?;
    // A named leg is the caller's choice: neither health pass moves it.
    if args.contains_key("leg") {
        if role_is_local_comparison(args) {
            let mut plan: Value = serde_json::from_str(&text)
                .map_err(|_| ToolError::Internal("invalid comparison route".into()))?;
            let selected = args.get("leg").and_then(Value::as_str);
            let leg = plan["legs"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|leg| leg["id"].as_str() == selected && leg["tool_mode"] == "tools")
                .cloned()
                .ok_or_else(|| {
                    parameter("not_served_on_host: native comparison leg unavailable")
                })?;
            plan["first_leg"] = leg.clone();
            plan["legs"] = serde_json::json!([leg]);
            return Ok(plan.to_string());
        }
        return Ok(text);
    }
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("implement");
    let text = if role == "review" {
        let mut plan: Value = serde_json::from_str(&text)
            .map_err(|_| ToolError::Internal("invalid review plan".into()))?;
        let records = crate::records::list_runs(state);
        crate::review_health::suppress_silent(
            &mut plan,
            &records,
            pg_worker_core::run::finalize::now(),
            |names| {
                use pg_worker_core::writer_families::{keeper_families, python_command};
                keeper_families(names, &|| python_command(None))
            },
        );
        crate::review_health::demote(state, &mut plan, &records);
        // The one refusal filter of a route: first admission, queue polls and cover routes.
        crate::review_part_executor::stop::skip_refused(state, args, &mut plan);
        plan.to_string()
    } else {
        text
    };
    crate::overlay::apply(state, role, text)
}

/// Comparisons on the writer owner must keep their selected leg across every route refresh.
pub(crate) fn role_is_local_comparison(args: &Args) -> bool {
    args.get("role").is_some_and(|role| role == "review")
        && args["card"]["native_review_local"] == true
}

fn resolve_work_mode(
    mode: pg_worker_core::work_mode::WorkMode,
    text: &str,
) -> Result<String, ToolError> {
    use pg_worker_core::{
        work_mode::WorkMode,
        work_mode_auto::{resolve, WriterLeg},
    };
    let mut plan: Value = serde_json::from_str(text)
        .map_err(|_| ToolError::Internal("invalid work mode route".into()))?;
    let snapshot = plan
        .as_object_mut()
        .unwrap()
        .remove("work_mode_writer_legs");
    let legs: Vec<WriterLeg> = if mode == WorkMode::Auto {
        serde_json::from_value(snapshot.ok_or_else(|| parameter("missing writer snapshot"))?)
            .map_err(|_| parameter("invalid writer snapshot"))?
    } else {
        vec![]
    };
    let result = resolve(mode, &legs);
    plan["work_mode"] = serde_json::to_value(result.work_mode).unwrap();
    plan["work_mode_reason"] = Value::String(result.work_mode_reason);
    Ok(plan.to_string())
}
pub(crate) fn probe(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::leg_ref::check_review_role(args)?;
    let mut argv = vec!["probe".into()];
    strings(args, "leg", "--leg", &mut argv)?;
    boolean(args, "all_writers", "--all-writers", &mut argv)?;
    let mut timeout = 30.0;
    if let Some(value) = args.get("timeout") {
        let n = value
            .as_f64()
            .filter(|n| *n > 0.0)
            .ok_or_else(|| parameter("timeout must be a number > 0"))?;
        timeout = (n + 15.0).clamp(30.0, 600.0);
        argv.extend(["--timeout".into(), value.to_string()]);
    }
    argv.push("--json".into());
    run(state, argv, Duration::from_secs_f64(timeout), true)
}

/// Native cards share Python's existing RAM/SSH admission, then one Rust lifecycle.
pub(crate) fn native_spawn(state: &Path, args: &Args) -> Result<Value, ToolError> {
    crate::card_sandbox::check(args)?;
    crate::spawn::validate(args)?;
    if !args["card"]
        .get("repo")
        .and_then(Value::as_str)
        .is_some_and(|repo| !repo.trim().is_empty() && Path::new(repo).is_absolute())
    {
        return Err(parameter("native-codex requires an absolute card.repo"));
    }
    if args.get("dry_run") == Some(&Value::Bool(true)) {
        return Err(parameter("native-codex dry_run is not supported"));
    }
    if args.get("cwd").is_some_and(|v| !v.is_null())
        || args["card"].get("cwd").is_some()
        || args.get("run_worktree") == Some(&Value::Bool(true))
    {
        return Err(parameter("native-codex owns its worktree; use card.repo"));
    }
    if args.get("role").is_some_and(|role| role != "implement") {
        return Err(parameter("native-codex requires implement role"));
    }
    crate::native_writer_host::check_launch_card(&args["card"]).map_err(parameter)?;
    let mut args = args.clone();
    native_base_default(args.get_mut("card").unwrap());
    spawn_adapter(state, &args, Vec::new())
}

/// Supply the forge ref at the Rust boundary shared by both spawn entry points.
pub(crate) fn native_base_default(card: &mut Value) -> bool {
    if card["run_kind"] == "native-codex" && card["base_ref"].as_str().is_none_or(str::is_empty) {
        card["base_ref"] = Value::from("refs/heads/main");
        true
    } else {
        false
    }
}

/// Explicit writer checkouts use the same admission and SSH transfer as the spawn CLI.
pub(crate) fn checkout_spawn(state: &Path, args: &Args) -> Result<Value, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    crate::spawn::validate(&args)?;
    let mut flags = Vec::new();
    if let Some(cwd) = args.get("cwd").filter(|cwd| !cwd.is_null()) {
        flags.extend([
            "--cwd".into(),
            cwd.as_str()
                .ok_or_else(|| parameter("cwd must be a string"))?
                .into(),
        ]);
    }
    if let Some(leg) = args.get("leg").filter(|leg| !leg.is_null()) {
        flags.extend([
            "--leg".into(),
            leg.as_str()
                .ok_or_else(|| parameter("leg must be a string"))?
                .into(),
        ]);
    }
    for (key, flag) in [
        ("dry_run", "--dry-run"),
        ("run_worktree", "--run-worktree"),
        ("no_fallthrough", "--no-fallthrough"),
    ] {
        boolean(&args, key, flag, &mut flags)?;
    }
    spawn_adapter(state, &args, flags)
}

/// Admit through the compatibility adapter and then wait on the dispatcher owner view.
fn spawn_adapter(state: &Path, args: &Args, flags: Vec<String>) -> Result<Value, ToolError> {
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .ok_or_else(|| parameter("prompt must be a string"))?;
    let mut argv = route_args(args)?;
    argv[0] = "spawn".into();
    argv.extend(flags);
    let wait = args
        .get("wait_seconds")
        .map(|wait| {
            wait.as_f64()
                .filter(|n| *n >= 0.0)
                .ok_or_else(|| parameter("wait_seconds must be a number >= 0"))
        })
        .transpose()?
        .unwrap_or(0.0);
    // Preserve the adapter duration limit before admission can start a run.
    Duration::try_from_secs_f64(380.0 + wait)
        .map_err(|_| parameter("wait_seconds exceeds the supported adapter duration"))?;
    argv.extend(["--".into(), prompt.into()]);
    // The origin may wait five minutes for a worker before returning a receipt.
    let mut record = native_call(state, &argv, Duration::from_secs(380))?;
    crate::run_owner_client::wait_spawn(state, &mut record, Duration::from_secs_f64(wait))?;
    Ok(record)
}
fn native_call(state: &Path, argv: &[String], timeout: Duration) -> Result<Value, ToolError> {
    let (code, bytes, line) = Adapter(state).run(argv, timeout)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|record| record["run_id"].is_string())
        .ok_or_else(|| match code {
            2 | 3 => ToolError::Refused {
                kind: match (code, crate::lane_admit::refusal_reason(&line)) {
                    (2, Some(reason)) => RefusalKind::Lane(reason),
                    (2, None) => RefusalKind::Spawn,
                    _ => RefusalKind::Benchmark,
                },
                message: if line.is_empty() {
                    "spawn refused".into()
                } else {
                    line
                },
                legs: vec![],
            },
            1 => ToolError::Value(line),
            _ => ToolError::Internal(format!("native operation returned no run record: {line}")),
        })
}
/// The Python owner already handles target-host refresh and proven cancellation.
pub(crate) fn owner_control(state: &Path, record: &Value, verb: &str) -> Result<Value, ToolError> {
    if !["result", "cancel"].contains(&verb) {
        return Err(parameter("invalid run control verb"));
    }
    let id = record["run_id"]
        .as_str()
        .filter(|id| pg_worker_core::run::record::valid_run_id(id))
        .ok_or_else(|| parameter("invalid run id"))?;
    let result = native_call(state, &[verb.into(), id.into()], Duration::from_secs(30))?;
    if result["run_id"] != id || result["run_kind"] != record["run_kind"] {
        return Err(ToolError::Internal(
            "spawn owner returned a different run".into(),
        ));
    }
    Ok(result)
}
