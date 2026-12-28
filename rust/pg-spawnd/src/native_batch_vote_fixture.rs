//! Use the native writer step and sealed review record to drive both landing consumers.
use super::{tests, Actions};
use crate::{
    cli_review::Dispatch,
    native_writer_host::{review, test_seam},
    runs, test_python,
};
use pg_spawnd::step_runner::StepActions;
use pg_worker_core::{
    executable_test_support::write_private_executable,
    run::{checked_review, record::Status, record_io},
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

#[path = "native_batch_vote_keeper_fixture.rs"]
mod keeper;
#[path = "../../plangraph-cli/tests/land_queue_tick/site.rs"]
#[allow(dead_code)] // This consumer shares the timer fixture with the queue's integration suite.
mod site;
use site::{Site, ITEM};

fn fixture_plangraph() -> PathBuf {
    crate::test_python::cargo_binary("plangraph")
        .expect("build the plangraph binary for this fixture")
}

/// The stand-in supplies harness output. The spawner does the admission, completion and sealing.
#[test]
fn fixture_reviewer() {
    let Ok(head) = std::env::var("PLANGRAPH_STAND_IN_REVIEW_HEAD") else {
        return;
    };
    let repo = std::env::current_dir().unwrap();
    let state = repo.parent().unwrap().join("owner-state");
    let base = tests::git(&repo, &["rev-parse", "HEAD^"]);
    let card = json!({"item_key":ITEM,"item_keys":[ITEM]});
    let leg = json!({"id":"claude-sonnet-5-5-high","model":"claude-sonnet-5-5-high",
                    "harness":"claude","family":"claude"});
    let mut metadata = json!({"role":"review","cwd":repo,"exit_code":0,
                              "attempts":[{"leg":leg,"status":"running"}]});
    crate::records::annotate_item(&mut metadata, &card, &mut Vec::new());
    Dispatch::new(&repo, head.clone(), &json!({"base":base}))
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
        .apply(&mut metadata);
    crate::checked_run_result::admit_with_repository(&mut metadata, &repo, || {
        Some("plangraph".into())
    });
    let mut record = runs::create(&state, "run-reviewer", "owner", metadata, Status::Completed)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let log = record.path().with_file_name("live.log");
    let answer = format!("FILES READ: src/1.txt\nTESTS: cargo test -p fixture: ok\nHEAD: {head}\nVERDICT: PASS\nTEST_GAMING: no\n");
    fs::write(
        &log,
        format!(
            "{}\n{}\n",
            json!({"type":"system","subtype":"init","model":leg["model"]}),
            json!({"type":"result","is_error":false,"result":answer}),
        ),
    )
    .unwrap();
    record.set("live_log", json!(log));
    runs::finish_with_allowlist(
        &mut record,
        Status::Completed,
        &leg,
        1,
        &Default::default(),
        &card,
        None,
    );
    record.save().unwrap();
    let saved = record.to_value();
    assert!(saved.get("native_writer_run").is_none());
    let bytes =
        crate::result_owner::load(&state, &saved, crate::result_access::Attempt::AttemptId(1))
            .expect("check the real terminal review");
    let sealed: Value = serde_json::from_slice(&bytes).unwrap();
    let receipt = review::scoped_review_answer_verdict(
        &saved,
        sealed["answer"].as_str().unwrap().to_owned(),
        &head,
        &["src/1.txt".into()],
        None,
    )
    .unwrap();
    println!("{receipt}");
}

#[test]
fn native_batch_vote_reaches_the_timer_and_postgres_merge_close() {
    let mut site = Site::new();
    let repo = site.repo();
    let base = tests::git(&repo, &["rev-parse", "HEAD"]);
    let head = site.pull(1, &format!("Plan-Item: {ITEM}\nWriter: gpt-5"));
    site.publish("success", 1);
    tests::git(&repo, &["checkout", "-q", "topic"]);
    tests::git(
        &repo,
        &[
            "update-ref",
            "refs/plangraph/native/run-fixture/base",
            &base,
        ],
    );

    let (_root, _, tools) = tests::fixture();
    let state = site.home().join("owner-state");
    let run = state.join("runs/run-fixture");
    let brief = site.home().join("brief.txt");
    fs::write(&brief, format!("Plan item: {ITEM}\n")).unwrap();
    write_private_executable(tools.join("pg"), format!("#!/bin/sh\nprintf '%s\n' '{{\"results\":[{{\"key\":\"{ITEM}\",\"epoch\":7,\"lease_until\":\"2099-01-01T00:00:00Z\"}}]}}'\n"));
    let record = runs::create(
        &state,
        "run-fixture",
        "owner",
        json!({
            "role":"implement","item_key":ITEM,"item_keys":[ITEM],"run_kind":"native-codex",
            "repo":repo,"cwd":repo,"base_ref":"refs/heads/main","review_dir":run.join("reviews"),
        }),
        Status::Running,
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message))
    .to_value();
    fs::create_dir_all(run.join("cargo")).unwrap();
    let mut args = tests::args(&run, &repo, &brief, &tools.join("pg"), &base);
    args.items = vec![ITEM.into()];
    let mut services = tests::services(site.home(), &run, &tools, &base);
    services.repo = "fleet/plangraph".into();
    fs::write(
        &services.claim_path,
        json!({"status":"held","grants":[{"key":ITEM,"epoch":7}]}).to_string(),
    )
    .unwrap();
    let mut host = tests::host(site.home(), &run, &repo, &tools);
    host.brief = fs::read_to_string(&brief).unwrap();
    let mut actions = Actions::new(host, record, services, &args, "lane/fixture".into());
    let _stand_in = test_seam::install(
        None,
        Some(vec![
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "--exact".into(),
            format!(
                "{}::fixture_reviewer",
                module_path!().split_once("::").unwrap().1
            ),
            "--nocapture".into(),
        ]),
    );
    actions.claim(&args.items).unwrap();
    let checks = actions.fast_checks(&head).unwrap();
    assert_eq!(
        actions.review(&head, &checks.stamp).unwrap().review,
        "run-reviewer"
    );

    let mirror = site.home().join("mirror");
    let owner = mirror.join("owner");
    record_io::ensure_private_dir(&owner).unwrap();
    for id in ["run-fixture", "run-reviewer"] {
        let destination = owner.join(id);
        record_io::ensure_private_dir(&destination).unwrap();
        for entry in fs::read_dir(state.join("runs").join(id)).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if name == "record.json" || name == "checked-review-1.json" {
                record_io::atomic_write_private_in_existing_dir(
                    &destination.join(name),
                    &fs::read(entry.path()).unwrap(),
                )
                .unwrap();
            }
        }
    }
    let runs = site.home().join("keeper-runs");
    fs::create_dir(&runs).unwrap();
    let config = site.home().join("keeper.json");
    record_io::atomic_write_private_in_existing_dir(
        &config,
        json!({"runs_dir":runs,"spawner_records_dir":mirror})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let config_env = [("PG_CONFIG", config.to_str().unwrap())];
    let seat_path = mirror.join("owner/run-reviewer/record.json");
    let original = fs::read(&seat_path).unwrap();
    assert_python_claude_supplies_no_batch_evidence(&site, &config_env, &seat_path, &original);
    for field in ["origin_receipt", "overflow_remote"] {
        let mut cached: Value = serde_json::from_slice(&original).unwrap();
        cached[field] = json!(true);
        fs::write(&seat_path, cached.to_string()).unwrap();
        assert_eq!(
            site.tick_with(&config_env)["pulls"][0]["refusals"],
            json!(["no-vote"])
        );
    }
    fs::write(&seat_path, original).unwrap();
    let tick = site.tick_with(&config_env);
    assert_eq!(tick["pulls"][0]["queued"], true, "{tick}");

    tests::git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.test/fleet/plangraph.git",
        ],
    );
    // Drive Keeper's real record and seat checker even on hosts without PostgreSQL.
    let input = site.home().join("batch-merge-input.json");
    // SAFETY: geteuid takes no arguments and returns the current process owner.
    let uid = unsafe { libc::geteuid() };
    fs::write(
        &input,
        json!({
            "local_runs": runs, "local_host": "keeper", "mirror": mirror, "uid": uid,
            "repo": repo, "key": ITEM, "heads": [head], "writers": ["openai"],
        })
        .to_string(),
    )
    .unwrap();
    let mut command = Command::new(fixture_plangraph());
    crate::test_python::copy_command_env(&crate::test_python::command(), &mut command);
    let output = command
        .args(["keeper-policy", "batch-merge-vote"])
        .stdin(fs::File::open(input).unwrap())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let policy: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(policy["seats"][0]["run_id"], "run-reviewer", "{policy}");
    keeper::close(site.home(), &repo, &runs, &mirror, &head);
}

/// A legacy Python Claude record adds no vote to the ordinary queue decision.
fn assert_python_claude_supplies_no_batch_evidence(
    site: &Site,
    config_env: &[(&str, &str)],
    seat_path: &std::path::Path,
    original: &[u8],
) {
    let ordinary = site.tick();
    assert_eq!(ordinary["pulls"][0]["refusals"], json!(["no-vote"]));

    let mut record: Value = serde_json::from_slice(original).unwrap();
    set_python_claude_telemetry(&mut record["attempts"][0]);
    set_python_claude_telemetry(&mut record);
    record["completion"]
        .as_object_mut()
        .unwrap()
        .remove("finish_reason");
    let result = checked_review::load(&record, 1, |_| {
        panic!("the serving proof must be checked before reading the artifact")
    });
    assert_eq!(
        result.unwrap_err(),
        "checked result evidence is absent or invalid"
    );

    fs::write(seat_path, record.to_string()).unwrap();
    let with_batch = site.tick_with(config_env);
    assert_eq!(with_batch["pulls"][0], ordinary["pulls"][0]);
    fs::write(seat_path, original).unwrap();
}

/// Apply the fields the Python client saves for the serving attempt.
fn set_python_claude_telemetry(row: &mut Value) {
    row["served_model"] = json!("claude-sonnet-5-6");
    row["served_family"] = json!("claude");
    row["served_witness_reason"] = json!("claude structured native model metadata");
    let fields = row.as_object_mut().unwrap();
    fields.remove("witness_kind");
    fields.remove("finish_reason");
}
