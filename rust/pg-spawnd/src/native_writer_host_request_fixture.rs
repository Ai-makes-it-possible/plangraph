//! Native request tests that need an isolated Cargo build mount.

use super::launch_claim::regression_tests::writer_proc;
use crate::build_host;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const REQUEST: &str = "PG_NATIVE_WRITER_FIXTURE_REQUEST";

/// Pass the same admitted card-only assignment to the hook and the head trailer gate.
#[test]
fn admitted_writer_roster_reaches_the_hook_and_head_gate() {
    let directory = tempfile::tempdir().unwrap();
    let (mut host, repo, _) = super::sandbox_tests::fixture_host(&directory);
    host.git(&["update-ref", "refs/remotes/origin/main", "HEAD"])
        .unwrap();
    host.brief = "A brief without an item statement".into();
    let args = json!({"prompt":host.brief, "card":{"repo":repo, "item_key":"demo:CARD"}});
    let admitted = crate::lane_admit::admit_fixture(directory.path(), args.as_object().unwrap())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let request_path = host.record_path.with_file_name("native-request.json");
    fs::create_dir_all(request_path.parent().unwrap()).unwrap();
    fs::write(&request_path, json!(admitted).to_string()).unwrap();
    let (_, digest) = crate::native_writer_scope::read_request(&request_path).unwrap();
    let mut record = json!({"native_request_sha256":digest});
    pg_spawnd::lane_guard::publish_marker(&json!(admitted), &mut record);
    fs::write(&host.record_path, record.to_string()).unwrap();

    let command = host
        .writer_command("codex", None, directory.path())
        .unwrap();
    let env = command
        .get_envs()
        .find(|(key, _)| *key == "PG_WRITER_PLAN_ITEMS");
    let keys = env
        .and_then(|(_, value)| value)
        .and_then(|value| value.to_str());
    assert_eq!(keys, Some(r#"["demo:CARD"]"#));

    host.git(&["update-ref", &host.base_pin(), "HEAD"]).unwrap();
    for (key, allowed) in [("demo:CARD", true), ("demo:OTHER", false)] {
        let output = pg_worker_core::git_test_support::command(&host.cwd)
            .args([
                "commit",
                "--allow-empty",
                "-qm",
                &format!("fixture\n\nPlan-Item: {key}"),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let result = host.checks();
        if allowed {
            result.unwrap();
        } else {
            assert!(result
                .unwrap_err()
                .contains("Plan-Item outside writer brief: demo:OTHER"));
        }
    }
}

/// The child process of one request: its own host registry and build mount, and an idle
/// processor reading, whatever the load of the machine that runs the test.
fn request_command(request: &Path) -> Command {
    let host = request.with_extension("host");
    let mut command = Command::new(env::current_exe().unwrap());
    command.env_clear().env("HOME", &host);
    build_host::configure(
        &mut command,
        &host,
        "writer-fixture",
        Some(&host.join("mount")),
    );
    writer_proc::idle(&mut command);
    command.env(REQUEST, request).args([
        "--ignored",
        "--exact",
        "native_writer_host::request_fixture::execute_request",
        "--nocapture",
    ]);
    command
}

/// Run a request in a subprocess with its own host registry and build mount.
fn execute(request: &Path) {
    let output = request_command(request).output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// A loaded machine made the child run out of its lock deadline (incident of 2026-12-31): the
/// child must read the idle processor and pressure files of the fixture, not the host's.
#[test]
fn the_request_child_reads_an_idle_processor_not_the_hosts() {
    let directory = tempfile::tempdir().unwrap();
    let command = request_command(&directory.path().join("request.json"));
    let root = command
        .get_envs()
        .find(|(name, _)| *name == "PLANGRAPH_PROC_ROOT")
        .and_then(|(_, value)| value)
        .expect("the child names a processor reading of its own");
    let root = Path::new(root);
    assert!(root.ends_with("test_support/idle_proc"), "{root:?}");
    let load = fs::read_to_string(root.join("loadavg")).unwrap();
    assert!(load.starts_with("0.00 0.00 0.00"), "{load}");
}

#[test]
#[ignore = "invoked by the native writer request fixture"]
fn execute_request() {
    if let Ok(request) = env::var(REQUEST) {
        super::execute(vec![request]).unwrap();
    }
}

#[test]
fn native_request_saves_explicit_writer_artifact_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let record_path = root.join("state/runs/run-artifacts/record.json");
    fs::create_dir_all(record_path.parent().unwrap()).unwrap();
    let status = root.join("review").join("writer-summary.txt");
    let slices = root.join("review").join("writer-deferred.json");
    let request = root.join("request.json");
    fs::write(
        &request,
        json!({
            "record": {
                "run_id": "run-artifacts",
                "repo": root,
                "base_ref":"refs/heads/main",
                "tool_path": root.join("no-tools"),
            },
            "record_path": record_path,
            "card": {
                "review_dir": root.join("review"),
                "writer_status_path": status,
                "writer_slices_path": slices,
            },
            "prompt": "fixture"
        })
        .to_string(),
    )
    .unwrap();
    // Missing tools stop execution before Codex starts, after the run is recorded.
    execute(&request);
    let record = crate::records::read_record_file(&record_path)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(record["writer_status_path"], json!(status));
    assert_eq!(record["writer_slices_path"], json!(slices));
    assert!(!record_path.with_file_name("native.log").exists());
}

/// The cards and briefs the feeder produced for two overlapping launches (the feeder test
/// `overlapping_feeder_launches_produce_...` pins this fixture to the feeder's real output).
const FEEDER_LAUNCHES: &str = include_str!("../tests/fixtures/feeder-overlap-launches.json");

/// Two overlapping feeder launches share a review directory. Each feeder card and brief goes
/// through native writer persistence; the review rendered from the saved record quotes only
/// the DONE lines of its own status file, the file the brief told the writer to append to.
#[test]
fn reviews_rendered_from_saved_writer_records_quote_only_their_own_done_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let review = root.join("review");
    fs::create_dir_all(&review).unwrap();
    let launches: Vec<Value> = serde_json::from_str(FEEDER_LAUNCHES).unwrap();
    assert_eq!(launches.len(), 2);
    let prepared: Vec<(PathBuf, PathBuf, Value)> = launches
        .iter()
        .enumerate()
        .map(|(n, launch)| {
            // Place the feeder's review directory and claim epoch in this test's directory.
            let place = |text: String| {
                text.replace("/reviews", review.to_str().unwrap())
                    .replace("-eN.txt", &format!("-e{}.txt", 100 + n))
            };
            let card: Value = serde_json::from_str(&place(launch["card"].to_string())).unwrap();
            let brief = place(launch["brief"].as_str().unwrap().into());
            let payload: Value = serde_json::from_str(brief.split_once('\n').unwrap().1).unwrap();
            // The brief quotes the very file the card hands to the record.
            let status = card["writer_status_path"].as_str().unwrap().to_owned();
            assert_eq!(payload["run"]["status_file"], json!(status));
            // The writer appends one DONE line per assigned item to that file.
            let done: String = card["item_keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| format!("DONE {} abc\n", k.as_str().unwrap()))
                .collect();
            fs::write(&status, done).unwrap();
            let id = format!("run-feeder{n}");
            let record_path = root.join(format!("state/runs/{id}/record.json"));
            fs::create_dir_all(record_path.parent().unwrap()).unwrap();
            let request = root.join(format!("request-{n}.json"));
            fs::write(
                &request,
                json!({
                    "record": {"run_id": id, "repo": root, "base_ref": "refs/heads/main",
                               "tool_path": root.join("no-tools")},
                    "record_path": record_path,
                    "card": card,
                    "prompt": brief
                })
                .to_string(),
            )
            .unwrap();
            (request, record_path, card)
        })
        .collect();
    std::thread::scope(|scope| {
        for (request, _, _) in &prepared {
            scope.spawn(move || execute(request));
        }
    });
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    for (_, record_path, card) in &prepared {
        let record = crate::records::read_record_file(record_path)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(record["writer_status_path"], card["writer_status_path"]);
        let out = crate::test_python::command()
            .env("PYTHONPATH", &src)
            .args([
                "-c",
                "import json,sys\nfrom plangraph.review.prompt import render_brief\nprint(render_brief('review', {'writer_run': json.loads(sys.argv[1])}))",
                &record.to_string(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let brief = String::from_utf8(out.stdout).unwrap();
        let own = card["item_keys"][0].as_str().unwrap();
        let other = if own.contains("ALPHA") {
            "BETA"
        } else {
            "ALPHA"
        };
        assert!(brief.contains(&format!("DONE {own} abc")), "{brief}");
        assert!(!brief.contains(other), "{brief}");
    }
}

#[test]
fn card_refusals_exit_five_before_codex_starts() {
    for (card, reason) in [
        (json!({"effort":"xhigh"}), "effort_needs_decision"),
        (json!({"effort":"low"}), "effort_invalid"),
        (json!({"push_ref":"main"}), "push_ref must name refs/heads/"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let record_path = dir.path().join("state/runs/run-card/record.json");
        fs::create_dir_all(record_path.parent().unwrap()).unwrap();
        let request = dir.path().join("request.json");
        fs::write(
            &request,
            json!({"record":{"run_id":"run-card", "repo":dir.path(), "base_ref":"refs/heads/alpha",
                "tool_path":"/nonexistent"}, "record_path":record_path, "card":card, "prompt":"brief"})
            .to_string(),
        )
        .unwrap();
        execute(&request);
        let record: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
        assert_eq!(record["exit_code"], 5, "{record}");
        assert_eq!(record["status"], "failed", "{record}");
        assert!(
            record["reason"].as_str().unwrap().starts_with(reason),
            "{record}"
        );
        assert!(!dir.path().join("state/runs/run-card/native.log").exists());
    }
}
