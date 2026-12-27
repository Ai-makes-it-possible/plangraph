//! Bind the binary's batch command to an admitted native run under its supervisor lock.
use super::{
    batch_services::Services, batch_steps_actions::Actions, commands, output, Driver, Host,
};
use pg_spawnd::batch_steps_cli::{self, Admitted, Args};
use pg_worker_core::run::{
    chain_record::{self, Admission},
    record::{run_dir, valid_run_id},
};
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) const ONE_ITEM: &str = "batch-steps requires exactly one item";

pub(crate) fn execute(argv: &[String], out: &mut dyn Write) -> Result<(), String> {
    pg_worker_core::priority::enter(pg_worker_core::priority::Class::AGENT);
    let result = batch_steps_cli::dispatch_native(
        argv,
        crate::round_progress::MAX_ROUNDS,
        admit,
        out,
        &mut || chrono::Utc::now().timestamp_millis(),
    );
    finish(result)
}

fn finish(result: Result<i32, batch_steps_cli::Refusal>) -> Result<(), String> {
    match result {
        Ok(0) => Ok(()),
        Ok(code) => std::process::exit(code),
        Err(error) if error.exit_code() == 2 => Err(error.to_string()),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(error.exit_code())
        }
    }
}

/// Resolve the batch inputs at the placed launcher, before binding the claim.
pub(crate) fn bind_batch_start(
    card: &mut Value,
    prompt: &str,
    run: &str,
    deadline: Option<std::time::Instant>,
) -> Result<(), String> {
    super::check_launch_card(card)?;
    let keys = pg_worker_core::writer_batch_input::card_keys(card, None)?;
    let explicit_batch = card["work_mode"] == "batch"
        || card["item_keys"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
        || pg_worker_core::writer_batch_input::decode(prompt).is_some();
    if !card["batch_steps"].is_object()
        && (card["work_mode"] == "piecewise" || card["lab_required"] == true || !explicit_batch)
    {
        return Ok(());
    }
    if pg_spawnd::lane_guard::launch_keys(prompt, &keys)?.len() != 1 {
        return Err(ONE_ITEM.into());
    }
    let base_ref = card["base_ref"].as_str().unwrap_or("refs/heads/main");
    let push_ref = card["push_ref"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("refs/heads/lane/{run}"));
    if !pg_worker_core::fast_check_stamp::is_lane_target(&push_ref) {
        return Err("batch launch requires a lane push ref".into());
    }
    let base_ref = base_ref.to_owned();
    let repo = Path::new(text(card, "repo")?);
    let git = |args: &[&str]| {
        let mut command = pg_worker_core::workspace_resolver::git_command(repo);
        let output = pg_worker_core::host_command::capture_before(
            command.args(args),
            std::time::Duration::from_secs(10),
            deadline,
        )
        .map_err(|error| format!("read batch launch Git pins: {error}"))?;
        if !output.status.success() {
            return Err(format!("batch launch could not resolve {}", args[0]));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let origin = git(&["remote", "get-url", "origin"])?;
    let repository = pg_worker_core::lane_repo::destination_before(repo, "origin", deadline)?;
    if repository.host.is_empty() || repository.path.split('/').count() != 2 {
        return Err("batch launch origin must name a forge owner and repository".into());
    }
    // Older cards can carry a commit pin. Validate it at admission against this repository.
    let base = match card["batch_steps"]["base"].as_str() {
        Some(pin) => pin.to_owned(),
        None => {
            let branch = base_ref
                .strip_prefix("refs/heads/")
                .ok_or("batch base must name a branch")?;
            git(&[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("refs/remotes/origin/{branch}^{{commit}}"),
            ])?
        }
    };
    let batch = card["batch_id"].as_str().unwrap_or(run);
    card["batch_steps"] =
        json!({"repo":repository.path, "origin":origin, "base":base, "batch_key":batch});
    card["base_ref"] = json!(base_ref);
    card["push_ref"] = json!(push_ref);
    Ok(())
}

/// Hand the placed launcher registration to the existing step runner.
pub(super) fn start_registered(request: &Value, path: &Path) -> Result<(), String> {
    pg_worker_core::priority::enter(pg_worker_core::priority::Class::AGENT);
    let record = &request["record"];
    let card = &request["card"];
    let pins = &card["batch_steps"];
    let state = pg_spawnd::state::resolve_state(request["state_root"].as_str(), |key| {
        std::env::var_os(key)
    })?;
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    let (state, directory, _) = configured_run(&state, &path)?;
    if !matches_record_path(request, &directory.join("record.json")) {
        return Err("registration record is outside the configured native run directory".into());
    }
    let brief = directory.join("batch-brief.md");
    pg_worker_core::run::record_io::atomic_write_private(
        &brief,
        text(request, "prompt")?.as_bytes(),
    )
    .map_err(|error| error.to_string())?;
    let steps = directory.join("batch-steps.json");
    let mut args = Vec::new();
    for (flag, value) in [
        ("--repo", text(record, "repo")?),
        ("--batch-key", text(pins, "batch_key")?),
        ("--base", text(pins, "base")?),
        ("--brief", brief.to_str().ok_or("brief path is not UTF-8")?),
        ("--steps", steps.to_str().ok_or("steps path is not UTF-8")?),
        (
            "--request",
            path.to_str().ok_or("request path is not UTF-8")?,
        ),
    ] {
        args.extend([flag.to_owned(), value.to_owned()]);
    }
    for item in card["item_keys"]
        .as_array()
        .ok_or("launcher roster missing")?
    {
        args.extend([
            "--item".into(),
            item.as_str().ok_or("invalid launcher item")?.into(),
        ]);
    }
    // This is the detached native process, before its step runner or child commands start.
    std::env::set_var("PATH", text(record, "tool_path")?);
    std::env::set_var("PLANGRAPH_HOST_NAME", text(record, "host")?);
    std::env::set_var("PLANGRAPH_SPAWN_STATE", state);
    let result = batch_steps_cli::dispatch_registered(
        &args,
        crate::round_progress::MAX_ROUNDS,
        admit,
        &mut std::io::stdout(),
        &mut || chrono::Utc::now().timestamp_millis(),
    );
    finish(result)
}

pub(super) fn check_legacy(record: &Value) -> Result<(), String> {
    if record["native_batch"] == true || record["batch_steps_file"].is_string() {
        return Err("run is bound to batch-steps; use that command to resume".into());
    }
    Ok(())
}

pub(super) fn refuse_legacy(path: &Path) -> Result<(), String> {
    use pg_spawnd::record_file::{read_json, ReadError};
    match read_json(path) {
        Ok(record) => check_legacy(&record),
        Err(ReadError::Missing) => Ok(()),
        Err(ReadError::Invalid) => Err("cannot validate the existing native run record".into()),
    }
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("native batch request missing {field}"))
}

fn matches_record_path(request: &Value, expected: &Path) -> bool {
    request["record_path"]
        .as_str()
        .and_then(|path| Path::new(path).canonicalize().ok())
        .as_deref()
        == Some(expected)
}

fn validate_identity(
    request: &Value,
    record: &Value,
    id: &str,
    args: &Args,
    path: &Path,
) -> Result<(), String> {
    let card = &request["card"];
    let admitted = &request["record"];
    if !matches_record_path(request, path)
        || record["run_id"] != id
        || admitted["run_id"] != id
        || record["run_kind"] != "native-codex"
        || admitted["run_kind"] != "native-codex"
        || record["overflow_remote"] == true
        || record["origin_receipt"] == true
        || record["repo"] != json!(args.repo)
        || admitted["repo"] != record["repo"]
        || admitted["host"] != record["host"]
        || admitted["tool_path"] != record["tool_path"]
        || admitted["base_ref"] != record["base_ref"]
        || card["base_ref"] != record["base_ref"]
        || card["lane_admitted"] != true
        || card["item_keys"] != json!(args.items)
    {
        return Err("native request, run record, and ordered admission do not match".into());
    }
    let host = text(record, "host")?;
    let tools = text(record, "tool_path")?;
    if std::env::var("PLANGRAPH_HOST_NAME").as_deref() != Ok(host)
        || std::env::var("PATH").as_deref() != Ok(tools)
    {
        return Err("batch-steps requires the admitted local host and tool PATH".into());
    }
    match record["batch_steps_file"].as_str() {
        Some(pinned) if Path::new(pinned) == args.steps => Ok(()),
        Some(_) => Err("native run is bound to a different steps file".into()),
        None if record["status"] == "running"
            && record["pid"].is_null()
            && record["session_id"].is_null()
            && record["ended"].is_null() =>
        {
            Ok(())
        }
        None => Err("native run has already started outside batch-steps".into()),
    }
}

/// Find the request only under the configured state's real local run directory.
fn configured_run<'a>(
    state: &Path,
    request: &'a Path,
) -> Result<(PathBuf, &'a Path, &'a str), String> {
    let outside = "request is outside the configured native run directory";
    let state = state.canonicalize().map_err(|_| outside)?;
    let directory = request.parent().ok_or(outside)?;
    let id = directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|id| valid_run_id(id))
        .ok_or(outside)?;
    let expected = run_dir(&state, id).map_err(|_| outside)?;
    if expected != directory
        || directory.canonicalize().ok().as_deref() != Some(directory)
        || request != expected.join("native-request.json")
    {
        return Err(outside.into());
    }
    Ok((state, directory, id))
}

/// Validate a bound batch and reserve drives for its first activation.
fn admit(args: &Args) -> Result<(Admitted, Actions), String> {
    if args.items.len() != 1 {
        return Err(ONE_ITEM.into());
    }
    let state = pg_spawnd::state::resolve_state(None, |key| std::env::var_os(key))?;
    let (state, directory, id) = configured_run(&state, &args.request)?;
    let path = directory.join("record.json");
    let owner = crate::writer_control::supervisor_guard(&path)?;
    let mut record = commands::read_record(&path)?;
    let (request, digest) = crate::native_writer_scope::read_request(&args.request)?;
    if record["native_request_sha256"]
        .as_str()
        .is_some_and(|saved| saved != digest)
    {
        return Err("native-request.json changed since batch activation".into());
    }
    record["native_request_sha256"] = json!(digest);
    validate_identity(&request, &record, id, args, &path)?;

    let card = &request["card"];
    let pins = &card["batch_steps"];
    let launched = card["admission_run_id"].is_string();
    if launched {
        let admission = chain_record::read::<Admission>(&state, id)
            .map_err(|error| error.to_string())?
            .ok_or("launcher admission missing")?;
        super::launch_claim::bind(&admission, card, &args.items)?;
        let placed = record["host"].as_str().ok_or("writer computer missing")?;
        let same_host = admission.detail.computer == placed
            || crate::worker_liveness::registry().is_ok_and(|registry| {
                registry
                    .resolve(placed)
                    .is_some_and(|entry| entry.id == admission.detail.computer)
            });
        if card["admission_run_id"] != id
            || !same_host
            || card["batch_id"].as_str().unwrap_or(id) != admission.common.batch_id
        {
            return Err("launcher admission differs from the placed writer identity".into());
        }
    }
    if pins["base"] != args.base || pins["batch_key"] != args.batch_key {
        return Err("batch base or key differs from the admitted card".into());
    }
    let resume = record["batch_steps_file"].is_string();
    let lane = text(card, "push_ref")?;
    let branch = lane
        .strip_prefix("refs/heads/lane/")
        .filter(|name| !name.is_empty())
        .ok_or("batch requires an admitted lane push ref")?;
    let tools = text(&record, "tool_path")?.to_owned();
    let host_name = text(&record, "host")?.to_owned();
    let git = |argv: &[&str]| {
        output(
            Command::new("git")
                .current_dir(&args.repo)
                .env("PATH", &tools)
                .args(argv),
        )
    };
    git(&["check-ref-format", lane])?;
    let base = git(&[
        "rev-parse",
        "--verify",
        &format!("{}^{{commit}}", args.base),
    ])?;
    if base != args.base {
        return Err("batch base is not an exact local commit".into());
    }
    let origin = git(&["remote", "get-url", "origin"])?;
    let destination = pg_worker_core::lane_repo::destination(&args.repo, "origin")?;
    let repo = text(pins, "repo")?.to_ascii_lowercase();
    if destination.host.is_empty()
        || destination.path != repo
        || repo.split('/').count() != 2
        || pins["origin"] != origin
        || std::env::var("GH_REPO").is_ok_and(|value| !value.is_empty())
        || std::env::var("GH_HOST")
            .is_ok_and(|value| !value.is_empty() && value != destination.host)
    {
        return Err(
            "native batch origin or tool repository differs from the admitted repository".into(),
        );
    }
    // Both the API and PR command must address the host validated for origin.
    std::env::set_var("GH_HOST", &destination.host);
    // A resumed run stays on its drives; a new one takes the drives that have room for it.
    if resume {
        let placement = commands::cargo_admission(record.get("cargo_build"), true, &record)?;
        record["cargo_build"] = json!(placement);
    } else {
        let pin = request.get("cargo_build");
        let default = directory.join("worktree");
        if let Err(reason) =
            super::start_drives::reserve_drives(&state, &path, &mut record, pin, default)
        {
            commands::refuse_start(record, &path, 8, reason.clone())?;
            return Err(reason);
        }
    }
    if !launched && !resume {
        let reason = "launcher admission missing".to_owned();
        commands::refuse_start(record, &path, 5, reason.clone())?;
        return Err(reason);
    }
    let worktree = Path::new(text(&record, "cwd")?).to_path_buf();
    record["review_dir"] = json!(directory.join("reviews"));
    record["batch_review_pair"] = json!(card["required_review_pair"] == true);
    pg_spawnd::lane_guard::publish_marker(&request, &mut record);
    let mut host = Host::from_request(&request, &record, path)?;
    host.configure(&request)?;
    if host.lab.enabled {
        return Err("a lab writer requires the draft publication path".into());
    }
    if !resume && record["round_cause"].is_null() {
        let admission = crate::native_writer::rounds::admit(&state, &request, &mut record)?;
        host.save(&record)?;
        drop(admission);
    }
    let services = Services {
        repo: repo.clone(),
        base: base.clone(),
        run_id: id.into(),
        repo_dir: args.repo.clone(),
        tool_path: tools,
        claim_path: directory.join(if launched {
            "chain/admission.json"
        } else {
            "batch-steps-claim.json"
        }),
    };
    let actions = Actions::new(host, record, services, args, format!("lane/{branch}"));
    Ok((
        Admitted {
            repo_slug: repo,
            origin,
            run_id: id.into(),
            host: host_name,
            lane: lane.into(),
            worktree,
            items: args.items.clone(),
            base,
            journal: true,
            _owner: owner,
        },
        actions,
    ))
}

/// Restart unfinished local batches from their registered request.
pub(crate) fn recover_batches(state: &Path) {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let Ok(binary) = std::env::current_exe() else {
        return;
    };
    for path in crate::records::run_record_paths(state) {
        let Ok(record) = commands::read_record(&path) else {
            continue;
        };
        if record["native_batch"] != true
            || record["overflow_remote"] == true
            || record["origin_receipt"] == true
            || !matches!(
                record["status"].as_str(),
                Some("running" | "waiting" | "orphaned" | "failed")
            )
            || (record["ended"].is_number()
                && record["reason"] != "orphaned"
                && !pg_worker_core::run::record::native_supervisor_signalled(&record))
        {
            continue;
        }
        let Ok(lock) = crate::writer_control::supervisor_guard(&path) else {
            continue;
        };
        let request = path.with_file_name("native-request.json");
        if crate::native_writer_scope::read_verified_request(&record, &request).is_err() {
            continue;
        }
        drop(lock);
        match Command::new(&binary)
            .arg("native-writer")
            .arg(&request)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => eprintln!("resume registered batch: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::git_test_support;

    #[test]
    fn a_card_with_items_starts_the_batch_runner() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let git = |args: &[&str]| {
            let out = git_test_support::command(repo).args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-qb", "main"]);
        git(&["commit", "--allow-empty", "-qm", "fixture"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["update-ref", "refs/remotes/origin/main", &base]);
        git(&[
            "remote",
            "add",
            "origin",
            "https://example.invalid/demo/repo.git",
        ]);
        let mut card = json!({"repo":repo,"work_mode":"batch","item_keys":["demo:ONE"]});
        bind_batch_start(&mut card, "Fixture", "run-fixture", None).unwrap();
        assert_eq!(
            card["batch_steps"],
            json!({"repo":"demo/repo","base":base,
            "batch_key":"run-fixture","origin":"https://example.invalid/demo/repo.git"})
        );
        assert_eq!(card["push_ref"], "refs/heads/lane/run-fixture");
    }

    #[test]
    fn a_card_with_more_than_one_item_is_refused_before_git_or_keeper() {
        let mut card = json!({"work_mode":"batch","item_keys":["demo:ONE","demo:TWO"]});
        assert_eq!(
            bind_batch_start(&mut card, "Fixture", "run-fixture", None).unwrap_err(),
            "batch-steps requires exactly one item"
        );
        assert!(card["batch_steps"].is_null());
    }

    #[test]
    fn batch_lab_card_is_refused_before_pinning_the_repository() {
        let mut card = json!({"work_mode":"batch","lab_required":true,"item_keys":["demo:ONE"]});
        assert_eq!(
            bind_batch_start(&mut card, "Fixture", "run-fixture", None).unwrap_err(),
            "lab_required cannot be combined with batch work mode"
        );
    }

    #[test]
    fn a_card_without_items_keeps_its_path() {
        for mut card in [
            json!({}),
            json!({"item_keys":[]}),
            json!({"work_mode":"piecewise"}),
            json!({"lab_required":true}),
        ] {
            let original = card.clone();
            bind_batch_start(&mut card, "Fixture", "run-fixture", None).unwrap();
            assert_eq!(card, original);
        }
    }
}
