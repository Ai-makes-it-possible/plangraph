//! Replay landed cards as paired arms: a versioned deck, one durable receipt per row and arm, and
//! a paired comparison. The spawner and the keeper sit behind [`Harness`]; the card checks run in
//! the controller, and nothing here merges or pushes.
mod paired;
pub use paired::report;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub item_key: String,
    pub class: String,
    pub landed: String,
    /// Required when `landed` is a merge: the parent to rebuild from.
    pub base: Option<String>,
    pub check: String,
    #[serde(default)]
    pub holdout: bool,
    /// The digest of the held-out command the controller keeps outside the deck.
    pub heldout_sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deck {
    pub revision: String,
    /// The share of discordant pairs identical arms may show, fixed before a run.
    pub max_identical_discordance: f64,
    pub row: Vec<Row>,
}

impl Deck {
    pub fn parse(text: &str) -> Result<Deck, String> {
        let deck: Deck = toml::from_str(text).map_err(|error| format!("deck: {error}"))?;
        let ids: BTreeSet<_> = deck.row.iter().map(|row| &row.id).collect();
        if ids.len() != deck.row.len() {
            return Err("deck: a row id repeats".into());
        }
        Ok(deck)
    }
}

/// A row whose provenance holds, with the commit its arms start from.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub revision: String,
    pub row: Row,
    pub base: String,
    heldout: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arm {
    pub name: String,
    pub leg: String,
    pub prompt: String,
    pub harness_build: String,
    pub pin: String,
}

impl Arm {
    fn inputs(&self) -> [&str; 4] {
        [&self.leg, &self.prompt, &self.harness_build, &self.pin]
    }
}

pub fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// The identity of one launch: any change of the deck revision or an arm input is a new one.
pub fn launch_id(revision: &str, row: &str, arm: &Arm) -> String {
    let [leg, prompt, build, pin] = arm.inputs();
    let parts = json!([revision, row, arm.name, leg, prompt, build, pin]);
    digest(&parts.to_string())[..32].to_string()
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    pg_worker_core::git::git(repo, args).map_err(|error| error.to_string())
}

fn provenance(row: &Row, repo: &Path) -> Result<String, &'static str> {
    let line = git(repo, &["rev-list", "--parents", "-n", "1", &row.landed])
        .map_err(|_| "landed-unknown")?;
    let parents: Vec<_> = line.split_whitespace().skip(1).collect();
    let base = match (&row.base, parents.as_slice()) {
        (Some(base), _) if parents.contains(&base.as_str()) => base.clone(),
        (Some(_), _) => return Err("base-not-a-parent"),
        (None, [only]) => (*only).to_string(),
        (None, _) => return Err("ambiguous-base"),
    };
    let range = format!("{base}..{}", row.landed);
    let trailers = git(
        repo,
        &[
            "log",
            "--format=%(trailers:key=Plan-Item,valueonly)",
            &range,
        ],
    )
    .map_err(|_| "landed-unknown")?;
    if !trailers.lines().any(|key| key.trim() == row.item_key) {
        return Err("trailer-missing");
    }
    let id = row.item_key.split_once(':').ok_or("bad-item-key")?.1;
    let file = format!("HEAD:docs/specs/{id}.card.yaml");
    let card = git(repo, &["show", &file]).map_err(|_| "check-missing")?;
    let card: Value = serde_json::from_str(&card).map_err(|_| "check-missing")?;
    match card["cards"][id]["check_cmd"].as_str() {
        Some(check) if check == row.check => Ok(base),
        Some(_) => Err("check-changed"),
        None => Err("check-missing"),
    }
}

/// Validate every row before anything starts; the error names each refused row.
pub fn resolve(
    deck: &Deck,
    repo: &Path,
    heldout: &BTreeMap<String, String>,
) -> Result<Vec<Resolved>, Vec<String>> {
    let (mut rows, mut refused) = (Vec::new(), Vec::new());
    for row in &deck.row {
        let held = match (&row.heldout_sha256, heldout.get(&row.id)) {
            (None, _) => Ok(None),
            (Some(_), None) => Err("heldout-missing"),
            (Some(want), Some(command)) if digest(command) == *want => Ok(Some(command.clone())),
            (Some(_), Some(_)) => Err("heldout-changed"),
        };
        match provenance(row, repo).and_then(|base| Ok((base, held?))) {
            Ok((base, heldout)) => rows.push(Resolved {
                revision: deck.revision.clone(),
                row: row.clone(),
                base,
                heldout,
            }),
            Err(reason) => refused.push(format!("{}: {reason}", row.id)),
        }
    }
    if refused.is_empty() {
        Ok(rows)
    } else {
        Err(refused)
    }
}

/// A terminal run record that yields no attempt row.
#[derive(Debug)]
pub struct Unprojectable(pub String);

/// The existing spawner and keeper, as the controller uses them.
pub trait Harness {
    /// Whether the replay keeper has a card under this key.
    fn has_card(&mut self, key: &str) -> Result<bool, String>;
    /// The run record of an earlier launch under this identity.
    fn lookup(&mut self, launch: &str) -> Result<Option<Value>, String>;
    /// Start a seat in the request's checkout and return its run record.
    fn spawn(&mut self, request: &Value) -> Result<Value, String>;
    /// `pg-spawnd project-spawn-attempt`: `None` while the run is not terminal.
    fn project(&mut self, run: &Value) -> Result<Option<Value>, Unprojectable>;
    /// The keeper's `record_spawn_attempt`, which de-duplicates by `attempt_id`.
    fn record(&mut self, attempt: &Value) -> Result<(), String>;
}

/// What one row and arm have reached. `published` means the keeper holds the attempt.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Receipt {
    pub row: String,
    pub arm: String,
    pub launch: String,
    pub base: String,
    pub run_id: Option<String>,
    pub passed: Option<bool>,
    pub heldout_passed: Option<bool>,
    pub published: bool,
    /// Why this row and arm can never be paired.
    pub incomplete: Option<String>,
}

fn save(path: &Path, receipt: &Receipt) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(receipt).map_err(|error| error.to_string())?;
    pg_worker_core::run::record_io::atomic_write_private(path, &bytes)
        .map_err(|error| format!("receipt: {error}"))
}

/// A detached clone at `base` with no remote.
fn checkout(repo: &Path, base: &str, path: &Path) -> Result<(), String> {
    if path.join(".git").exists() {
        return Ok(());
    }
    let source = repo.to_str().ok_or("repository path is not text")?;
    let target = path.to_str().ok_or("checkout path is not text")?;
    git(
        repo,
        &[
            "clone",
            "--quiet",
            "--shared",
            "--no-checkout",
            source,
            target,
        ],
    )?;
    git(path, &["checkout", "--quiet", "--detach", base])?;
    git(path, &["remote", "remove", "origin"])?;
    Ok(())
}

fn remove(path: &Path) -> Result<(), String> {
    fs::remove_dir_all(path).map_err(|error| format!("checkout cleanup: {error}"))
}

/// The controller's card check of one command in one checkout.
pub type Check<'a> = dyn FnMut(&str, &Path) -> bool + 'a;

struct Controller<'a, 'c> {
    repo: &'a Path,
    state: &'a Path,
    harness: &'a mut dyn Harness,
    check: &'a mut Check<'c>,
}

impl Controller<'_, '_> {
    /// Carry one row and arm as far as it goes; an error leaves its receipt pending.
    fn pair(&mut self, row: &Resolved, arm: &Arm, receipt: &mut Receipt) -> Result<(), String> {
        let path = self.state.join("receipts").join(&receipt.launch);
        let work = self.state.join("checkouts").join(&receipt.launch);
        checkout(self.repo, &row.base, &work)?;
        let run = match self.harness.lookup(&receipt.launch)? {
            Some(run) => run,
            None => self.harness.spawn(&json!({
                "launch_id": receipt.launch, "item_key": row.row.item_key, "base": row.base,
                "checkout": work, "leg": arm.leg, "prompt": arm.prompt,
                "harness_build": arm.harness_build, "pin": arm.pin, "check": row.row.check,
                "land": false,
            }))?,
        };
        let attempt = match self.harness.project(&run) {
            Ok(Some(attempt)) => attempt,
            Ok(None) => return Ok(()),
            Err(Unprojectable(reason)) => {
                receipt.incomplete = Some(format!("unprojectable: {reason}"));
                return save(&path, receipt);
            }
        };
        if attempt["card_key"].as_str() != Some(row.row.item_key.as_str()) {
            receipt.incomplete = Some("card-key-mismatch".into());
            return save(&path, receipt);
        }
        let mut attempt = attempt;
        receipt.run_id = attempt["attempt_id"].as_str().map(str::to_string);
        if receipt.passed.is_none() {
            receipt.passed = Some((self.check)(&row.row.check, &work));
            receipt.heldout_passed = row
                .heldout
                .as_deref()
                .map(|command| (self.check)(command, &work));
            save(&path, receipt)?;
        }
        if attempt["exit_class"] == "ok" && !passed(receipt) {
            attempt["exit_class"] = json!("check_fail");
        }
        self.harness.record(&attempt)?;
        receipt.published = true;
        save(&path, receipt)?;
        remove(&work)
    }
}

fn passed(receipt: &Receipt) -> bool {
    receipt.passed == Some(true) && receipt.heldout_passed != Some(false)
}

/// Run every row on every arm once; a repeated call resumes from the receipts.
pub fn replay(
    rows: &[Resolved],
    arms: &[Arm],
    repo: &Path,
    state: &Path,
    harness: &mut dyn Harness,
    check: &mut Check<'_>,
) -> Result<Vec<Receipt>, String> {
    for name in ["receipts", "checkouts"] {
        fs::create_dir_all(state.join(name)).map_err(|error| format!("state: {error}"))?;
    }
    let lock = fs::File::create(state.join("lock")).map_err(|error| format!("lock: {error}"))?;
    lock.try_lock()
        .map_err(|_| "another replay controller holds this state")?;
    for row in rows {
        if !harness.has_card(&row.row.item_key)? {
            return Err(format!(
                "the replay keeper has no card {}",
                row.row.item_key
            ));
        }
    }
    let mut controller = Controller {
        repo,
        state,
        harness,
        check,
    };
    let mut receipts = Vec::new();
    for row in rows {
        for arm in arms {
            let launch = launch_id(&row.revision, &row.row.id, arm);
            let path = controller.state.join("receipts").join(&launch);
            let mut receipt = match fs::read(&path) {
                Ok(bytes) => serde_json::from_slice(&bytes)
                    .map_err(|error| format!("receipt {launch}: {error}"))?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let receipt = Receipt {
                        row: row.row.id.clone(),
                        arm: arm.name.clone(),
                        launch,
                        base: row.base.clone(),
                        ..Receipt::default()
                    };
                    save(&path, &receipt)?;
                    receipt
                }
                Err(error) => return Err(format!("receipt {launch}: {error}")),
            };
            if !receipt.published && receipt.incomplete.is_none() {
                if let Err(reason) = controller.pair(row, arm, &mut receipt) {
                    eprintln!("replay {} {}: {reason}", row.row.id, arm.name);
                }
            }
            receipts.push(receipt);
        }
    }
    Ok(receipts)
}

/// The seeded defect is the missing landed change: the rows whose check passes on the untouched base.
pub fn canary(
    rows: &[Resolved],
    repo: &Path,
    state: &Path,
    check: &mut Check<'_>,
) -> Result<Vec<String>, String> {
    let root = state.join("canary");
    fs::create_dir_all(&root).map_err(|error| format!("state: {error}"))?;
    let mut missed = Vec::new();
    for row in rows {
        let work = root.join(&row.base);
        checkout(repo, &row.base, &work)?;
        if check(&row.row.check, &work) {
            missed.push(row.row.id.clone());
        }
        remove(&work)?;
    }
    Ok(missed)
}
