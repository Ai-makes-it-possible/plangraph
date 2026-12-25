use super::*;
use serde_json::json;
use std::collections::HashMap;

#[path = "queue/hand_out_tests.rs"]
mod hand_out_cases;

const LABEL: &str = "plangraph-linux-dell";
const POOL: &str = "plangraph-queue-pool-test";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PR_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// A trusted test record with one admitted runner.
fn pool(online: bool) -> Pool {
    Pool {
        canary_version: CANARY_VERSION,
        repository_id: 42,
        label: POOL.into(),
        observed_at: 100,
        expires_at: 100 + TTL,
        runners: vec![Admitted {
            id: 7,
            online,
            canary_job_id: 123,
        }],
    }
}

/// Only an enabled and verified candidate gets a fresh scalar route with a live runner.
#[test]
fn queue_record_falls_back_for_all_ineligible_states() {
    assert_eq!(pool(true).placement(42, 100), Ok(POOL));
    assert!(pool(false).placement(42, 100).is_err());
    assert!(pool(true).placement(41, 100).is_err());
    assert!(pool(true).placement(42, 99).is_err());
    assert!(pool(true).placement(42, 100 + TTL).is_err());
    let mut invalid = pool(true);
    invalid.expires_at += 1;
    assert!(invalid.placement(42, 100).is_err());
    invalid.expires_at -= 1;
    invalid.runners.push(invalid.runners[0].clone());
    assert!(invalid.placement(42, 100).is_err());
    let mut older = pool(true);
    older.canary_version -= 1;
    assert_eq!(older.placement(42, 100), Err("other_canary_version"));
    let mut unstated = serde_json::to_value(pool(true)).unwrap();
    unstated.as_object_mut().unwrap().remove("canary_version");
    assert!(serde_json::from_value::<Pool>(unstated).is_err());
    let mut record = serde_json::to_value(pool(true)).unwrap();
    record["label"] = json!([POOL, LABEL]);
    assert!(serde_json::from_value::<Pool>(record).is_err());
}

/// Every canary slot must resolve to a distinct, approved scalar label.
#[test]
fn queue_canary_refuses_label_lists_unknown_slots_and_aliases() {
    let raw = json!({"first": LABEL}).to_string();
    let labels = canary_labels(&raw).unwrap();
    assert_eq!(labels.get("first").unwrap(), LABEL);
    assert!(!labels.contains_key("unknown"));
    for invalid in [
        json!({"first": [LABEL]}),
        json!({"first": "ubuntu-24.04"}),
        json!({"first": LABEL, "second": LABEL}),
        json!({}),
    ] {
        assert!(canary_labels(&invalid.to_string()).is_err());
    }
    assert!(canary_labels(&format!(
        r#"{{"first":"{LABEL}","first":"plangraph-linux-ws"}}"#
    ))
    .is_err());
}

/// One slot and one pool entry per approved label: any three pass, also on one computer, and no fourth does.
#[test]
fn queue_admits_one_runner_per_approved_label() {
    let (dell, ws, tower) = (LABEL, "plangraph-linux-ws", "plangraph-linux-tower");
    let three = json!({"first": dell, "second": ws, "third": tower});
    assert_eq!(canary_labels(&three.to_string()).unwrap().len(), 3);
    for invalid in [
        json!({"first": tower, "second": tower}),
        json!({"first": "plangraph-linux-unknown"}),
        json!({"first": dell, "second": ws, "third": tower, "fourth": tower}),
    ] {
        assert!(canary_labels(&invalid.to_string()).is_err(), "{invalid}");
    }
    let one_computer = json!({
        "ws": ws,
        "ws2": "plangraph-linux-ws-2",
        "ws3": "plangraph-linux-ws-3",
    });
    assert_eq!(canary_labels(&one_computer.to_string()).unwrap().len(), 3);
    let mut four = one_computer.clone();
    four["tower"] = json!(tower);
    assert!(canary_labels(&four.to_string()).is_err(), "{four}");
    let mut record = pool(true);
    for (id, canary_job_id) in [(8, 124), (9, 125)] {
        record.runners.push(Admitted {
            id,
            online: true,
            canary_job_id,
        });
    }
    assert_eq!(record.placement(42, 100), Ok(POOL));
    record.runners.push(Admitted {
        id: 10,
        online: true,
        canary_job_id: 126,
    });
    assert!(record.placement(42, 100).is_err());
}

#[derive(Default)]
struct Fake {
    reads: HashMap<String, Value>,
    runners: Vec<Value>,
    jobs: Vec<Value>,
    lists: HashMap<(String, String), Vec<Value>>,
}

impl Fake {
    /// Serve one listing under exactly this endpoint and response field.
    fn list(&mut self, path: &str, field: &str, rows: Vec<Value>) {
        self.lists.insert((path.into(), field.into()), rows);
    }
}

impl Github for Fake {
    /// Return fake PR or canary metadata only for an explicitly expected read.
    fn value(&mut self, path: &str) -> Result<Value, String> {
        self.reads
            .get(path)
            .cloned()
            .ok_or_else(|| format!("unexpected read {path}"))
    }
    /// Read the pinned canary attempt or runner inventory.
    fn pages(&mut self, path: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        match (path, field) {
            ("actions/runners?per_page=100", Some("runners")) => Ok(self.runners.clone()),
            ("actions/runs/11/attempts/2/jobs?per_page=100", Some("jobs")) => Ok(self.jobs.clone()),
            _ => Err(format!("unexpected page {path}")),
        }
    }
    /// Read one complete listing of the capacity check.
    fn inventory(&mut self, path: &str, field: &str) -> Result<Vec<Value>, String> {
        self.lists
            .get(&(path.into(), field.into()))
            .cloned()
            .ok_or_else(|| format!("unexpected listing {path} {field}"))
    }
    /// Pool policy uses the complete inventory.
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        panic!()
    }
    /// Pool policy never reads job logs.
    fn log(&mut self, _: u64) -> Result<String, String> {
        panic!()
    }
    /// Pool policy leaves retry authority with the queue driver.
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!()
    }
}

/// Model GitHub's label mutation and record write so tests see the order.
impl PoolWriter for Fake {
    fn label(&mut self, id: u64, label: &str, add: bool) -> Result<(), String> {
        let entry = self
            .runners
            .iter_mut()
            .find(|runner| runner["id"] == id)
            .unwrap();
        let labels = entry["labels"].as_array_mut().unwrap();
        if add {
            labels.push(json!({"name": label, "type": "custom"}));
        } else {
            labels.retain(|v| v["name"] != label);
        }
        Ok(())
    }

    fn publish(&mut self, pool: &Pool) -> Result<(), String> {
        self.reads
            .insert(POOL_VARIABLE.into(), serde_json::to_value(pool).unwrap());
        Ok(())
    }
}

/// Model the repository inventory and successful job as independent forge responses.
fn forge() -> Fake {
    let mut api = Fake::default();
    api.reads.insert(
        "actions/runs/11".into(),
        json!({
            "id": 11, "run_attempt": 2, "event": "workflow_dispatch",
            "path": WORKFLOW, "head_branch": "main", "status": "completed", "conclusion": "success",
            "repository": {"id": 42}, "head_repository": {"id": 42},
        }),
    );
    api.runners = vec![json!({
        "id": 7, "name": LABEL, "os": "Linux", "status": "online", "ephemeral": false,
        "labels": [{"name": LABEL, "type": "custom"}],
    })];
    api.jobs.push(json!({
        "id": 123, "run_id": 11, "run_attempt": 2, "name": CANARY_JOB,
        "runner_id": 7, "runner_name": LABEL, "labels": [LABEL],
        "status": "completed", "conclusion": "success",
    }));
    api
}

/// A green job qualifies only its current registration, and deletion revokes a stale label.
#[test]
fn queue_refresh_admits_only_authenticated_runner_ids() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    let mut api = forge();
    let observed = refresh(&mut api, 42, POOL, &labels, &[11], || 100).unwrap();
    assert_eq!(observed.pool.placement(42, 100), Ok(POOL));
    assert!(observed.unavailable.is_empty());
    assert_eq!(api.reads[POOL_VARIABLE]["runners"][0]["canary_job_id"], 123);

    api.runners[0]["status"] = json!("offline");
    let refreshed = refresh(&mut api, 42, POOL, &labels, &[11], || 101).unwrap();
    assert!(refreshed.pool.placement(42, 101).is_err());
    assert_eq!(refreshed.unavailable, [7]);

    api.runners[0]["id"] = json!(8);
    let refreshed = refresh(&mut api, 42, POOL, &labels, &[11], || 102).unwrap();
    assert!(refreshed.pool.runners.is_empty());
    assert_eq!(refreshed.unavailable, [7]);
    assert_eq!(api.runners[0]["labels"].as_array().unwrap().len(), 1);
}

/// `runner register` sets no default labels, and GitHub then answers `unknown` for the system.
#[test]
fn queue_refresh_reads_the_system_of_a_registration_without_default_labels() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    for (os, admitted) in [
        (json!("unknown"), true),
        (json!("Linux"), true),
        (json!("Windows"), false),
        (json!("macOS"), false),
        (Value::Null, false),
    ] {
        let mut api = forge();
        api.runners[0]["os"] = os.clone();
        let observed = refresh(&mut api, 42, POOL, &labels, &[11], || 100).unwrap();
        assert_eq!(observed.pool.runners.len(), usize::from(admitted), "{os}");
        assert_eq!(observed.pool.placement(42, 100).is_ok(), admitted, "{os}");
    }
}

/// A green run from before a check was added renews no place. The workflow states the version the verifier reads.
#[test]
fn queue_refresh_accepts_only_the_present_canary_version() {
    let workflow = include_str!("../../../../.github/workflows/ci-queue-support.yml");
    assert!(CANARY_JOB.ends_with(&format!("(prerequisites {CANARY_VERSION})")));
    let stated = format!("    name: {CANARY_JOB}");
    assert!(workflow.lines().any(|line| line == stated), "{stated}");
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    for (name, accepted) in [("Queue Linux runner canary", false), (CANARY_JOB, true)] {
        let mut api = forge();
        api.jobs[0]["name"] = json!(name);
        let observed = refresh(&mut api, 42, POOL, &labels, &[11], || 100);
        assert_eq!(observed.is_ok(), accepted, "{name}");
        assert_eq!(api.reads.contains_key(POOL_VARIABLE), accepted, "{name}");
    }
}

/// Multi-label, wrong event, and incorrect runner readbacks never confer qualification.
#[test]
fn queue_refresh_rejects_untrusted_canary_readback() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    for (field, value) in [
        ("labels", Value::Null),
        ("labels", json!([LABEL, "plangraph-linux-ws"])),
        ("run_attempt", json!(3)),
        ("conclusion", json!("failure")),
        ("runner_name", json!("another-runner")),
    ] {
        let mut api = forge();
        api.jobs[0][field] = value;
        assert!(
            refresh(&mut api, 42, POOL, &labels, &[11], || 100).is_err(),
            "{field}"
        );
        assert!(!api.reads.contains_key(POOL_VARIABLE));
    }
    for (field, value) in [
        ("event", json!("pull_request")),
        ("event", json!("schedule")),
        ("head_repository", json!({"id": 43})),
        ("head_branch", json!("topic")),
    ] {
        let mut api = forge();
        api.reads.get_mut("actions/runs/11").unwrap()[field] = value;
        assert!(
            refresh(&mut api, 42, POOL, &labels, &[11], || 100).is_err(),
            "{field}"
        );
        assert!(!api.reads.contains_key(POOL_VARIABLE));
    }
}

/// Bind all contributions to the same repository and fail closed for ambiguous candidates.
#[test]
fn queue_origin_refuses_forks_and_unproven_queue_members() {
    let mut api = forge();
    api.reads.insert(
        "pulls/9".into(),
        json!({
            "number": 9, "state": "open",
            "head": {"repo": {"id": 42}, "sha": PR_HEAD},
            "base": {"repo": {"id": 42}, "ref": "main"},
        }),
    );
    let history = format!("{COMMIT} {BASE} {PR_HEAD}\n");
    let branch = "refs/heads/gh-readonly-queue/main/pr-9-proof";
    assert!(origin::verify(&mut api, 42, branch, BASE, COMMIT, &history, None).is_ok());
    assert!(origin::verify(
        &mut api,
        42,
        branch,
        BASE,
        COMMIT,
        &format!("{COMMIT} {BASE}\n"),
        None,
    )
    .is_err());
    api.reads.get_mut("pulls/9").unwrap()["head"]["repo"]["id"] = json!(43);
    assert!(origin::verify(&mut api, 42, branch, BASE, COMMIT, &history, None).is_err());
}

/// Bind both commits of a stacked group to the exact, authenticated inventory and PR heads.
#[test]
fn queue_origin_requires_complete_stacked_membership() {
    let earlier = "d".repeat(40);
    let earlier_head = "e".repeat(40);
    let history = format!("{COMMIT} {earlier} {PR_HEAD}\n{earlier} {BASE} {earlier_head}\n");
    let good = json!([
        {"number": 8, "head": {"sha": earlier_head}},
        {"number": 9, "head": {"sha": PR_HEAD}},
    ]);
    let mut api = Fake::default();
    for (number, sha) in [(8, earlier_head.as_str()), (9, PR_HEAD)] {
        api.reads.insert(
            format!("pulls/{number}"),
            json!({
                "number": number, "state": "open", "head": {"sha": sha, "repo": {"id": 42}},
                "base": {"ref": "main", "repo": {"id": 42}},
            }),
        );
    }
    api.reads.insert(
        "actions/runs/67".into(),
        json!({
            "id": 67, "event": "merge_group", "repository": {"id": 42},
            "head_repository": {"id": 42}, "head_sha": COMMIT, "pull_requests": good,
        }),
    );
    let verify = |api: &mut Fake| {
        origin::verify(
            api,
            42,
            "refs/heads/gh-readonly-queue/main/pr-9-proof",
            BASE,
            COMMIT,
            &history,
            Some(67),
        )
    };
    assert_eq!(verify(&mut api), Ok(()));
    for (inventory, reason) in [
        (json!([]), "incomplete queue membership"),
        (json!([good[0], good[0]]), "ambiguous queue membership"),
        (
            json!([good[0], {"number": 10, "head": {"sha": PR_HEAD}}]),
            "run membership disagrees with the queue ref",
        ),
    ] {
        api.reads.get_mut("actions/runs/67").unwrap()["pull_requests"] = inventory;
        assert_eq!(verify(&mut api).unwrap_err(), reason);
    }
    api.reads.get_mut("actions/runs/67").unwrap()["pull_requests"] = good;
    api.reads.get_mut("pulls/8").unwrap()["head"]["repo"]["id"] = json!(43);
    assert_eq!(
        verify(&mut api).unwrap_err(),
        "queue PR identity does not prove same-repository origin"
    );
}

/// Pin a Git flag that remains effective after host command environment isolation.
#[test]
fn queue_origin_disables_git_replacements_in_argv() {
    let command = origin::history_command(BASE, COMMIT);
    assert_eq!(command.get_args().next().unwrap(), "--no-replace-objects");
}
