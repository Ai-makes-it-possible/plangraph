//! Low-trust CLI review provenance (rule 3.26), bound to a checked repository head.
use crate::{
    errors::ToolError,
    launch::LaunchSpec,
    placement::{parameter, Args},
};
use pg_worker_core::run::record::{RunRecord, Status};
use pg_worker_core::{
    review_split::{unquoted_lines, SeatVerdict},
    review_text::{answer_verdict, is_diagnostic_review, last_verdict_line},
};
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

#[path = "cli_review_binding.rs"]
mod binding;
pub(crate) use binding::{completed as binding_completed, Dispatch};

/// Join the review owner after its monitor stops. When cancellation races
/// with exit or timeout, the dispatch marker must fence another leg.
pub(crate) use pg_worker_core::review_completion::cleanup_owner_can_finish;

#[path = "review_route.rs"]
mod route;
pub(crate) use route::{align_single_seat, eligible, kind, select, NO_LEG, SONNET_HIGH_MODEL};
pub(crate) fn cwd(
    args: &Args,
    fallback: std::path::PathBuf,
) -> Result<std::path::PathBuf, ToolError> {
    let requested = args["card"]
        .get("cwd")
        .or_else(|| args["card"]["diff_ref"].get("repo"));
    let Some(requested) = requested else {
        return Ok(fallback);
    };
    let path = requested
        .as_str()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| parameter("CLI review cwd must be an existing absolute checkout"))?;
    Ok(path)
}

pub(crate) fn git(cwd: &Path, args: &[&str]) -> Result<String, ToolError> {
    let result = pg_worker_core::workspace_resolver::git_command(cwd)
        .args(args)
        .output()
        .map_err(|_| parameter("review repository unavailable"))?;
    if !result.status.success() {
        return Err(parameter("review repository unavailable"));
    }
    String::from_utf8(result.stdout)
        .map(|s| s.trim().into())
        .map_err(|_| parameter("invalid git output"))
}
fn clean_head(cwd: &Path) -> Result<String, ToolError> {
    if !git(cwd, &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err(parameter("CLI review requires a clean worktree"));
    }
    git(cwd, &["rev-parse", "HEAD"])
}

/// Allow a detached Sonnet review to use file tools without admitting local test execution.
pub(crate) fn read_only_claude(card: &Value, leg: &Value) -> bool {
    card["review_read_only"] == true
        && card["expected_test"].is_null()
        && leg["harness"] == "claude"
        && eligible(leg)
}

/// Find one option value in the prepared Claude command.
fn claude_option(argv: &[String], flag: &str) -> Result<Option<usize>, ToolError> {
    let assignment = format!("{flag}=");
    let mut matches = argv
        .iter()
        .enumerate()
        .filter(|(_, arg)| *arg == flag || arg.starts_with(&assignment));
    let Some((index, arg)) = matches.next() else {
        return Ok(None);
    };
    if arg != flag
        || matches.next().is_some()
        || argv
            .get(index + 1)
            .is_none_or(|value| value.starts_with("--"))
    {
        return Err(parameter("invalid Claude review permissions"));
    }
    Ok(Some(index + 1))
}

/// Restrict either prepared Claude review profile to file tools.
fn restrict_claude(launch: &mut LaunchSpec) -> Result<(), ToolError> {
    let tools = claude_option(&launch.argv, "--tools")?
        .ok_or_else(|| parameter("missing Claude review permissions"))?;
    launch.argv[tools] = "Read,Grep,Glob".into();
    let settings = claude_option(&launch.argv, "--settings")?;
    if let Some(index) = settings {
        let mut profile: Value = serde_json::from_str(&launch.argv[index])
            .map_err(|_| parameter("invalid Claude review settings"))?;
        let profile = profile
            .as_object_mut()
            .ok_or_else(|| parameter("invalid Claude review settings"))?;
        profile.insert(
            "permissions".into(),
            json!({
                "allow": ["Read", "Grep", "Glob"],
                "deny": ["Write", "Edit", "Bash", "mcp__*"],
            }),
        );
        // The launch profile's hooks only handle sandboxed Bash calls.
        profile.remove("hooks");
        launch.argv[index] = json!(profile).to_string();
    }
    for (flag, tools) in [
        ("--allowedTools", "Read,Grep,Glob"),
        ("--disallowedTools", "Write,Edit,Bash,mcp__*"),
    ] {
        match claude_option(&launch.argv, flag)? {
            Some(index) => launch.argv[index] = tools.into(),
            None if settings.is_none() => {
                return Err(parameter("missing Claude review permissions"))
            }
            None => {}
        }
    }
    if let Some(index) = claude_option(&launch.argv, "--append-system-prompt")? {
        launch.argv[index] =
            "Review with Read, Grep and Glob. Do not run commands or tests.".into();
    }
    if !launch.argv.iter().any(|arg| arg == "--restricted") {
        launch.argv.push("--restricted".into());
    }
    Ok(())
}

/// Bind the launch to the reviewed head and admit only its permitted tools.
pub(crate) fn prepare(
    args: &Args,
    launch: &mut LaunchSpec,
    leg: &Value,
) -> Result<Option<Dispatch>, ToolError> {
    let head = clean_head(&launch.cwd)?;
    let card = &args["card"];
    let reference = &card["diff_ref"];
    let expected = [card.get("head_sha"), reference.get("head_sha")];
    if expected
        .into_iter()
        .flatten()
        .any(|v| v.as_str() != Some(head.as_str()))
    {
        return Err(parameter("CLI review head does not match worktree"));
    }
    use pg_worker_core::fast_check_stamp as stamp;
    let reference_head = reference
        .get("head")
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| parameter("invalid review head"))
        })
        .transpose()?;
    let read_only = read_only_claude(card, leg);
    if read_only {
        if reference_head != Some(head.as_str())
            || reference["base"].as_str().is_none()
            || git(&launch.cwd, &["rev-parse", "--abbrev-ref", "HEAD"])? != "HEAD"
        {
            return Err(parameter(
                "read-only Claude review requires a detached exact-head checkout",
            ));
        }
        restrict_claude(launch)?;
    } else if let Some(lane) = reference_head.filter(|target| stamp::is_lane_target(target)) {
        stamp::fetch_lane_receipt(&launch.cwd, &head, lane).map_err(|err| {
            parameter(format!(
                "CLI review requires a green receipt for {lane}: {err}"
            ))
        })?;
    } else {
        if let Some(reference) = reference_head {
            let resolved = git(
                &launch.cwd,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{reference}^{{commit}}"),
                ],
            )?;
            if resolved != head {
                return Err(parameter("CLI review diff head does not match worktree"));
            }
        }
        let gitdir = git(&launch.cwd, &["rev-parse", "--absolute-git-dir"])?;
        let own = std::fs::read_to_string(Path::new(&gitdir).join("fast-checks").join(&head))
            .is_ok_and(|text| stamp::text_is_green(&text, &head));
        if !own && !stamp::green(&launch.cwd, &head) {
            return Err(parameter("CLI review requires fast-checks stamp for HEAD"));
        }
    }
    let old = launch
        .prompt
        .as_deref()
        .ok_or_else(|| parameter("missing review prompt"))?;
    pg_spawnd::batch_writer_brief::ensure_expanded(old).map_err(parameter)?;
    if !read_only {
        crate::pre_review::require_review_shell(launch, leg)?;
    }
    let mut dispatch = Dispatch::new(&launch.cwd, head, reference)?;
    dispatch.read_only = read_only;
    let access = if read_only {
        "Use Read, Grep, and Glob. Do not run commands or tests. "
    } else if leg["harness"] == "agy" {
        launch.argv.extend([
            "--settings".into(),
            json!({"permissions":{"allow":[
                "read_file(*)", "list_dir(*)", "grep_search(*)", "find_by_name(*)"
            ]}})
            .to_string(),
        ]);
        "Inspect this disposable checkout using file tools and read-only commands; run only bounded tests. "
    } else {
        ""
    };
    let prompt = dispatch.prompt(launch, leg, access, old)?;
    if launch.stdin.as_deref() == Some(old) {
        launch.stdin = Some(prompt.clone());
    } else {
        let mut event: Value = serde_json::from_str(launch.stdin.as_deref().unwrap_or(""))
            .map_err(|_| parameter("invalid CLI prompt transport"))?;
        if event["event"] != "user" || event["message"]["content"] != old {
            return Err(parameter("invalid CLI prompt transport"));
        }
        event["message"]["content"] = json!(prompt);
        launch.stdin = Some(event.to_string() + "\n");
    }
    launch.prompt = Some(prompt);
    Ok(Some(dispatch))
}

#[path = "cli_review_checkout.rs"]
mod checkout;
pub(crate) use checkout::{finish_checkout, isolate, verify_completion};

fn read_log(record: &RunRecord) -> std::io::Result<String> {
    let path = record.path().with_file_name("live.log");
    if std::fs::metadata(&path)?.len() > 8 * 1024 * 1024 {
        return Err(std::io::Error::other("review log too large"));
    }
    std::fs::read_to_string(path)
}

fn quota_args(record: &RunRecord, leg: &Value, card: &Value) -> Option<Vec<String>> {
    // stderr remains useful when logging failed, was disabled, or rotated away.
    let log = read_log(record).unwrap_or_default();
    let mut errors = Vec::new();
    let mut reset = None;
    for frame in log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        if frame["event"] == "result" && frame["result"]["status"] != "SUCCESS" {
            if let Some(error) = frame["result"]["error"].as_str() {
                errors.push(error.to_owned());
            }
        } else if frame["type"] == "result" && frame["is_error"] == true {
            if let Some(error) = frame["result"].as_str() {
                errors.push(error.to_owned());
            }
        } else if frame["type"] == "rate_limit_event" {
            use pg_worker_core::outcome::{
                markers::{scan, Input},
                Marker,
            };
            let line = frame.to_string();
            if scan(&Input {
                exit: 1,
                stdout: &line,
                stderr: "",
                headers: &[],
                response_date: None,
                ts: 0.0,
            })
            .is_some_and(|hit| matches!(hit.marker, Marker::Quota | Marker::RateLimit))
            {
                errors.push("Error: quota exceeded.".into());
                reset = frame["rate_limit_info"]["resetsAt"].as_f64();
            }
        }
    }
    if let Some(stderr) = record
        .get("stderr_tail")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        errors.push(stderr.to_owned());
    }
    if errors.is_empty() {
        return None;
    }
    let mut argv = vec![
        "quota-result".into(),
        "--model".into(),
        leg["model"].as_str()?.into(),
        "--harness".into(),
        leg["harness"].as_str()?.into(),
        "--error".into(),
        errors.join("\n").chars().take(8192).collect(),
    ];
    for field in ["account", "combo"] {
        if let Some(value) = card[field].as_str() {
            argv.push(format!("--{field}={value}"));
        }
    }
    if let Some(reset) = reset {
        argv.extend(["--reset-at".into(), reset.to_string()]);
    }
    Some(argv)
}

/// Bind canonical native CLI verdicts to the verified checkout and reported model.
pub(crate) fn finish(record: &mut RunRecord, status: Status, leg: &Value, card: &Value) {
    if record.get("role").and_then(Value::as_str) != Some("review")
        || !eligible(leg)
        || status == Status::DryRun
    {
        return;
    }
    let value = record.to_value();
    let binding = &value["review_binding"];
    let Some(state) = record
        .path()
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_owned)
    else {
        return;
    };
    let text = crate::review_artifacts::review_text(&state, &value).unwrap_or_default();
    let unavailable = leg["harness"] == "agy" && is_diagnostic_review(&text);
    if unavailable {
        record.set("verdict", json!("fail"));
        record.set("findings", json!(text));
        if record.get("reason").is_none_or(Value::is_null) {
            record.set("reason", json!("agy_review_no_output"));
        }
    }
    // Book provider errors through the existing store/parser, never answer prose.
    if unavailable
        || status != Status::Completed
        || text.is_empty()
        || last_verdict_line(&text).map(str::trim) == Some("VERDICT: HALT")
    {
        if let Some(argv) = quota_args(record, leg, card) {
            if !matches!(
                crate::adapter::Adapter(&state).run(&argv, Duration::from_secs(10)),
                Ok((0, _, _))
            ) {
                record.set("quota_record_error", json!(true));
            }
        }
        return;
    }
    let Some(head) = value["head_sha"].as_str() else {
        return;
    };
    let Some(cwd) = value["cwd"].as_str() else {
        return;
    };
    let checkout = value["review_checkout"].as_str().map(Path::new);
    if let Err(error) = checkout::verify_completion(Path::new(cwd), checkout, head, binding) {
        record.set("review_binding_error", json!(error));
        record.set("reason", json!("review_checkout_verification_failed"));
        record.set("exit_code", json!(1));
        let _ = record.transition(Status::Failed, pg_worker_core::run::finalize::now());
        return;
    }
    let reported_model = if leg["harness"] == "claude" {
        let Ok(log) = read_log(record) else {
            return;
        };
        let mut models = std::collections::BTreeSet::new();
        for frame in log
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        {
            let reported = if frame["type"] == "assistant" {
                frame["message"]["model"].as_str()
            } else if frame["type"] == "system" && frame["subtype"] == "init" {
                frame["model"].as_str()
            } else {
                None
            };
            if let Some(m) = reported {
                models.insert(m.to_owned());
            }
        }
        if models.len() != 1 {
            return;
        }
        let model = models.into_iter().next().unwrap();
        if !pg_worker_core::review_split::sonnet_model_matches(
            leg["model"].as_str().unwrap_or_default(),
            &model,
        ) {
            return;
        }
        Some(model)
    } else {
        None
    };
    let verdicts: Vec<_> = unquoted_lines(&text)
        .filter_map(|l| l.strip_prefix("VERDICT: "))
        .collect();
    let verdict = match (verdicts.as_slice(), answer_verdict(&value, &text)) {
        (["PASS"], Some(SeatVerdict::Pass)) => "pass",
        (["REQUEST_CHANGES"], Some(SeatVerdict::RequestChanges)) => "request_changes",
        (["FAIL"], Some(SeatVerdict::Fail)) => "fail",
        _ => return,
    };
    if verdict == "pass"
        && !read_only_claude(card, leg)
        && crate::review_test_evidence::required(leg)
        && crate::review_test_evidence::reported(&text).is_none()
    {
        record.set("stdout_tail", json!(text));
        record.set("verdict", json!("no_verdict"));
        record.set("review_status", json!("no_verdict"));
        record.set("reason", json!("review_tests_unavailable"));
        return;
    }
    let paths =
        crate::review_citation::diff_paths(Path::new(cwd), value["review_base"].as_str(), head);
    if verdict == "pass" && !crate::review_citation::names_file(&text, &paths) {
        record.set("stdout_tail", json!(text));
        record.set("verdict", json!("no_verdict"));
        record.set("review_status", json!("no_verdict"));
        record.set("reason", json!("weak_verdict"));
        return;
    }
    let gaming: Vec<_> = unquoted_lines(&text)
        .filter_map(|l| {
            l.strip_prefix("TEST-GAMING: ")
                .or_else(|| l.strip_prefix("TEST_GAMING: "))
        })
        .collect();
    record.set("request_side_model", leg["model"].clone());
    if let Some(model) = reported_model {
        record.set("served_model", json!(model));
        record.set("served_family", json!("anthropic"));
        record.set("witness_kind", json!("cli_reported"));
        record.set(
            "served_witness_reason",
            json!("CLI model report; no authenticated provider witness (rule 3.26)"),
        );
    } else {
        // The Agy result is review text, not an authenticated report of the model that served it.
        record.set("served_model", json!("unwitnessed"));
        record.set("served_family", json!("unwitnessed"));
        record.set("witness_kind", Value::Null);
        record.set(
            "served_witness_reason",
            json!("Agy CLI exposes no authenticated served-model telemetry"),
        );
    }
    record.set("stdout_tail", json!(text));
    record.set("verdict", json!(verdict));
    record.set(
        "findings",
        json!(text
            .lines()
            .take_while(|l| !l.starts_with("VERDICT:"))
            .collect::<Vec<_>>()
            .join("\n")),
    );
    record.set("test_gaming", json!(gaming.as_slice() != ["no"]));
    record.set("finish_reason", json!("stop"));
    let mut completion = json!({"head_sha":head,"finish_reason":"stop"});
    if !binding.is_null() {
        completion["review_binding"] = binding.clone();
    }
    record.set("completion", completion);
}
#[cfg(test)]
#[path = "cli_review_isolation_tests.rs"]
mod isolation_tests;
#[cfg(test)]
#[path = "cli_review_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cli_review_weak_tests.rs"]
mod weak_tests;
