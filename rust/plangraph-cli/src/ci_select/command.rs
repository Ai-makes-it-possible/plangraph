//! GitHub workflow entry points for suite selection and gating.
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::{env, fs};

use pg_worker_core::git::{git, git_bytes};
use serde_json::Value;

use super::{
    affected, args::Args, by_base, dispatch, entry, evidence, facts, gate, guards, merge_only,
    selection, test_loss,
};

/// Append a GitHub Actions output or environment record.
pub(super) fn append(variable: &str, data: &str) -> Result<(), String> {
    let path = env::var_os(variable)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("{variable} is required"))?;
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut out| out.write_all(data.as_bytes()))
        .map_err(|error| format!("{variable}: {error}"))
}

/// Normalize a NUL-separated Git path listing.
pub(super) fn paths(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect()
}

/// Determine whether all first-parent changes in a pushed merge are text.
fn text_merge(root: &Path, head: &str) -> bool {
    if head.is_empty() {
        return false;
    }
    let Ok(parents) = git(root, &["rev-list", "--parents", "-n1", head]) else {
        return false;
    };
    if parents.split_whitespace().count() < 3 {
        return false;
    }
    let Ok(diff) = git_bytes(
        root,
        &[
            "diff",
            "--no-renames",
            "--name-only",
            "-z",
            &format!("{head}^1"),
            head,
        ],
    ) else {
        return false;
    };
    !diff.is_empty()
        && paths(&diff)
            .iter()
            .all(|p| !p.contains('\u{fffd}') && selection::is_text(p))
}

/// Record workflow selection in the same order as the job outputs.
pub(super) fn write_selection(
    selected: [bool; 8],
    affected: bool,
    packages: &[String],
    proof: Option<&str>,
    duplicate: Option<&str>,
) -> String {
    let mut output = String::new();
    for (job, enabled) in selection::KEYS.into_iter().zip(selected) {
        output.push_str(&format!("{job}={enabled}\n"));
    }
    if affected {
        output.push_str("affected=true\n");
    }
    if !packages.is_empty() {
        output.push_str(&format!("rust-packages={}\n", packages.join(" ")));
    }
    if let Some(proof) = proof {
        output.push_str(&format!("tested=true\nevidence={proof}\n"));
    }
    if let Some(result) = duplicate {
        output.push_str(&format!("duplicate={result}\n"));
    }
    output
}

/// Parse the options of `ci select`.
pub(super) fn select_args(argv: &[String]) -> Result<Args<'_>, String> {
    Args::parse(
        argv,
        &["affected", "full", "files", "json"],
        &[
            "base",
            "head",
            "event",
            "base-ref",
            "head-ref",
            "labels",
            "pr-number",
            "merge",
            "run-id",
            "statuses",
            "runs",
            "tree",
            "land-creator-id",
            "repo-id",
            "caches",
            "cache-keys",
        ],
    )
}

/// Select from explicit paths, a diff, or the event's required full coverage.
pub(super) fn select(root: &Path, argv: &[String]) -> Result<(), String> {
    let args = select_args(argv)?;
    if args.get("event") == "pull_request" && args.get("base-ref") == "main" {
        test_loss::report(root, args.get("base"), args.get("head"));
    }
    let resolved = dispatch::comparison_base(root, &args);
    let base = resolved.as_deref().unwrap_or(args.get("base"));
    let base_line = if args.has("base") || !base.is_empty() {
        format!("base={base}\n")
    } else {
        String::new()
    };
    let mut report = resolved.and_then(|base| selection_report(root, &args, &base));
    let output: &str = match &mut report {
        Ok(report) if !args.has("json") => {
            report.push_str(&base_line);
            report
        }
        _ => &base_line,
    };
    if !output.is_empty() && env::var_os("GITHUB_OUTPUT").is_some_and(|path| !path.is_empty()) {
        append("GITHUB_OUTPUT", output)?;
    }
    let report = report?;
    if args.get("event") == "pull_request" && !args.has("json") {
        merge_only::summarize(&report)?;
    }
    print!("{report}");
    Ok(())
}

/// The paths a change from `base` to `head` touches, when the checkout can tell.
fn range_paths(root: &Path, base: &str, head: &str) -> Option<Vec<String>> {
    if base.is_empty() || head.is_empty() {
        return None;
    }
    let range = format!("{base}...{head}");
    git_bytes(root, &["diff", "--no-renames", "--name-only", "-z", &range])
        .ok()
        .map(|diff| paths(&diff))
}

/// Compute selection without changing stdout or the workflow output file.
fn selection_report(root: &Path, args: &Args<'_>, base: &str) -> Result<String, String> {
    let candidate = args.candidate()?;
    let (full, affected) = selection_mode(args, candidate);
    let head = args.get("head");
    let changed = if full {
        None
    } else if !base.is_empty() && !head.is_empty() {
        range_paths(root, base, head)
    } else if !args.map.contains_key("base") && !args.map.contains_key("head") {
        args.files.clone()
    } else {
        None
    };
    let mut selected = changed.as_deref().map_or([true; 8], selection::select);
    if affected {
        selected = selection::budget(changed.as_deref(), selected);
        if args.get("event") == "pull_request" {
            let changed = changed.as_deref().unwrap_or_default();
            selected[1] = changed.iter().any(|path| selection::example_input(path));
            selected[5] = changed.iter().any(|path| selection::page_input(path));
        }
    }
    // The interface follows the change itself, on a pull request and in a merge group, which
    // otherwise tests everything.
    let reaches = |paths: Option<&[String]>| paths.is_none_or(|paths| selection::select(paths)[6]);
    if full && args.get("event") == "merge_group" {
        selected[6] = reaches(range_paths(root, base, head).as_deref());
    } else if affected && args.get("event") == "pull_request" {
        selected[6] = reaches(changed.as_deref());
    }
    let statuses: Vec<Value> = fs::read(args.get("statuses"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let recorded_runs = || {
        fs::read(args.get("runs"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(Value::Null)
    };
    let mut proof = None;
    if args.get("event") == "push" {
        let queued = (args.get("head-ref") == "main")
            .then(|| args.id("repo-id"))
            .transpose()?
            .and_then(|repository| evidence::merge_group(&recorded_runs(), head, repository));
        let landed = evidence::landing(&statuses, args.get("tree"), args.id("land-creator-id")?);
        proof = queued
            .or(landed)
            .filter(|_| main_is_cached(args))
            .or_else(|| {
                (!args.map.contains_key("full")
                    && env::var("GITHUB_SHA").is_ok_and(|sha| text_merge(root, &sha)))
                .then(|| "text-only merge".into())
            });
    }
    let duplicate = if candidate && args.get("event") == "pull_request" {
        evidence::duplicate(
            &statuses,
            &recorded_runs(),
            head,
            args.get("merge"),
            args.id("pr-number")?,
            args.id("run-id")?,
        )
    } else {
        None
    };
    if proof.is_some() || duplicate.is_some() {
        selected = [false; 8];
    }
    let guard_mode = guards::mode(root, args.get("event"), base, head, affected);
    if guard_mode == "required" {
        selected[0] = true;
    }
    if args.map.contains_key("json") {
        let record = selection::KEYS
            .into_iter()
            .zip(selected)
            .collect::<BTreeMap<_, _>>();
        return Ok(format!("{}\n", serde_json::json!(record)));
    }
    let packages = if base.is_empty() {
        Vec::new()
    } else {
        selection::packages(root, changed.as_deref().unwrap_or_default(), &selected)
    };
    let mut report = write_selection(selected, affected, &packages, proof.as_deref(), duplicate);
    if args.has("event") {
        report.push_str(&format!("tree-guard-mode={guard_mode}\n"));
    }
    Ok(report)
}

/// Whether main holds every current cache key; the log names what is missing.
fn main_is_cached(args: &Args<'_>) -> bool {
    let listing = fs::read(args.get("caches")).unwrap_or_default();
    match evidence::uncached(&listing, args.get("cache-keys")) {
        None => true,
        Some(why) => {
            eprintln!("::notice::The passed run skips no suite: {why}");
            false
        }
    }
}

/// Derive the coverage mode from the event and the caller's options.
pub(super) fn selection_mode(args: &Args<'_>, candidate: bool) -> (bool, bool) {
    let force_full = args.has("full");
    let affected = !force_full && (args.has("affected") || (args.has("event") && !candidate));
    (candidate || force_full, affected)
}

/// Print evidence for a matching tree when suites ran in this workflow.
fn ci_full(argv: &[String]) -> Result<(), String> {
    let args = Args::parse(
        argv,
        &[],
        &["run-id", "attempt", "tested-tree", "head-tree"],
    )?;
    if env::var("CI_REUSED_FULL").as_deref() == Ok("true") {
        return Err("this run reused a dispatch; no evidence posted".into());
    }
    let text = evidence::describe(
        args.required("run-id")?,
        args.required("attempt")?,
        args.required("tested-tree")?,
        args.required("head-tree")?,
    )
    .ok_or("the tested tree is not the head tree; no evidence posted")?;
    println!("{text}");
    Ok(())
}

/// Return a selection with no heavy jobs only after verifying the dispatch.
fn reuse_full(root: &Path, argv: &[String]) -> Result<(), String> {
    let args = Args::parse(
        argv,
        &[],
        &[
            "repo",
            "repo-id",
            "actor-id",
            "run-id",
            "base",
            "head",
            "merge",
            "workflow-sha",
        ],
    )?;
    let coordinates = dispatch::Coordinates {
        repo: args.required("repo")?,
        repo_id: args.id("repo-id")?,
        actor_id: args.id("actor-id")?,
        run_id: args.id("run-id")?,
        base: args.required("base")?,
        head: args.required("head")?,
        merge: args.required("merge")?,
        workflow_sha: args.required("workflow-sha")?,
    };
    let proof = dispatch::reusable(root, &coordinates)?;
    eprintln!(
        "reuse-full: head {}, verified run {proof}",
        coordinates.head
    );
    // The workflow leaves here without reaching `select`, which carries the same notice.
    let event = |name, value: &str| env::var(name).is_ok_and(|found| found == value);
    if event("GITHUB_EVENT_NAME", "pull_request") && event("GITHUB_BASE_REF", "main") {
        test_loss::report(root, coordinates.base, coordinates.head);
    }
    let mut selected = [false; 8];
    selected[7] = true;
    print!(
        "{}",
        write_selection(selected, false, &[], Some(&proof), None)
    );
    Ok(())
}

/// Report the landing fixture's CLI or its companion from the same CI build.
fn landing_fixture_executable(args: &[String]) -> Result<(), String> {
    let spawnd = match args {
        [] => false,
        [flag] if flag == "--spawnd" => true,
        _ => return Err("usage: plangraph ci executable [--spawnd]".into()),
    };
    let has_test_cli = env::var_os("PLANGRAPH_TEST_CLI").is_some_and(|path| !path.is_empty());
    let path = match env::var_os("PLANGRAPH_CI_BIN") {
        Some(bridge) if !has_test_cli && !bridge.is_empty() => std::path::absolute(bridge),
        _ => env::current_exe(),
    }
    .map_err(|error| format!("cannot locate the landing fixture executable: {error}"))?;
    if spawnd {
        let companion = path.with_file_name(format!("pg-spawnd{}", env::consts::EXE_SUFFIX));
        if companion.is_file() {
            println!("{}", companion.display());
        }
    } else {
        println!("{}", path.display());
    }
    Ok(())
}

/// Dispatch CI workflow commands and preserve their pass or fail exit status.
pub(super) fn run(argv: &[String]) -> i32 {
    let Some((command, args)) = argv.split_first() else {
        eprintln!("usage: plangraph ci select|select-by-base|ui-check|gate|repository-guards|writer-gates|ci-full|reuse-full|run-affected-rust|entry-set|part-cost");
        return 1;
    };
    let root = Path::new(".");
    let result = match command.as_str() {
        "preflight-process" => return super::preflight_cargo::process(args),
        "preflight-policy-check" => return super::preflight_cargo::policy_check(args),
        "select" => select(root, args),
        "select-by-base" => by_base::run(root, args),
        "ui-check" => return crate::live_page::ui_check(args),
        "gate" => gate::run(root, args),
        "run-tree-guards" | "tree-guard-ids" | "verify-tree-guard-receipt" => {
            guards::command(root, command, args)
        }
        "repository-guards" => super::repository_guards::run(root, args),
        "writer-gates" => crate::writer_gates::run(root, args),
        "ci-full" => ci_full(args),
        "reuse-full" => reuse_full(root, args),
        "part-cost" => facts::record_cost(args),
        "data" => facts::data(args),
        "executable" => landing_fixture_executable(args),
        "check-pg-fixture" if args.is_empty() => {
            return if env::var_os("PG_DSN").is_some_and(|dsn| !dsn.is_empty()) {
                0
            } else {
                77
            };
        }
        "entry-set" => match entry::run(args) {
            Ok(failed) => return i32::from(failed),
            Err(error) => Err(error),
        },
        "run-affected-rust" => match affected::run(args) {
            Ok(failed) => return i32::from(failed),
            Err(error) => Err(error),
        },
        "worker-test-binary" => match affected::run_worker_test_binary(args) {
            Ok(failed) => return i32::from(failed),
            Err(error) => Err(error),
        },
        _ => Err(format!("unknown command: {command}")),
    };
    if let Err(error) = result {
        match command.as_str() {
            "gate"
                if args.iter().any(|arg| arg == "--needs")
                    && (error.contains(": ") || error.contains('\n')) =>
            {
                eprintln!("{error}")
            }
            "gate" => eprintln!("ci-gate: {error}"),
            _ => eprintln!("{command}: {error}"),
        }
        1
    } else {
        0
    }
}
