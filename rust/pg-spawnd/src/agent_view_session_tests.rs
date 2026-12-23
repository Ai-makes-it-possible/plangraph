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
