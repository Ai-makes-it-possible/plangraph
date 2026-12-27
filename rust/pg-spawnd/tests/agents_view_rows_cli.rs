//! The rows that the real command publishes: who is listed, why each waits and whose it is.
#![cfg(target_os = "linux")]
mod agents_view_support;

use agents_view_support::{command, computer, mounted, printed, put, ssh_to, view};
use pg_worker_core::{
    executable_test_support::write_ready_script, run::group_unix::proc_start_time,
};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

/// A home with a private-word list that holds no word.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    put(home.path(), "words.txt", "# none\n");
    home
}

/// One process of the made process table below `home/proc`.
fn process(home: &Path, pid: u32, parent: u32, start: u64, argv: &[&str]) {
    put(home, "proc/stat", "cpu 0\nbtime 1000000\n");
    let zeros = "0 ".repeat(16);
    put(
        home,
        &format!("proc/{pid}/stat"),
        format!("{pid} (agent) S {parent} {pid} {zeros}{start} 0\n"),
    );
    let line: String = argv.iter().map(|arg| format!("{arg}\0")).collect();
    put(home, &format!("proc/{pid}/cmdline"), line);
    let folder = home.join("trees/build");
    fs::create_dir_all(&folder).unwrap();
    let link = home.join(format!("proc/{pid}/cwd"));
    if !link.exists() {
        symlink(folder, link).unwrap();
    }
}

/// The inventory of this computer alone, from the made process table below `home/proc`.
fn of_processes(home: &Path, args: &[&str]) -> Vec<Value> {
    let mut command = command(home, "/nonexistent");
    command
        .env("PLANGRAPH_AGENTS_PROC", home.join("proc"))
        .arg("agents-view")
        .args(args);
    printed(command)["hosts"][0]["agents"]
        .as_array()
        .unwrap()
        .clone()
}

fn row<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    let found = rows.iter().find(|row| row["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {rows:?}"))
}

fn failed(host: &Value, source: &str, reason: &str) -> bool {
    let wanted = json!({"source":source,"reason":reason});
    host["failed_sources"].as_array().unwrap().contains(&wanted)
}

fn fifo(at: &Path) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    assert!(Command::new("mkfifo").arg(at).status().unwrap().success());
}

#[test]
fn a_host_whose_last_agent_ended_no_longer_lists_it() {
    let (near, far) = (home(), home());
    // The other computer has no spawner: none of its record folders is there.
    let search = ssh_to(near.path(), far.path(), "");
    put(
        near.path(),
        ".local/state/plangraph/agents-view.json",
        json!({"hosts":[{"host":"far","readable":true,"collected_at":"2026-01-01T00:00:00Z",
            "agents":[{"name":"codex-5","state":"running","started_by":"hand"}]}]}),
    );
    let data = view(near.path(), &search, &["--json", "--write"]);
    let far = &data["hosts"][1];
    assert_eq!(far["readable"], true, "{far}");
    assert_eq!(far["agents"], json!([]), "{far}");
}

#[test]
fn a_blocked_job_keeps_why_it_waits_beside_the_run_of_its_session() {
    let home = home();
    let path = home.path();
    put(
        path,
        "state/runs/run-a/record.json",
        json!({"run_id":"run-a","status":"running","session_id":"sess-1"}),
    );
    put(
        path,
        ".claude/jobs/job-1/state.json",
        json!({"sessionId":"sess-1","state":"blocked","name":"asker"}),
    );
    // The daemon of Claude names a live process for the job, so its word counts.
    let own = std::process::id();
    let start = proc_start_time(Path::new("/proc"), own).unwrap();
    put(
        path,
        ".claude/daemon/roster.json",
        json!({"workers":{"job-1":{"sessionId":"sess-1","pid":own,"procStart":start.to_string()}}}),
    );
    let data = view(path, "/nonexistent", &["--json", "--local"]);
    let rows = data["hosts"][0]["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{data}");
    assert_eq!(rows[0]["state"], "blocked", "{data}");
    assert_eq!(rows[0]["wait"], "owner", "{data}");
}

/// Wait reasons from records survive even when there is no process evidence.
#[test]
fn a_blocked_job_keeps_why_it_waits_without_a_readable_roster() {
    let home = home();
    let path = home.path();
    put(
        path,
        ".claude/jobs/job-1/state.json",
        json!({"state":"blocked","name":"asker"}),
    );
    put(
        path,
        ".claude/jobs/job-2/state.json",
        json!({"state":"blocked","sessionId":"joined-session","name":"joined-job"}),
    );
    put(
        path,
        "state/runs/joined/record.json",
        json!({"status":"running","run_id":"joined","session_id":"joined-session"}),
    );
    put(
        path,
        "state/runs/queued/record.json",
        json!({"status":"queued","name":"queued"}),
    );
    for invalid in [false, true] {
        if invalid {
            put(path, ".claude/daemon/roster.json", "{");
        }
        let data = view(path, "/nonexistent", &["--json", "--local"]);
        let host = &data["hosts"][0];
        assert_eq!(failed(host, "claude-roster", "invalid"), invalid, "{host}");
        let rows = host["agents"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "{host}");
        assert_eq!(row(rows, "asker")["state"], "unknown", "{host}");
        assert_eq!(row(rows, "queued")["wait"], "place", "{host}");
        assert_eq!(row(rows, "asker")["wait"], "owner", "{host}");
        assert_eq!(row(rows, "joined")["state"], "unknown", "{host}");
        assert_eq!(row(rows, "joined")["wait"], "owner", "{host}");
    }
}

#[test]
fn a_parent_is_named_by_an_id_and_stays_only_with_that_agent() {
    let home = home();
    let path = home.path();
    process(path, 20, 1, 100, &["claude", "-p"]);
    process(path, 21, 20, 200, &["codex", "exec"]);
    let rows = of_processes(path, &["--json", "--write", "--local"]);
    let (lead, child) = (row(&rows, "claude-20"), row(&rows, "codex-21"));
    assert_eq!(child["parent"], "claude-20", "{child}");
    assert!(lead["id"].is_string(), "{lead}");
    assert_eq!(child["parent_id"], lead["id"], "{child}");
    assert_ne!(child["id"], lead["id"], "{child}");

    // The parent stays once it is gone, as long as the child is the same process.
    fs::remove_dir_all(path.join("proc/20")).unwrap();
    process(path, 21, 1, 200, &["codex", "exec"]);
    let rows = of_processes(path, &["--json", "--write", "--local"]);
    assert_eq!(row(&rows, "codex-21")["parent"], "claude-20", "{rows:?}");

    // Its number is used again: the new process has a name alike and no parent.
    process(path, 21, 1, 900, &["codex", "exec"]);
    let rows = of_processes(path, &["--json", "--write", "--local"]);
    let new = row(&rows, "codex-21");
    assert_eq!(new["parent"], Value::Null, "{new}");
    assert_eq!(new["parent_id"], Value::Null, "{new}");
}

#[test]
fn a_run_is_silent_only_past_the_limit_that_its_watchdog_has() {
    let home = home();
    let path = home.path();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    let slow = json!({"id":"opencode-go-muse-ember"});
    for (id, more) in [
        ("chosen", json!({"chosen_leg":slow})),
        (
            "in-flight",
            json!({"attempts":[{"leg":{"id":"quick"},"status":"failed"}],
            "plan":{"legs":[{"id":"quick"},{"id":"opencode-go-subq-savant"}]}}),
        ),
        ("card", json!({"card":{"stall_min":60}})),
        ("plain", json!({"chosen_leg":{"id":"quick"}})),
        ("measured", json!({"card":{"card_class":"wide"}})),
    ] {
        let mut record = json!({"run_id":id,"status":"running","role":"implement",
            "last_activity_ts":now - 1600.0});
        for (key, value) in more.as_object().unwrap() {
            record[key] = value.clone();
        }
        put(path, &format!("state/runs/{id}/record.json"), record);
    }
    put(
        path,
        "p90.json",
        json!({"wide":{"implement":{"stall_min":45}}}),
    );
    let mut command = command(path, "/nonexistent");
    command
        .env("PLANGRAPH_SPAWN_P90_TABLE", path.join("p90.json"))
        .args(["agents-view", "--json", "--local"]);
    let data = printed(command);
    let rows = data["hosts"][0]["agents"].as_array().unwrap();
    for (id, quiet) in [
        ("chosen", false),
        ("in-flight", false),
        ("card", false),
        ("plain", true),
        ("measured", false),
    ] {
        assert_eq!(row(rows, id)["quiet"], quiet, "{id}: {data}");
    }
}

#[test]
fn a_host_profile_that_does_not_answer_keeps_the_rows_of_the_disks() {
    let home = home();
    let path = home.path();
    computer(path, "box-a", "");
    let profile = path.join("checkout/configuration/hosts/box-a.toml");
    fs::remove_file(&profile).unwrap();
    fifo(&profile);
    let search = mounted(path, &[]);
    let data = view(path, &search, &["--json", "--local"]);
    let host = &data["hosts"][0];
    assert!(!host["disks"].as_array().unwrap().is_empty(), "{data}");
    assert!(failed(host, "disks", "timeout"), "{data}");
}

/// The host keeps the run record when its process table encounters a failure.
fn remote_process_failure(break_table: impl FnOnce(&Path), reason: &str) -> Value {
    let (near, far) = (home(), home());
    let search = ssh_to(near.path(), far.path(), "");
    let record = json!({"run_id":"run-far","status":"running"});
    put(far.path(), "state/runs/run-far/record.json", record);
    process(far.path(), 6, 1, 100, &["codex"]);
    fs::rename(far.path().join("proc/6"), far.path().join("6")).unwrap();
    break_table(far.path());
    let mut command = command(near.path(), &search);
    command
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", "2")
        .args(["agents-view", "--json"]);
    let data = printed(command);
    let far = &data["hosts"][1];
    assert_eq!(far["readable"], true, "{data}");
    row(far["agents"].as_array().unwrap(), "run-far");
    assert!(failed(far, "processes", reason), "{data}");
    assert!(!failed(&data["hosts"][0], "processes", reason), "{data}");
    far.clone()
}

/// A FIFO with no writer really blocks the remote scan beyond its deadline.
#[test]
fn a_process_table_that_does_not_answer_costs_another_host_only_that() {
    let far = remote_process_failure(|home| fifo(&home.join("5/stat")), "timeout");
    assert_eq!(far["agents"].as_array().unwrap().len(), 1, "{far}");
}

/// A failed process entry leaves other process rows visible on the same host.
#[test]
fn an_unreadable_process_entry_is_named_on_its_host() {
    let unreadable = |home: &Path| fs::create_dir_all(home.join("5/stat")).unwrap();
    let far = remote_process_failure(unreadable, "unreadable");
    row(far["agents"].as_array().unwrap(), "codex-6");
}

#[test]
fn a_host_that_sends_no_disks_is_named_as_a_failed_source() {
    let near = home();
    let path = near.path();
    let bin = path.join("bin");
    fs::create_dir(&bin).unwrap();
    // What a collector from before the list of disks answers.
    write_ready_script(
        &bin,
        "ssh",
        "#!/bin/sh\nprintf '%s' '{\"hosts\":[{\"readable\":true,\"agents\":[],\
         \"failed_sources\":[],\"resources\":{}}]}'\n",
    );
    put(
        path,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/x"}}}),
    );
    let search = format!("{}:/usr/bin:/bin", bin.display());
    let data = view(path, &search, &["--json"]);
    let far = &data["hosts"][1];
    assert_eq!(far["disks"], Value::Null, "{data}");
    assert!(failed(far, "disks", "unreadable"), "{data}");
}

/// Real collection discovers both harnesses and keeps the first checkout binding.
#[test]
fn collection_publishes_both_harnesses_with_bound_checkout_and_recorded_role() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let checkout = home.join("checkout");
    let codex = "01234567-0123-4567-8123-0123456789ab";
    let claude = "01234567-0123-4567-8123-0123456789ac";
    let hand = "01234567-0123-4567-8123-0123456789ad";
    let now = chrono::Utc::now().to_rfc3339();
    let write = |path: &str, lines: &str| {
        let path = home.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines).unwrap();
    };
    write("checkout/.git/HEAD", "ref: refs/heads/codex/batch-first\n");
    fs::create_dir_all(checkout.join(".git/objects")).unwrap();
    fs::create_dir_all(checkout.join(".git/refs/heads")).unwrap();
    write(
        "checkout/.git/config",
        "[remote \"origin\"]\n\turl = https://github.com/Example/Fixture.git\n",
    );
    write("checkout/BRIEF.md", "Plan item: example:FIRST-ITEM\n");
    write("words.txt", "# none\n");
    write("overflow.json", r#"{"hosts":{}}"#);
    for (name, id) in [("recorded", codex), ("hand", hand)] {
        write(
            &format!(".codex/sessions/2026/01/01/rollout-{name}.jsonl"),
            &format!(
                "{}\n",
                json!({"type":"session_meta","timestamp":now,"payload":{"id":id,"cwd":checkout}})
            ),
        );
    }
    write(
        ".claude/projects/work/session.jsonl",
        &format!(
            "{}\n",
            json!({"type":"assistant","timestamp":now,"sessionId":claude,
            "cwd":checkout,"message":{"id":"fixture","model":"claude-fixture",
            "usage":{"input_tokens":2,"output_tokens":1}}})
        ),
    );
    for (run, role, item) in [
        ("one", "review", "example:REVIEW-ITEM"),
        ("two", "implement", "example:FIRST-ITEM"),
        ("three", "fix", "example:SECOND-ITEM"),
    ] {
        let id = if role == "review" { claude } else { codex };
        write(
            &format!("state/runs/{run}/record.json"),
            &json!({"run_id":run,"session_id":id,"role":role,"item_key":item,
                "status":"completed","exit_code":0})
            .to_string(),
        );
    }
    let collect = || {
        let search = std::env::var("PATH").unwrap();
        let data = agents_view_support::view(home, &search, &["--local", "--json"]);
        data["hosts"][0]["harness_sessions"].clone()
    };
    let check = |snapshot: &Value| {
        assert_eq!(snapshot["complete"], true, "{snapshot}");
        let rows = snapshot["records"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        let row = |id| {
            rows.iter()
                .find(|row| row["id"] == pg_worker_core::resource_history::harness::session_tag(id))
                .unwrap()
        };
        assert_eq!(row(codex)["role"], "writer");
        assert!(row(codex)["item"].is_null());
        assert_eq!(row(hand)["item"], "example:FIRST-ITEM");
        assert_eq!(row(claude)["role"], "review");
        assert_eq!(row(claude)["item"], "example:REVIEW-ITEM");
        assert_eq!(row(claude)["tokens"]["total"], 3);
        for entry in rows {
            assert_eq!(entry["branch"], "codex/batch-first");
            assert!(entry["repository"].is_string());
            assert!(!entry.to_string().contains(&checkout.display().to_string()));
        }
    };
    check(&collect());
    write("checkout/.git/HEAD", "ref: refs/heads/codex/batch-second\n");
    write("checkout/BRIEF.md", "Plan item: example:SECOND-ITEM\n");
    check(&collect());
}
