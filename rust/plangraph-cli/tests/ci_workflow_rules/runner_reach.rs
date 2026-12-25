//! What no job of any workflow may do with a self-hosted runner, whatever its approved placement says.
use super::*;

/// Lower-case text in `runs-on` that can resolve to a pool or per-runner label.
const POOL_SOURCES: [&str; 5] = [
    "queue-linux-runner",
    "plangraph-queue-",
    "plangraph-linux-",
    "outputs.runner-label",
    "vars.ci_queue_",
];
const MERGE_GROUP: &str = "github.event_name == 'merge_group'";
/// The only triggers under which a job may ask for a self-hosted runner. Under any other one, as after
/// `workflow_run` or `issue_comment`, an outside person can start a run that the fork guard lets through.
const RUNNER_TRIGGERS: [&str; 5] = [
    "merge_group",
    "pull_request",
    "push",
    "schedule",
    "workflow_dispatch",
];

/// The labels of GitHub's own runners.
fn hosted_labels() -> Regex {
    Regex::new(r"^(?:ubuntu|windows|macos)-(?:latest|[0-9.]+)$").unwrap()
}

/// Check every job of one parsed workflow: what can reach a runner first, then the approved placements.
pub(super) fn check_jobs(relative: &str, workflow: &Value) -> Result<(), String> {
    let hosted = hosted_labels();
    for (id, job) in jobs(workflow) {
        if let Some(reason) = violation(workflow, job) {
            return Err(format!("{reason} at {relative}/{id}"));
        }
        if !allowed_runner(relative, id, &job["runs-on"], &hosted) {
            return Err(format!("invalid workflow runner at {relative}/{id}"));
        }
    }
    Ok(())
}

/// Name why a job may let outside pull request code onto a self-hosted runner, if it may.
/// Indirect routes (a matrix, a renamed output) are left to the exact placements of `allowed_runner`.
pub(super) fn violation(workflow: &Value, job: &Value) -> Option<&'static str> {
    let events: Vec<&str> = match &workflow["on"] {
        Value::String(event) => vec![event],
        Value::Array(events) => events.iter().filter_map(Value::as_str).collect(),
        Value::Object(events) => events.keys().map(String::as_str).collect(),
        _ => vec![],
    };
    let named = !events.is_empty() && events.iter().all(|e| RUNNER_TRIGGERS.contains(e));
    let hosted = hosted_labels();
    // Another repository's workflow places its own jobs, so no trigger makes it checkable.
    let local = job["uses"].as_str().is_some_and(|u| u.starts_with("./"));
    if job.get("uses").is_some() && !local {
        return Some("reusable workflow of another repository, its runner cannot be checked");
    }
    if !local && strings(&job["runs-on"]).is_empty() {
        return Some("job names neither a runner nor a reusable workflow");
    }
    // A called workflow of this repository is checked as a file of its own.
    let stays_hosted = match job["runs-on"].as_str() {
        Some(label) => hosted.is_match(label),
        None => local,
    };
    if !named && !stays_hosted {
        return Some("self-hosted runner under a trigger that is not allowed");
    }
    let outside = events.contains(&"pull_request");
    let condition = expression(job["if"].as_str().unwrap_or_default());
    let merge_only =
        split_top(condition, "||").len() == 1 && split_top(condition, "&&").contains(&MERGE_GROUP);
    let pool = |e: &str| {
        let e = e.to_ascii_lowercase();
        POOL_SOURCES.iter().any(|source| e.contains(source))
    };
    let variable = Regex::new(r"(?i)vars\.\w*(label|pool|runner)").unwrap();
    let variable = |e: &str| variable.is_match(e);
    for label in strings(&job["runs-on"]) {
        let text = expression(label);
        if text.to_ascii_lowercase().contains("self-hosted") {
            return Some("plain self-hosted label");
        }
        if variable(text) && !only_behind(text, FORK_GUARD, &variable) {
            return Some("self-hosted label variable without the fork guard");
        }
        if outside && !merge_only {
            if !only_behind(text, MERGE_GROUP, &pool) {
                return Some("pool label reachable from a pull request");
            }
            if !label.contains("${{") && !hosted.is_match(label) {
                return Some("self-hosted label reachable from a pull request");
            }
        }
    }
    None
}

/// Every string in a scalar, list or group form of `runs-on`.
fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(items) => items.values().flat_map(strings).collect(),
        _ => vec![],
    }
}

/// Drop the `${{ }}` wrapper of a workflow expression.
fn expression(text: &str) -> &str {
    let text = text.trim();
    text.strip_prefix("${{")
        .and_then(|t| t.strip_suffix("}}"))
        .map_or(text, str::trim)
}

/// Whether every way `expr` can yield a `sought` value passes the `guard` conjunct; unknown shapes do not.
fn only_behind(expr: &str, guard: &str, sought: &dyn Fn(&str) -> bool) -> bool {
    if !sought(expr) {
        return true;
    }
    let any = split_top(expr, "||");
    if any.len() > 1 {
        return any.iter().all(|e| only_behind(e, guard, sought));
    }
    let all = split_top(expr, "&&");
    if all.contains(&guard) {
        return true;
    }
    if all.len() > 1 {
        return all.iter().all(|e| only_behind(e, guard, sought));
    }
    // A negation is true or false, never a label.
    if expr.starts_with('!') {
        return true;
    }
    expr.strip_prefix('(')
        .and_then(|e| e.strip_suffix(')'))
        .is_some_and(|inner| only_behind(inner.trim(), guard, sought))
}

/// Split an expression at `operator` outside parentheses and string literals.
fn split_top<'a>(expr: &'a str, operator: &str) -> Vec<&'a str> {
    let (mut depth, mut quoted, mut start, mut parts) = (0_i32, false, 0, vec![]);
    for (at, c) in expr.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ if !quoted && depth == 0 && at >= start && expr[at..].starts_with(operator) => {
                parts.push(expr[start..at].trim());
                start = at + operator.len();
            }
            _ => {}
        }
    }
    parts.push(expr[start..].trim());
    parts
}

/// The committed workflows pass; each planted route from a pull request to a runner is refused.
#[test]
fn pool_runners_are_unreachable_from_outside_pull_requests() {
    assert_eq!(check_workflow_runner_labels(&root()), Ok(()));
    let tests = workflow();
    let plant = |job: &str, runs_on: Value| {
        let mut copy = tests.clone();
        copy["jobs"][job]["runs-on"] = runs_on;
        check_jobs(TESTS, &copy)
    };
    let refused = |result: Result<(), String>, reason: &str, job: &str| {
        let error = result.unwrap_err();
        assert!(error.starts_with(reason) && error.ends_with(job), "{error}");
    };
    let pool = "pool label reachable from a pull request";
    for job in ["helper", "rust", "rust-spike"] {
        let (runner, _) = queue_jobs::expected(job).unwrap();
        let unmerged = runner.replacen(&format!("{MERGE_GROUP} && "), "", 1);
        assert_ne!(unmerged, runner);
        refused(plant(job, json!(unmerged)), pool, &format!("/{job}"));
    }
    // A test shard may not take the pool expression of a job that may.
    let (runner, _) = queue_jobs::expected("rust").unwrap();
    let shards = runner.replace("' rust '", "format(' rust-test-{0} ', matrix.shard)");
    let exact = "invalid workflow runner";
    refused(plant("rust-test", json!(shards)), exact, "/rust-test");
    // The fixtures build is merge-only by its own `if`: without the guard there and in `runs-on`, a pull
    // request would reach the pool.
    let job = "postgres-fixtures-build";
    let (runner, _) = queue_jobs::expected(job).unwrap();
    let unmerged = runner.replacen(&format!("{MERGE_GROUP} && "), "", 1);
    let mut open = tests.clone();
    let condition = open["jobs"][job]["if"].as_str().unwrap();
    let condition = condition.replacen(&format!(" && {MERGE_GROUP}"), "", 1);
    open["jobs"][job]["if"] = json!(condition);
    open["jobs"][job]["runs-on"] = json!(unmerged);
    refused(check_jobs(TESTS, &open), pool, &format!("/{job}"));
    refused(plant(job, json!(unmerged)), exact, &format!("/{job}"));
    for runs_on in [
        json!("plangraph-linux-tower"),
        json!(["Plangraph-Queue-test"]),
        json!({"labels": "plangraph-linux-ws"}),
        json!("${{ needs.select.outputs.queue-linux-runner }}"),
        json!("${{ !contains(vars.LABELS, 'plangraph-queue-') && 'plangraph-linux-tower' || 'ubuntu-24.04' }}"),
        json!(format!(
            "${{{{ {MERGE_GROUP} && 'ubuntu-24.04' || 'plangraph-linux-dell' }}}}"
        )),
    ] {
        refused(plant("rust-lint", runs_on), pool, "/rust-lint");
    }

    let legacy = tests["jobs"]["rust-lint"]["runs-on"].as_str().unwrap();
    let unguarded = legacy.replace(&format!(" && {FORK_GUARD}"), "");
    assert_ne!(unguarded, legacy);
    let fork = "self-hosted label variable without the fork guard";
    refused(plant("rust-lint", json!(unguarded)), fork, "/rust-lint");
    for runs_on in [json!("self-hosted"), json!(["Self-Hosted", "linux"])] {
        refused(
            plant("rust-lint", runs_on),
            "plain self-hosted label",
            "/rust-lint",
        );
    }

    // The fork guard is true under every trigger but `pull_request`, whoever caused the run.
    let untrusted = "self-hosted runner under a trigger that is not allowed";
    let generic = json!({"runs-on": ["linux", "x64"]});
    for trigger in [
        "workflow_run",
        "pull_request_target",
        "issue_comment",
        "issues",
        "workflow_call",
    ] {
        let mut planted = tests.clone();
        planted["on"][trigger] = Value::Null;
        refused(check_jobs(TESTS, &planted), untrusted, "");
        for job in [
            &tests["jobs"]["rust-lint"],
            &tests["jobs"]["rust-spike"],
            &generic,
        ] {
            assert_eq!(violation(&planted, job), Some(untrusted), "{trigger}");
        }
        assert_eq!(violation(&planted, &tests["jobs"]["select"]), None);
    }
    for on in [
        json!("workflow_run"),
        json!(["push", "workflow_run"]),
        Value::Null,
    ] {
        assert_eq!(violation(&json!({ "on": on }), &generic), Some(untrusted));
    }

    // Another repository's workflow places its own jobs, so no trigger makes it checkable.
    let external = "reusable workflow of another repository, its runner cannot be checked";
    let unplaced = "job names neither a runner nor a reusable workflow";
    let remote = json!("fixture/project/.github/workflows/run.yml@main");
    for trigger in ["pull_request", "push", "workflow_run"] {
        let on = json!({ "on": trigger });
        for uses in [remote.clone(), json!(["./x.yml"]), Value::Null] {
            let call = json!({ "uses": uses });
            assert_eq!(violation(&on, &call), Some(external), "{trigger} {call}");
        }
        let local = json!({"uses": "./.github/workflows/x.yml"});
        assert_eq!(violation(&on, &local), None, "{trigger}");
        for job in [json!({"steps": []}), json!({"runs-on": []})] {
            assert_eq!(violation(&on, &job), Some(unplaced), "{trigger} {job}");
        }
    }
    let mut called = tests.clone();
    called["jobs"]["rust-lint"] = json!({ "uses": remote });
    refused(check_jobs(TESTS, &called), external, "/rust-lint");

    // A generic label reaches a self-hosted runner too.
    let literal = "self-hosted label reachable from a pull request";
    refused(
        plant("rust-lint", json!(["linux", "x64"])),
        literal,
        "/rust-lint",
    );
    assert_eq!(
        violation(&tests, &json!({"runs-on": "x64", "if": MERGE_GROUP})),
        None
    );
    let mut canary = load(SUPPORT);
    canary["on"]["pull_request"] = Value::Null;
    refused(check_jobs(SUPPORT, &canary), pool, "/runner-canary");

    let mut queued = tests["jobs"]["rust-lint"].clone();
    queued["runs-on"] = json!("plangraph-queue-test");
    assert_eq!(violation(&tests, &queued), Some(pool));
    queued["if"] = json!(format!(
        "{MERGE_GROUP} && needs.select.outputs.rust == 'true'"
    ));
    assert_eq!(violation(&tests, &queued), None);
    queued["if"] = json!(format!("{MERGE_GROUP} || always()"));
    assert_eq!(violation(&tests, &queued), Some(pool));
}
