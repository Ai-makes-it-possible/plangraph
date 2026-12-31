//! Registered roles through the local inventory with a synthetic process table.
use super::local_with_proc;
use crate::agent_view_projection::{mask_words, project_view};
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const NOW: f64 = 1_020.0;
const PID: u32 = 123;
const START: u64 = 456;
const BOOT: &str = "fixture-boot";

struct Host(tempfile::TempDir);

impl Host {
    /// Set up only the sources the local inventory reads.
    fn new() -> Self {
        let host = Self(tempfile::tempdir().unwrap());
        for dir in ["state/runs", "state/sessions", "home/.claude/jobs"] {
            fs::create_dir_all(host.path(dir)).unwrap();
        }
        host.put("proc/sys/kernel/random/boot_id", BOOT);
        host.process(PID, START, 'S');
        host
    }

    /// Locate a source inside the fixture.
    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    /// Set a process state and start tick in the made process table.
    fn process(&self, pid: u32, start: u64, state: char) {
        let path = format!("proc/{pid}/stat");
        self.put(
            &path,
            format!(
                "{pid} (fixture daemon) {state} 1 1 {}{start} 0",
                "0 ".repeat(16)
            ),
        );
    }

    /// Write a file in the fixture's own tree.
    fn put(&self, path: &str, text: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Publish a synthetic record to the production session directory.
    fn session(&self, file: &str, record: &Value) {
        self.put(&format!("state/sessions/{file}.json"), record.to_string());
    }

    /// Read inventory through the same collector as agents-view.
    fn inventory(&self) -> Value {
        let home = self.path("home");
        let proc = self.path("proc");
        local_with_proc(
            &home,
            &self.path("state"),
            "fixture",
            NOW,
            Some(crate::agent_view_processes::scan(&proc, &home)),
            &proc,
        )
    }
}

/// A registration with legacy metadata that must never affect the role row.
fn registered(key: &str, seq: u64, label: &str, provider: &str, activity: &str) -> Value {
    json!({
        "name": key, "seq": seq, "ts": 1_000,
        "session_id": "fixture-private-session", "run_id": "fixture-private-run",
        "job_id": "fixture-job", "model": "fixture-private-model",
        "parent_session": "fixture-private-parent", "prompt_file": "fixture-private-prompt",
        "item": "fixture-private-project:ITEM", "role": "writer", "state": "blocked",
        "wait": "owner", "proc": {"pid": PID, "start_time": START},
        "fleet_role": {
            "version": 1, "provider": provider, "public_label": label, "activity": activity,
            "lease_expires_ts": 1_060,
            "holder": {"pid": PID, "start_time": START, "boot_id": BOOT}
        }
    })
}

/// A daemon can hold distinct roles, and copies of one registration count once.
#[test]
fn two_roles_share_one_daemon_beside_legacy_session() {
    let host = Host::new();
    let codex = registered(
        "fixture-private-alpha",
        1,
        "Fleet coordinator",
        "codex",
        "event_wait",
    );
    host.session("first", &codex);
    let mut duplicate = codex;
    duplicate["prompt_file"] = json!("a different ignored field");
    host.session("copy", &duplicate);
    host.session(
        "second",
        &registered("fixture-private-beta", 1, "Fleet planner", "claude", "turn"),
    );
    host.session(
        "ordinary",
        &json!({
            "name":"Ordinary session","ts":1_000,"session_id":"fixture-private-session",
            "run_id":"fixture-private-run","state":"running"
        }),
    );

    let result = host.inventory();
    let rows = result["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{result}");
    let find = |name: &str| rows.iter().find(|r| r["name"] == name).unwrap();
    let coordinator = find("Fleet coordinator");
    let planner = find("Fleet planner");
    assert_eq!(coordinator["runtime"], "codex");
    assert_eq!(coordinator["role"], "coordinator");
    assert_eq!(coordinator["state"], "waiting");
    assert_eq!(coordinator["wait"], "next_event");
    assert_eq!(coordinator["age_s"], 20.0);
    assert_eq!(coordinator["writer"], false);
    assert_eq!(coordinator["started_by"], "spawner");
    assert_eq!(planner["runtime"], "claude");
    assert_eq!(planner["state"], "running");
    assert!(planner["wait"].is_null());
    assert_ne!(coordinator["id"], planner["id"]);
    assert_eq!(find("Ordinary session")["runtime"], "spawner-run");
    assert_eq!(find("Ordinary session")["state"], "unknown");
    for row in [coordinator, planner] {
        for field in ["parent", "folder", "model", "item", "project"] {
            assert!(row[field].is_null(), "{row}");
        }
        let id = row["id"].as_str().unwrap();
        assert_eq!(id.len(), 16);
        let text = row.to_string();
        assert!(!text.contains("fixture-private"), "{text}");
        assert!(!text.contains(BOOT), "{text}");
        assert!(row.get("fleet_role").is_none(), "{text}");
    }
    assert!(result["resources"]["places"].is_null());

    host.put("words.txt", "Fleet\n");
    let mut published = project_view(&json!({"hosts":[result]}));
    mask_words(&mut published, &host.path("words.txt"));
    let text = published.to_string();
    assert!(text.contains("[redacted] coordinator"), "{text}");
    assert!(!text.contains("fixture-private"), "{text}");

    host.put("home/.claude/daemon/roster.json", r#"{"workers":{}}"#);
    let inventory = host.inventory();
    let rows = inventory["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{inventory}");
    assert!(rows.iter().all(|row| row["role"] == "coordinator"));
}

/// A takeover is chosen by generation, with unknown activity kept unknown.
#[test]
fn newest_generation_wins_and_expiry_does_not_restore_retired_holder() {
    let host = Host::new();
    let old = registered(
        "fixture-private-alpha",
        1,
        "Old role",
        "claude",
        "event_wait",
    );
    let mut new = registered(
        "fixture-private-alpha",
        2,
        "New role",
        "codex",
        "some-private-activity",
    );
    host.process(124, 789, 'R');
    new["ts"] = json!(1_010);
    new["fleet_role"]["holder"]["pid"] = json!(124);
    new["fleet_role"]["holder"]["start_time"] = json!(789);
    host.session("z-older", &old);
    host.session("a-newer", &new);
    let result = host.inventory();
    let rows = result["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{result}");
    let row = &rows[0];
    assert_eq!(row["name"], "New role");
    assert_eq!(row["runtime"], "codex");
    assert_eq!(row["age_s"], 10.0);
    assert_eq!(row["state"], "unknown");
    assert!(row["wait"].is_null());
    assert!(!row.to_string().contains("some-private-activity"));
    let id = row["id"].clone();
    new["fleet_role"]
        .as_object_mut()
        .unwrap()
        .remove("activity");
    new["fleet_role"]["lease_expires_ts"] = json!(1_080);
    host.session("a-newer", &new);
    let result = host.inventory();
    assert_eq!(result["agents"][0]["id"], id);
    assert_eq!(result["agents"][0]["state"], "unknown");
    assert!(result["agents"][0]["wait"].is_null());
    new["fleet_role"]["lease_expires_ts"] = json!(1_020);
    host.session("a-newer", &new);
    assert_eq!(host.inventory()["agents"], json!([]));
}

/// At one generation, disagreeing holders or signals supply no authoritative role.
#[test]
fn conflicting_current_registrations_suppress_the_role() {
    let host = Host::new();
    let old = registered("fixture-private-alpha", 1, "Old role", "codex", "turn");
    let a = registered("fixture-private-alpha", 2, "Current role", "codex", "turn");
    let mut b = a.clone();
    host.process(124, 789, 'R');
    b["fleet_role"]["holder"]["pid"] = json!(124);
    b["fleet_role"]["holder"]["start_time"] = json!(789);
    host.session("historical", &old);
    host.session("first", &a);
    host.session("second", &b);
    assert_eq!(host.inventory()["agents"], json!([]));
}

/// Only an exact live process from the same boot can attest a current lease.
#[test]
fn dead_reused_unreadable_and_prior_boot_holders_are_omitted() {
    let host = Host::new();
    let record = registered(
        "fixture-private-alpha",
        1,
        "Fleet role",
        "claude",
        "event_wait",
    );
    host.session("role", &record);
    assert_eq!(host.inventory()["agents"].as_array().unwrap().len(), 1);
    host.process(PID, START + 1, 'S');
    assert_eq!(host.inventory()["agents"], json!([]));
    host.process(PID, START, 'Z');
    assert_eq!(host.inventory()["agents"], json!([]));
    fs::remove_file(host.path("proc/123/stat")).unwrap();
    assert_eq!(host.inventory()["agents"], json!([]));
    fs::create_dir(host.path("proc/123/stat")).unwrap();
    assert_eq!(host.inventory()["agents"], json!([]));
    fs::remove_dir(host.path("proc/123/stat")).unwrap();
    host.process(PID, START, 'S');
    host.put("proc/sys/kernel/random/boot_id", "changed-boot");
    assert_eq!(host.inventory()["agents"], json!([]));
}

/// Missing, malformed and unpublishable evidence never becomes a legacy row.
#[test]
fn invalid_registrations_cannot_fall_back_to_legacy_evidence() {
    let host = Host::new();
    let prior = registered("fixture-private-alpha", 1, "Retired role", "claude", "turn");
    host.session("prior", &prior);
    let record = registered(
        "fixture-private-alpha",
        2,
        "Fleet role",
        "claude",
        "event_wait",
    );
    for (field, value) in [
        ("version", json!(2)),
        ("provider", json!("other")),
        ("public_label", json!("bad/label")),
        ("lease_expires_ts", Value::Null),
        ("holder", json!({"pid": PID})),
    ] {
        let mut invalid = record.clone();
        invalid["fleet_role"][field] = value;
        host.session("role", &invalid);
        assert_eq!(host.inventory()["agents"], json!([]), "{field}");
    }
    for (field, value) in [
        ("seq", json!(0)),
        ("ts", json!(2_000)),
        ("stopped_ts", json!(1_015)),
        ("fleet_role", Value::Null),
    ] {
        let mut invalid = record.clone();
        invalid[field] = value;
        host.session("role", &invalid);
        assert_eq!(host.inventory()["agents"], json!([]), "{field}");
    }
    host.put("state/sessions/role.json", b"{");
    let view = host.inventory();
    assert_eq!(view["agents"], json!([]));
    assert_eq!(
        view["failed_sources"],
        json!([{"source":"sessions","reason":"invalid"}])
    );
}

/// Across a turn boundary only the verified role represents its agent in publication.
#[test]
fn verified_role_replaces_hand_row_only_while_holder_evidence_agrees() {
    let host = Host::new();
    host.put(
        "proc/123/cmdline",
        b"claude\0-p\0--api-key=fixture-secret-argument\0",
    );
    let hand = host.inventory();
    let original = &hand["agents"][0];
    assert_eq!(original["runtime"], "claude");
    assert_eq!(original["started_by"], "hand");
    let worker_id = original["id"].clone();
    let mut role = registered("fixture-private-alpha", 1, "Fleet role", "claude", "turn");
    host.put("words.txt", "Fleet\n");
    let publish = || {
        let view = host.inventory();
        let mut page = project_view(&json!({"hosts":[view]}));
        mask_words(&mut page, &host.path("words.txt"));
        page
    };
    host.session("role", &role);
    let running = publish();
    let rows = running["hosts"][0]["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{running}");
    let id = &rows[0]["id"];
    assert_ne!(id, &worker_id);
    assert_eq!(rows[0]["state"], "running");
    assert!(rows[0]["wait"].is_null());
    assert_eq!(rows[0]["name"], "[redacted] role");
    assert_eq!(rows[0]["started_by"], "spawner");

    role["fleet_role"]["activity"] = json!("event_wait");
    host.session("role", &role);
    let waiting = publish();
    let rows = waiting["hosts"][0]["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{waiting}");
    assert_eq!(&rows[0]["id"], id);
    assert_eq!(rows[0]["state"], "waiting");
    assert_eq!(rows[0]["wait"], "next_event");
    for page in [running, waiting] {
        let text = page.to_string();
        for private in ["fixture-private", "fixture-secret-argument", BOOT] {
            assert!(!text.contains(private), "{text}");
        }
    }

    host.process(124, START + 2, 'S');
    host.put("proc/124/cmdline", b"gemini\0");
    let alongside = host.inventory();
    let rows = alongside["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{alongside}");
    assert_eq!(rows[0]["runtime"], "gemini");
    assert_eq!(rows[0]["started_by"], "hand");
    assert_eq!(rows[1]["role"], "coordinator");

    host.process(PID, START + 1, 'S');
    let reused = host.inventory();
    let rows = reused["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{reused}");
    assert_eq!(rows[0]["runtime"], "claude");
    assert_eq!(rows[0]["started_by"], "hand");
    assert_ne!(rows[0]["id"], worker_id);

    host.process(PID, START, 'S');
    host.put("state/sessions/unreadable.json", b"{");
    let view = host.inventory();
    let rows = view["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{view}");
    assert_eq!(rows[0]["id"], worker_id);
    assert_eq!(rows[0]["started_by"], "hand");
    assert_eq!(
        view["failed_sources"],
        json!([{"source":"sessions","reason":"invalid"}])
    );
}
