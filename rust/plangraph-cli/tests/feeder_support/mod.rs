//! Shared fake keeper registry and host for feeder batch and slot tests.
#![allow(dead_code)]
use plangraph_cli::feeder::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Barrier, Mutex};

pub fn facts(host: &str) -> HostFacts {
    serde_json::from_value(
        json!({"host":host,"free_ram_bytes":8000000000u64,"free_disk_bytes":20000000000u64,
        "quota_remaining_percent":80,"observed_at":1000,"now":1001}),
    )
    .unwrap()
}
pub fn item(key: &str, priority: i64, files: &[&str]) -> Value {
    json!({"key":format!("plangraph:{key}"),"title":key,"priority":priority,"state":"open",
        "created_at":"2026-01-01T00:00:00Z","note":format!("files: {}", json!(files))})
}
pub fn ready(items: Vec<Value>) -> Value {
    json!({"items":items})
}
pub fn policy(batch: usize) -> Policy {
    Policy {
        batch_max_items: batch,
        ..Policy::default()
    }
}

/// The keeper's view that every host shares: claims are atomic per key.
#[derive(Default)]
pub struct Registry {
    pub claimed: BTreeMap<String, Vec<String>>,
    pub started: Vec<Vec<String>>,
    pub cards: Vec<Value>,
    pub status_paths: Vec<(String, String)>,
    pub review_dirs: Vec<String>,
    pub released: Vec<String>,
    /// The epoch the keeper issued for each claim, and each release as (key, epoch).
    pub epochs: BTreeMap<String, u64>,
    pub releases: Vec<(String, u64)>,
    /// Each rival check as (key, the batch it was told is this host's own).
    pub rival_batches: Vec<(String, Vec<String>)>,
}
pub struct Host {
    pub registry: Arc<Mutex<Registry>>,
    pub files: BTreeMap<String, Vec<String>>,
    pub time_left_after: Option<usize>,
    pub expire_after_first_claim: bool,
    pub park_after_claim: Option<String>,
    pub fail_start: bool,
    pub start_uncertain: bool,
    pub fail_start_after: Option<usize>,
    pub fail_release: bool,
    /// The claim of this key fails as unavailable; the rival check of this key errors.
    pub unavailable_at: Option<String>,
    pub rival_error_at: Option<String>,
    pub queued: bool,
    /// Held after the first claim until the other host has claimed as well.
    pub meet: Option<Arc<Barrier>>,
}
impl Host {
    pub fn new(registry: &Arc<Mutex<Registry>>, items: &[Value]) -> Self {
        let files = items
            .iter()
            .map(|i| {
                let note = i["note"].as_str().unwrap();
                let list: Vec<String> =
                    serde_json::from_str(note.strip_prefix("files: ").unwrap()).unwrap();
                (i["key"].as_str().unwrap().to_owned(), list)
            })
            .collect();
        Self {
            registry: registry.clone(),
            files,
            time_left_after: None,
            expire_after_first_claim: false,
            park_after_claim: None,
            fail_start: false,
            start_uncertain: false,
            fail_start_after: None,
            fail_release: false,
            unavailable_at: None,
            rival_error_at: None,
            queued: false,
            meet: None,
        }
    }
}
impl Launch for Host {
    fn time_left(&self) -> bool {
        let registry = self.registry.lock().unwrap();
        (!self.expire_after_first_claim || registry.epochs.is_empty())
            && self
                .time_left_after
                .is_none_or(|n| registry.started.len() < n)
    }

    fn parked(&mut self, claims: &BTreeMap<String, u64>) -> Result<Vec<Value>, String> {
        Ok(self
            .park_after_claim
            .as_ref()
            .filter(|key| claims.contains_key(*key))
            .map(|key| json!({"item_key":key,"owner":"fixture-owner","input_id":"decision"}))
            .into_iter()
            .collect())
    }

    fn claim(&mut self, key: &str) -> Result<u64, ClaimError> {
        let mut registry = self.registry.lock().unwrap();
        let result = if self.unavailable_at.as_deref() == Some(key) {
            Err(ClaimError::Unavailable("keeper offline".into()))
        } else if registry.claimed.contains_key(key) {
            Err(ClaimError::Refused("conflict".into()))
        } else {
            registry
                .claimed
                .insert(key.to_owned(), self.files[key].clone());
            // A distinct epoch per claim, so a release with another key's epoch is visible.
            let epoch = 100 + registry.epochs.len() as u64;
            registry.epochs.insert(key.to_owned(), epoch);
            Ok(epoch)
        };
        drop(registry);
        if let Some(barrier) = self.meet.take() {
            barrier.wait();
        }
        result
    }
    fn rival(
        &mut self,
        key: &str,
        files: &[String],
        batch: &[String],
    ) -> Result<Option<String>, String> {
        self.registry
            .lock()
            .unwrap()
            .rival_batches
            .push((key.to_owned(), batch.to_vec()));
        if self.rival_error_at.as_deref() == Some(key) {
            return Err("snapshot unreachable".into());
        }
        let registry = self.registry.lock().unwrap();
        Ok(registry
            .claimed
            .iter()
            .find(|(other, theirs)| {
                *other != key
                    && !batch.contains(other)
                    && theirs.iter().any(|a| files.iter().any(|b| a == b))
            })
            .map(|(other, _)| other.clone()))
    }
    fn start(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, String> {
        let mut registry = self.registry.lock().unwrap();
        let keys: Vec<String> = card["item_keys"].as_array().map_or_else(
            || vec![card["item_key"].as_str().unwrap().to_owned()],
            |keys| {
                keys.iter()
                    .map(|k| k.as_str().unwrap().to_owned())
                    .collect()
            },
        );
        assert_eq!(
            claims,
            &keys
                .iter()
                .map(|key| (key.clone(), registry.epochs[key]))
                .collect()
        );
        registry.cards.push(card.clone());
        if self.start_uncertain {
            return Err("admission reply missing".into());
        }
        if self.fail_start || self.fail_start_after == Some(registry.started.len()) {
            return Err("spawner denied".into());
        }
        if let Some((_, payload)) = brief
            .split_once('\n')
            .filter(|(version, _)| *version == "PLANGRAPH-BATCH-INPUT-V1")
        {
            let payload: Value = serde_json::from_str(payload).unwrap();
            registry.status_paths.push((
                card["writer_status_path"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                payload["run"]["status_file"].as_str().unwrap().into(),
            ));
        }
        registry
            .review_dirs
            .push(card["review_dir"].as_str().unwrap_or_default().into());
        registry.started.push(keys);
        Ok(json!({"run_id":"run-1","status":if self.queued {"queued"} else {"running"}}))
    }
    fn start_with_ownership(
        &mut self,
        card: &Value,
        brief: &str,
        claims: &BTreeMap<String, u64>,
    ) -> Result<Value, (String, bool)> {
        self.start(card, brief, claims)
            .map_err(|error| (error, self.start_uncertain))
    }

    fn release(&mut self, key: &str, epoch: u64) -> Result<(), String> {
        if self.fail_release {
            return Err("release denied".into());
        }
        let mut registry = self.registry.lock().unwrap();
        registry.releases.push((key.to_owned(), epoch));
        // The keeper refuses a release that does not carry the claim's own epoch.
        if registry.epochs.get(key) != Some(&epoch) {
            return Err(format!("epoch_stale: {key} {epoch}"));
        }
        registry.claimed.remove(key);
        registry.released.push(key.to_owned());
        Ok(())
    }
}
pub fn drive(ready: &Value, host: &mut Host, name: &str, batch: usize, dry: bool) -> Value {
    let checkout = pg_worker_core::git_test_support::main_checkout();
    tick(
        ready,
        &[],
        &facts(name),
        &policy(batch),
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        dry,
        host,
    )
}

pub fn claimed_files(registry: &Registry) -> Vec<(String, Vec<String>)> {
    registry
        .claimed
        .iter()
        .map(|(k, f)| (k.clone(), f.clone()))
        .collect()
}
pub fn assert_disjoint(registry: &Registry) {
    let claimed = claimed_files(registry);
    for (i, (a, af)) in claimed.iter().enumerate() {
        for (b, bf) in &claimed[i + 1..] {
            assert!(
                !af.iter().any(|x| bf.iter().any(|y| x == y)),
                "{a} and {b} overlap: {claimed:?}"
            );
        }
    }
}

/// Preserve the command test on hosts without the POSIX executable transport fixture.
#[cfg(not(unix))]
pub struct BatchKeeper {
    home: tempfile::TempDir,
    url: String,
    worker: std::thread::JoinHandle<()>,
}

#[cfg(not(unix))]
impl BatchKeeper {
    /// Serve a test-owned, read-only Keeper snapshot.
    pub fn new(requests: usize) -> Self {
        use std::io::{BufRead, BufReader, Write};
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("fixture.env"), "").unwrap();
        std::fs::write(home.path().join("token"), "fixture").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let snapshot = home.path().join("snapshot.json");
        let worker = std::thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with("GET /v1/snapshot?fmt=json "));
                while !line.trim().is_empty() {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        break;
                    }
                }
                let body = std::fs::read_to_string(&snapshot).unwrap();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Self { home, url, worker }
    }

    /// Publish the snapshot revision the next invocation will read.
    pub fn write(&self, name: &str, body: impl AsRef<[u8]>) {
        std::fs::write(self.home.path().join(name), body).unwrap();
    }

    /// Invoke the production CLI against the fixture's Keeper.
    pub fn command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .env("PLANGRAPH_ENV_FILE", self.home.path().join("fixture.env"))
            .env("PG_URL", &self.url)
            .env("PG_TOKEN_FILE", self.home.path().join("token"))
            .env("NO_PROXY", "127.0.0.1");
        command
    }

    /// Require the expected snapshot reads before dropping the fixture.
    pub fn finish(self) {
        self.worker.join().unwrap();
    }
}
