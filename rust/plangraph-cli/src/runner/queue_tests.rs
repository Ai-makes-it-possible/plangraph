use super::*;
use serde_json::json;
use std::collections::HashMap;

const LABEL: &str = "plangraph-linux-dell";
const POOL: &str = "plangraph-queue-pool-test";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PR_HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";

/// A trusted test record with one admitted runner.
fn pool(online: bool) -> Pool {
    Pool {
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
    assert!(labels.get("unknown").is_none());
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

#[derive(Default)]
struct Fake {
    reads: HashMap<String, Value>,
    runners: Vec<Value>,
    jobs: Vec<Value>,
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
            ("actions/runs/12/attempts/2/jobs?per_page=100", Some("jobs")) => Ok(self.jobs.clone()),
            _ => Err(format!("unexpected page {path}")),
        }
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

/// Multi-label, wrong event, and incorrect runner readbacks never confer qualification.
#[test]
fn queue_refresh_rejects_untrusted_canary_readback() {
    let labels = canary_labels(&json!({"first": LABEL}).to_string()).unwrap();
    for field in ["labels", "run_attempt", "conclusion", "runner_name"] {
        let mut api = forge();
        api.jobs[0][field] = json!(null);
        assert!(
            refresh(&mut api, 42, POOL, &labels, &[11], || 100).is_err(),
            "{field}"
        );
        assert!(api.reads.get(POOL_VARIABLE).is_none());
    }
    let mut api = forge();
    api.reads.get_mut("actions/runs/11").unwrap()["head_repository"]["id"] = json!(43);
    assert!(refresh(&mut api, 42, POOL, &labels, &[11], || 100).is_err());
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
    assert!(origin::verify(&mut api, 42, branch, BASE, COMMIT, &history).is_ok());
    assert!(origin::verify(
        &mut api,
        42,
        branch,
        BASE,
        COMMIT,
        &format!("{COMMIT} {BASE}\n")
    )
    .is_err());
    api.reads.get_mut("pulls/9").unwrap()["head"]["repo"]["id"] = json!(43);
    assert!(origin::verify(&mut api, 42, branch, BASE, COMMIT, &history).is_err());
}
