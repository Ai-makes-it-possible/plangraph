//! A record that is over gets no row, is not kept and hides no other record of its session.
use super::*;

/// The run of a session holds its item. An ended run of the same session takes neither that run
/// nor a queued one away.
#[cfg(target_os = "linux")]
#[test]
fn an_ended_record_hides_no_other_of_its_session() {
    let home = fixture();
    empty_sources(&home);
    for (id, status, session, name) in [
        ("held-over", "completed", "s-held", "old"),
        ("held-bare", "running", "s-held", "held"),
        ("next-over", "completed", "s-next", "last"),
        ("next-queued", "queued", "s-next", "queued"),
    ] {
        let mut run = json!({"run_id":id,"status":status,"session_id":session,"name":name});
        if name == "held" {
            run["item"] = json!("demo:a-1");
        }
        put(&home, &format!("state/runs/{id}/record.json"), run);
    }
    put(
        &home,
        ".claude/jobs/held/state.json",
        json!({"state":"done","sessionId":"s-held","name":"own name"}),
    );
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let live = json!({"sessionId":"s-held","pid":own,"procStart":start.to_string()});
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":{"held":live}}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    let rows = [("held", "waiting"), ("queued", "unknown")];
    assert_eq!(states(&data), pairs(&rows), "{data}");
    let agents = data["agents"].as_array().unwrap();
    let held = agents.iter().find(|row| row["name"] == "held").unwrap();
    assert_eq!(held["item"], "demo:a-1");
    cleanup(&home);
}

/// Every record that is found is held until all are read; one that is over is not handed back.
#[test]
fn a_record_that_is_over_is_not_kept() {
    let home = fixture();
    let mut inventory = Inventory::new("local", 0.0, Roster::read(&home).0);
    for (id, status, kept) in [("over", "completed", false), ("open", "queued", true)] {
        let file = format!("state/runs/{id}/record.json");
        put(&home, &file, json!({"status":status}));
        let found = inventory.find("runs", Source::Run, home.join(&file), true);
        assert_eq!(found.is_some(), kept, "{status}");
    }
    cleanup(&home);
}

/// A run that has only its run id and a session record that carries both ids are one session,
/// whichever of them is read first: the job of that session gets no row of its own.
#[cfg(target_os = "linux")]
#[test]
fn a_record_with_both_ids_joins_them_to_one_row() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let proc = json!({"pid":own,"start_time":start});
    let proven = json!({"pid":own,"procStart":start.to_string()});
    let mut workers = serde_json::Map::new();
    // The live run is read before the record that links its id to the session.
    let run = json!({"run_id":"run-first","status":"running","proc":proc,"name":"first"});
    put(&home, "state/runs/run-first/record.json", run);
    let link = json!({"state":"running","run_id":"run-first","session_id":"s-first"});
    put(&home, "state/sessions/first.json", link);
    // Two records that share no id, and the one that links them is read last of the three.
    let run = json!({"run_id":"run-split","status":"running","proc":proc,"name":"split"});
    put(&home, "state/runs/run-split/record.json", run);
    let session = json!({"state":"running","session_id":"s-split","name":"session half"});
    put(&home, "state/sessions/split.json", session);
    let link = json!({"status":"running","run_id":"run-split","session_id":"s-split"});
    put(&home, "state/runs/run-link/record.json", link);
    for id in ["first", "split"] {
        let session = format!("s-{id}");
        let job = json!({"state":"blocked","sessionId":session,"name":format!("job {id}")});
        put(&home, &format!(".claude/jobs/{id}/state.json"), job);
        let mut worker = proven.clone();
        worker["sessionId"] = json!(session);
        workers.insert(id.to_owned(), worker);
    }
    put(
        &home,
        ".claude/daemon/roster.json",
        json!({"workers":workers}),
    );
    let data = local(&home, &home.join("state"), "local", 0.0);
    let rows = [("first", "blocked"), ("split", "blocked")];
    assert_eq!(states(&data), pairs(&rows), "{data}");
    cleanup(&home);
}

/// A job that proves nothing says nothing against a record whose process is proven alive.
#[cfg(target_os = "linux")]
#[test]
fn an_unknown_job_replaces_no_proven_state() {
    let home = fixture();
    empty_sources(&home);
    let own = std::process::id();
    let start = pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), own).unwrap();
    let run = json!({"run_id":"run-live","status":"running","session_id":"s-live",
        "name":"live","proc":{"pid":own,"start_time":start}});
    put(&home, "state/runs/run-live/record.json", run);
    let job = json!({"state":"working","sessionId":"s-live","name":"own name"});
    put(&home, ".claude/jobs/live/state.json", job);
    // Without a start time the worker leaves the life of the job undecided.
    let workers = json!({"workers":{"live":{"sessionId":"s-live","pid":own}}});
    put(&home, ".claude/daemon/roster.json", workers);
    let data = local(&home, &home.join("state"), "local", 0.0);
    assert_eq!(states(&data), pairs(&[("live", "running")]), "{data}");
    cleanup(&home);
}
