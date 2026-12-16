use crate::{
    adapter::Adapter,
    errors::{RefusalKind, ToolError},
};
use serde_json::{Map, Value};
use std::{path::Path, time::Duration};
pub(crate) type Args = Map<String, Value>;
/// Budget for the spawn adapter to return a placement receipt before any caller wait.
pub(crate) const SPAWN_ADMISSION_TIMEOUT_SECS: f64 = 380.0;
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
/// Prepare the card and arguments shared by the adapter's route and spawn verbs.
pub(crate) fn route_args(args: &Args) -> Result<Vec<String>, ToolError> {
    route_args_for_card(args, route_card(args)?)
}

/// Apply site policy and resolve a registered diff reference to an adapter checkout.
pub(crate) fn route_card(args: &Args) -> Result<Value, ToolError> {
    crate::leg_ref::check_review_role(args)?;
    let mut card = args
        .get("card")
        .ok_or_else(|| ToolError::Key("card".into()))?
        .clone();
    let lab = crate::lab::Lab::load_or_warn();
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
    Ok(card)
}

/// Serialize a resolved card with the requested routing options.
pub(crate) fn route_args_for_card(args: &Args, card: Value) -> Result<Vec<String>, ToolError> {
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
    let text = route_plan(state, args)?;
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("implement");
    crate::route_utility_shadow::record(state, role, &text);
    Ok(text)
}
/// Select the local route and apply host-specific review evidence.
fn route_plan(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = &crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    let native_muse = std::env::var_os("PG_SPAWND_ADAPTER").is_none();
    let installed = native_muse && crate::muse::executable().is_some();
    let native_pair = installed
        && args.get("role") == Some(&Value::from("review"))
        && args["card"]["required_review_pair"] == true
        && args["card"]["review_parts"] != true;
    let mut card = route_card(args)?;
    if native_pair {
        // The legacy planner supplies admitted candidates for the native pair.
        card["required_review_pair"] = Value::Bool(false);
        card["repository_review_required"] = Value::Bool(true);
    }
    let mut argv = route_args_for_card(args, card)?;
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
    let prepared = run(state, argv, Duration::from_secs(30), false)?;
    let text = if native_muse || crate::muse::pinned(args) {
        let mut plan: Value =
            serde_json::from_str(&prepared).map_err(|_| parameter("invalid route plan"))?;
        let request = Value::Object(args.clone());
        let request = if installed {
            crate::launch::with_head_writers(&request, &crate::prompt::repos())?
        } else {
            request
        };
        crate::muse::extend_route(&mut plan, request.as_object().unwrap(), installed);
        if crate::muse::pinned(args) && !crate::muse::is_muse(&plan["first_leg"]) {
            return Err(parameter("pinned Muse leg is unavailable"));
        }
        if native_pair
            && !plan["review_seats"]
                .as_array()
                .into_iter()
                .flatten()
                .any(crate::muse::is_muse)
        {
            // Reapply the legacy pair policy when native Muse was ineligible.
            let mut legacy = route_args(args)?;
            if mode == pg_worker_core::work_mode::WorkMode::Auto {
                legacy.push("--writer-snapshot".into());
            }
            run(state, legacy, Duration::from_secs(30), false)?
        } else {
            plan.to_string()
        }
    } else {
        prepared
    };
    let text = crate::cli_review::select(args, text)?;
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
    if args.get("role").and_then(Value::as_str) != Some("review") {
        return Ok(text);
    }
    let mut plan: Value = serde_json::from_str(&text)
        .map_err(|_| ToolError::Internal("invalid review plan".into()))?;
    let records = crate::records::list_runs(state);
    crate::seat_admission::report_usage(&mut plan, &records);
    if args.contains_key("leg") {
        return Ok(plan.to_string());
    }
    crate::review_health::suppress_silent(
        &mut plan,
        &records,
        pg_worker_core::run::finalize::now(),
    );
    crate::review_health::demote(state, &mut plan, &records);
    Ok(plan.to_string())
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
    let mut legacy = args.clone();
    let explicit = legacy
        .get_mut("leg")
        .and_then(Value::as_array_mut)
        .map(|ids| {
            let before = ids.len();
            ids.retain(|id| id != &crate::muse::leg()["id"]);
            (ids.len() < before, ids.is_empty())
        });
    strings(&legacy, "leg", "--leg", &mut argv)?;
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
    let requested = explicit.is_some_and(|(native, _)| native)
        || args.get("all_writers") == Some(&Value::Bool(true))
        || (args
            .get("leg")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
            && crate::muse::executable().is_some());
    let mut result: Value =
        if explicit == Some((true, true)) && args.get("all_writers") != Some(&Value::Bool(true)) {
            serde_json::json!({"ok":true,"probes":[]})
        } else {
            serde_json::from_str(&run(state, argv, Duration::from_secs_f64(timeout), true)?)
                .map_err(|_| parameter("invalid probe response"))?
        };
    if requested {
        let probe = crate::muse::probe(Duration::from_secs_f64(
            args.get("timeout")
                .and_then(Value::as_f64)
                .unwrap_or(15.0)
                .min(585.0),
        ));
        result["ok"] = Value::Bool(result["ok"] == true && probe["ok"] == true);
        result["probes"]
            .as_array_mut()
            .ok_or_else(|| parameter("invalid probe rows"))?
            .push(probe);
    }
    Ok(result.to_string())
}

/// Validate and check the native card's whole scope before entering RAM/SSH placement.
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
    let extra =
        crate::lane_admit::card_keys(&args["card"], std::env::var("PLANGRAPH_SPAWN_ITEM").ok());
    let keys = pg_spawnd::lane_guard::launch_keys(args["prompt"].as_str().unwrap(), &extra)
        .map_err(parameter)?;
    crate::native_batch_admission::check(state, &args["card"], &keys)?;
    let _admission = crate::native_batch_admission::reserve(state, &args["card"], &keys)?;
    crate::native_batch_admission::check(state, &args["card"], &keys)?;
    spawn_adapter(state, args, Vec::new())
}

/// Explicit writer checkouts use the same admission and SSH transfer as the spawn CLI.
pub(crate) fn checkout_spawn(state: &Path, args: &Args) -> Result<Value, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    crate::spawn::validate(&args)?;
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .or_else(|| args["card"]["cwd"].as_str());
    if args.get("dry_run") != Some(&Value::Bool(true))
        && cwd
            .map(Path::new)
            .is_some_and(crate::base_admission::checkout_lacks_origin)
    {
        return Err(ToolError::Refused {
            kind: RefusalKind::Base(crate::base_admission::NO_ORIGIN_MAIN),
            message: crate::base_admission::MISSING_MAIN.into(),
            legs: vec![],
        });
    }
    let mut flags = Vec::new();
    if let Some(cwd) = args.get("cwd").filter(|cwd| !cwd.is_null()) {
        flags.extend([
            "--cwd".into(),
            cwd.as_str()
                .ok_or_else(|| parameter("cwd must be a string"))?
                .into(),
        ]);
    }
    if let Some(leg) = args.get("leg").and_then(Value::as_str) {
        flags.extend(["--leg".into(), leg.into()]);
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

/// Forward the validated spawn arguments to the Python admission owner.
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
    // The Python origin may wait five minutes for a worker before returning a receipt.
    let timeout = Duration::try_from_secs_f64(SPAWN_ADMISSION_TIMEOUT_SECS + wait)
        .map_err(|_| parameter("wait_seconds exceeds the supported adapter duration"))?;
    if wait > 0.0 {
        argv.extend(["--wait".into(), wait.to_string()]);
    }
    argv.extend(["--".into(), prompt.into()]);
    native_call(state, &argv, timeout)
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
