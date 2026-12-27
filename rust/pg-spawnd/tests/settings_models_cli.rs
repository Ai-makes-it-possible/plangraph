//! The model rows of `settings.json` from what the real collector lists and publishes.
#![cfg(target_os = "linux")]

mod agents_view_support;

use agents_view_support::{command, computer, printed, put, ssh_to, view};
use pg_worker_core::run::group_unix::proc_start_time;
use plangraph_cli::settings_page::{document, words, Inputs};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};

const LIST: &str = include_str!("../../../configuration/settings-page.toml");

/// Collect on the computer in `home` and publish the list.
fn published(home: &Path, search: &str) -> String {
    view(home, search, &["--json", "--write"]);
    view(home, search, &["--publish"]).to_string()
}

/// The settings of a published list, after the settings published before.
fn made(home: &Path, agents: Option<&str>, previous: Option<&str>) -> Value {
    put(home, "tree/configuration/settings-page.toml", LIST);
    let env: BTreeMap<String, String> = [("HOME", ""), ("PLANGRAPH_SCRUB_WORDS", "words.txt")]
        .map(|(name, file)| (name.to_owned(), home.join(file).display().to_string()))
        .into();
    let words = words(&env).unwrap();
    document(&Inputs {
        tree: &home.join("tree"),
        env: &env,
        agents: agents.map(str::as_bytes),
        previous: previous.map(str::as_bytes),
        now: chrono::Utc::now(),
        words: &words,
    })
    .unwrap()
}

fn settings(home: &Path) -> Value {
    made(home, Some(&published(home, "/usr/bin:/bin")), None)
}

fn found<'a>(document: &'a Value, id: &str) -> &'a Value {
    document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("no {id} in {document:#}"))
}

/// What the two model rows of `here` say: the running value, else the reason.
fn models(document: &Value) -> [(String, String); 2] {
    ["writer_model", "reviewer_model"].map(|kind| {
        let row = found(document, &format!("agents.json#here.{kind}"));
        let said = row["running"].as_str().or(row["reason"].as_str());
        (
            row["in_force"].as_str().unwrap().into(),
            said.unwrap().into(),
        )
    })
}

/// A native run whose process is this test, so the collector knows it is alive.
fn run(home: &Path, id: &str, role: &str, model: Option<&str>) {
    let pid = std::process::id();
    let start = proc_start_time(Path::new("/proc"), pid).unwrap();
    let record = json!({"run_id":id,"run_kind":"native-codex","role":role,
        "requested_model":model,"status":"running","pid":pid,"pid_start":start});
    put(home, &format!("state/runs/{id}/record.json"), record);
}

/// A running Claude job whose record supplies no role.
fn job(home: &Path) {
    let state = json!({"sessionId":"session-job","state":"working",
        "respawnFlags":["--model","model-job"]});
    put(home, ".claude/jobs/abcd1234/state.json", state);
    let pid = std::process::id();
    let start = proc_start_time(Path::new("/proc"), pid).unwrap();
    put(
        home,
        ".claude/daemon/roster.json",
        json!({
            "workers":{"abcd1234":{"sessionId":"session-job","pid":pid,"procStart":start.to_string()}}
        }),
    );
}

fn pair(in_force: &str, said: &str) -> (String, String) {
    (in_force.into(), said.into())
}

#[test]
fn the_models_of_listed_writers_and_reviewers_are_told_apart() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    run(home, "run-writer", "implement", Some("model-writes"));
    run(home, "run-review", "review", Some("model-reads"));
    run(home, "run-other", "research", Some("model-searches"));
    assert_eq!(
        models(&settings(home)),
        [pair("yes", "model-writes"), pair("yes", "model-reads")]
    );
}

#[test]
fn an_agent_without_a_role_or_model_is_not_counted_as_nobody_at_work() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    // A writer whose model is not known, and no reviewer.
    run(home, "run-writer", "implement", None);
    assert_eq!(
        models(&settings(home)),
        [
            pair("unknown", "1 listed agent without a model"),
            pair("yes", "none at work")
        ]
    );
    // A Claude job says nothing of its role.
    job(home);
    assert_eq!(
        models(&settings(home))[1],
        pair("unknown", "1 listed agent without a role")
    );
    run(home, "run-writer", "implement", Some("model-writes"));
    assert_eq!(
        models(&settings(home))[0],
        pair("yes", "model-writes; 1 listed agent without a role")
    );
}

#[test]
fn a_source_the_collector_could_not_read_is_not_counted_as_nobody_at_work() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    run(home, "run-writer", "implement", Some("model-writes"));
    fs::create_dir_all(home.join("state/runs/run-broken")).unwrap();
    fs::write(home.join("state/runs/run-broken/record.json"), "not json").unwrap();
    let gap = "a part of the agent list could not be read";
    assert_eq!(
        models(&settings(home)),
        [
            pair("yes", &format!("model-writes; {gap}")),
            pair("unknown", gap)
        ]
    );
}

/// A publication without a list keeps the computers' rows, unknown, with the last answer.
#[test]
fn a_list_that_could_not_be_published_leaves_its_rows_as_unknown() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    run(home, "run-writer", "implement", Some("model-writes"));
    let before = settings(home);
    let id = "agents.json#here.writer_model";
    let answered = found(&before, id)["answered_at"].clone();
    assert!(answered.is_string(), "{before:#}");
    let mut previous = before;
    for _ in 0..2 {
        let without = made(home, None, Some(&previous.to_string()));
        for kind in ["places", "writer_model", "reviewer_model"] {
            let row = found(&without, &format!("agents.json#here.{kind}"));
            assert_eq!(row["in_force"], "unknown", "{row}");
            assert_eq!(row["running"], Value::Null, "{row}");
            assert_eq!(row["value"], Value::Null, "{row}");
            assert_eq!(row["reason"], "no agent list was published", "{row}");
        }
        assert_eq!(found(&without, id)["answered_at"], answered);
        previous = without;
    }
}

/// The place counts are dated by the computer's answer, not by its agent rows.
#[test]
fn a_computer_that_answers_without_agent_rows_still_reports_its_places() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let (near, far) = (near.path(), far.path());
    computer(near, "here", "");
    computer(far, "far", "writer_places = 3\n");
    // Only the empty process table can be read. The run source is unreadable.
    fs::remove_dir_all(far.join("state")).unwrap();
    put(far, "state/runs", "");
    let list = published(near, &ssh_to(near, far, ""));
    let mut listed: Value = serde_json::from_str(&list).unwrap();
    let host = &mut listed["hosts"][1];
    assert_eq!(
        (&host["host"], &host["readable"]),
        (&json!("far"), &json!(true))
    );
    assert_eq!(host["agents"], json!([]), "{host}");
    assert!(
        host["failed_sources"]
            .as_array()
            .unwrap()
            .contains(&json!({"source":"runs","reason":"unreadable"})),
        "{host}"
    );
    assert_eq!(host["resources"]["places"]["allowed"], 3, "{host}");
    let answered = host["last_contact_at"].clone();
    let older = chrono::DateTime::parse_from_rfc3339(answered.as_str().unwrap()).unwrap()
        - chrono::Duration::minutes(1);
    host["collected_at"] = json!(older.to_rfc3339());
    let document = made(near, Some(&listed.to_string()), None);
    let places = found(&document, "agents.json#far.places");
    assert_eq!(places["running"], "3", "{places}");
    assert_eq!(places["answered_at"], answered, "{places}");
    for kind in ["writer_model", "reviewer_model"] {
        let model = found(&document, &format!("agents.json#far.{kind}"));
        assert_eq!(model["in_force"], "unknown", "{model}");
        assert_eq!(
            model["reason"],
            "a part of the agent list could not be read"
        );
    }
}

/// A record that says "running" without the identity of its process proves no life.
#[test]
fn a_run_not_known_to_be_running_is_a_gap_and_no_model_at_work() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    let record = json!({"run_id":"run-writer","run_kind":"native-codex","role":"implement",
        "requested_model":"model-writes","status":"running"});
    put(home, "state/runs/run-writer/record.json", record);
    let gap = "1 listed agent not known to be running";
    assert_eq!(
        models(&settings(home)),
        [pair("unknown", gap), pair("yes", "none at work")]
    );
    run(home, "run-second", "implement", Some("model-second"));
    assert_eq!(
        models(&settings(home))[0],
        pair("yes", &format!("model-second; {gap}"))
    );
}

#[test]
fn two_computers_masked_to_one_name_keep_their_own_places() {
    let near = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir().unwrap();
    let (near, far) = (near.path(), far.path());
    computer(near, "here", "writer_places = 5\n");
    computer(far, "far", "writer_places = 3\n");
    put(near, "words.txt", "here\nfar\n");
    let document = made(near, Some(&published(near, &ssh_to(near, far, ""))), None);
    let places: Vec<&str> = document["settings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            let id = row["id"].as_str().unwrap();
            id.starts_with("agents.json#") && id.contains(".places")
        })
        .map(|row| row["running"].as_str().unwrap_or("unread"))
        .collect();
    assert_eq!(places, ["5", "3"], "{document:#}");
}

/// The scheduled collector publishes the valid registry it loaded, even if the file changes
/// before the settings publisher compares it.
#[test]
fn settings_loaded_registry_survives_agent_publication() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    computer(home, "here", "");
    let mut registry: Value = serde_json::from_str(include_str!(
        "../../../docs/schemas/examples/hosts.example.json"
    ))
    .unwrap();
    put(home, ".config/plangraph/hosts.json", &registry);
    let mut collect = command(home, "/usr/bin:/bin");
    collect
        .env(
            "PLANGRAPH_OVERFLOW_HOSTS",
            home.join(".config/plangraph/overflow-hosts.json"),
        )
        .args(["agents-view", "--json", "--write", "--local"]);
    printed(collect);
    let receipt = view(home, "/usr/bin:/bin", &["--publish"]);
    let agents = receipt.to_string();
    let load = &receipt["hosts"][0]["settings_loads"][0];
    assert_eq!(load["file"], "hosts.json");
    assert_eq!(load["digest"].as_str().unwrap().len(), 64);
    assert!(!load.to_string().contains("state_dir"));
    registry["hosts"][0]["caps"]["max_writers"] = json!(9);
    put(home, ".config/plangraph/hosts.json", &registry);

    let settings = made(home, Some(&agents), None);
    let row = found(&settings, "hosts.json#hosts.code.caps.max_writers");
    assert_eq!(row["in_force"], "no");
    assert_eq!(row["running"], "8");
    assert_eq!(row["value"], "9");
}
