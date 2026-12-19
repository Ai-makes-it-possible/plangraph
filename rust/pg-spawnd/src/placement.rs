pub(crate) use crate::dispatch_probe::probe;
use crate::{
    adapter::Adapter,
    errors::{RefusalKind, ToolError},
};
use serde_json::{Map, Value};
use std::{io::Write, path::Path, time::Duration};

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
pub(crate) fn strings(
    args: &Args,
    key: &str,
    flag: &str,
    out: &mut Vec<String>,
) -> Result<(), ToolError> {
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
pub(crate) fn boolean(
    args: &Args,
    key: &str,
    flag: &str,
    out: &mut Vec<String>,
) -> Result<(), ToolError> {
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
    route_request(args, false).map(|(argv, _card_file)| argv)
}

fn route_request(
    args: &Args,
    revalidate: bool,
) -> Result<(Vec<String>, Option<tempfile::NamedTempFile>), ToolError> {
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
    let (card, card_file) = if card.len() > 24000 {
        if !revalidate {
            return Err(parameter("card too large for the route adapter"));
        }
        let card_error = |_: std::io::Error| {
            ToolError::Internal("could not store the prepared review card".into())
        };
        let mut file = tempfile::NamedTempFile::new().map_err(card_error)?;
        file.write_all(card.as_bytes()).map_err(card_error)?;
        let path = file
            .path()
            .to_str()
            .ok_or_else(|| ToolError::Internal("prepared review card path is not UTF-8".into()))?;
        (format!("@{path}"), Some(file))
    } else {
        (card, None)
    };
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
        card,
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
    argv.push("--json".into());
    Ok((argv, card_file))
}
/// Apply the Rust transport projection before native review selection and admission.
pub(crate) fn route(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    route_admitted(state, &args)
}

/// Plan with selectors already resolved by this request's admission pass.
pub(crate) fn route_admitted(state: &Path, args: &Args) -> Result<String, ToolError> {
    route_plan(state, args, false)
}

/// Check the exact prepared card, including path scope added when reserving a split seat.
pub(crate) fn revalidate_route(state: &Path, args: &Args) -> Result<String, ToolError> {
    crate::card_sandbox::check(args)?;
    let args = crate::leg_ref::admit(&crate::leg_ref::AdapterCatalog::new(state), args)?;
    route_plan(state, &args, true)
}

fn route_plan(state: &Path, args: &Args, revalidate: bool) -> Result<String, ToolError> {
    let (mut argv, _card_file) = route_request(args, revalidate)?;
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
    let text = run(state, argv, Duration::from_secs(30), false)?;
    let mut plan = serde_json::from_str(&text)
        .map_err(|_| ToolError::Internal("invalid route plan".into()))?;
    let role = args
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("implement");
    crate::dispatch_catalog::project(&mut plan, role, pg_worker_core::run::finalize::now());
    let text = crate::cli_review::select(args, plan.to_string())?;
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
    if args.get("role").and_then(Value::as_str) != Some("review") || args.contains_key("leg") {
        return Ok(text);
    }
    let mut plan: Value = serde_json::from_str(&text)
        .map_err(|_| ToolError::Internal("invalid review plan".into()))?;
    crate::review_health::demote(state, &mut plan, &crate::records::list_runs(state));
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
/// Native cards share Python's existing RAM/SSH admission, then one Rust lifecycle.
pub(crate) fn native_spawn(state: &Path, args: &Args) -> Result<Value, ToolError> {
    crate::card_sandbox::check(args)?;
    crate::spawn::validate(args)?;
    crate::dispatch_transport::selection(args)?;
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
    spawn_adapter(state, args, Vec::new())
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
    let pins: Vec<_> = ["leg", "model"]
        .into_iter()
        .filter_map(|key| args.get(key).and_then(Value::as_str))
        .collect();
    crate::dispatch_transport::compatibility_pins(state, &pins)?;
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
