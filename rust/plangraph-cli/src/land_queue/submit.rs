//! After a merge: submit the items the pull request names in full to the Keeper, with its head as
//! commit+ci evidence under the claim's epoch, so that the recorded review can bind to the round.
use super::Ctx;
use crate::{ci_watch::github::Github, feeder::Transport, pull_requests};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

/// A merged pull request as the list and its commits state it.
pub(crate) struct Merged {
    pub number: u64,
    pub head: String,
    pub messages: Vec<String>,
    pub body: String,
}

/// What the tick needs from the Keeper, under the login it holds.
pub(crate) trait Keeper {
    /// The principal the tick's login stands for.
    fn whoami(&self) -> Result<String, String>;
    fn show(&self, key: &str) -> Result<Value, String>;
    fn add_evidence(&self, key: &str, epoch: u64, head: &str) -> Result<(), String>;
    /// Submit under `epoch` from `round`; the answer is the new round.
    fn submit(&self, key: &str, epoch: u64, round: u64) -> Result<u64, String>;
}

/// The Keeper over its HTTP transport.
pub(crate) struct Http<'a>(pub &'a dyn Transport);

impl Keeper for Http<'_> {
    fn whoami(&self) -> Result<String, String> {
        let who = self.0.call("whoami?fmt=json", None)?;
        Ok(who["name"]
            .as_str()
            .ok_or("whoami names no principal")?
            .to_owned())
    }
    fn show(&self, key: &str) -> Result<Value, String> {
        self.0.call(&format!("show?fmt=json&key={key}"), None)
    }
    fn add_evidence(&self, key: &str, epoch: u64, head: &str) -> Result<(), String> {
        let body =
            json!({"key": key, "epoch": epoch, "kind": "commit+ci", "ref": {"commit": head}});
        self.0.call("add_evidence?fmt=json", Some(body)).map(|_| ())
    }
    fn submit(&self, key: &str, epoch: u64, round: u64) -> Result<u64, String> {
        let body = json!({"key": key, "epoch": epoch, "source_round": round});
        let reply = self.0.call("submit?fmt=json", Some(body))?;
        reply["round"]
            .as_u64()
            .ok_or_else(|| "submit names no round".to_owned())
    }
}

/// A Keeper that cannot be reached: used where a tick has no login.
#[cfg(test)]
pub(crate) struct Away;

#[cfg(test)]
impl Keeper for Away {
    fn whoami(&self) -> Result<String, String> {
        Err("keeper is away".into())
    }
    fn show(&self, _: &str) -> Result<Value, String> {
        Err("keeper is away".into())
    }
    fn add_evidence(&self, _: &str, _: u64, _: &str) -> Result<(), String> {
        Err("keeper is away".into())
    }
    fn submit(&self, _: &str, _: u64, _: u64) -> Result<u64, String> {
        Err("keeper is away".into())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Done {
    pr: u64,
    round: u64,
    at: i64,
}

/// The submits already made, by item, epoch and head, in `submitted.json`.
pub(crate) struct Submitted {
    path: PathBuf,
    rows: BTreeMap<String, Done>,
}

impl Submitted {
    pub(crate) fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join("submitted.json");
        let rows = match fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| "submitted.json cannot be parsed")?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(format!("submitted.json: {}", error.kind())),
        };
        Ok(Self { path, rows })
    }

    fn has(&self, name: &str) -> bool {
        self.rows.contains_key(name)
    }

    /// Record one row and publish the file before the caller goes on.
    fn set(&mut self, name: String, done: Done) -> Result<(), String> {
        let mut rows = self.rows.clone();
        rows.insert(name, done);
        let bytes = serde_json::to_vec(&rows).map_err(|error| error.to_string())?;
        crate::atomic::write(&self.path, &bytes)
            .map_err(|error| format!("submitted.json: {}", error.kind()))?;
        self.rows = rows;
        Ok(())
    }
}

/// How long after its merge a pull request is still looked at.
const WINDOW: i64 = 3 * 24 * 3600;

/// The pull requests merged into `main` within the window that no earlier tick finished with.
pub(crate) fn merged(
    gh: &mut dyn Github,
    now: i64,
    receipts: &Submitted,
) -> Result<Vec<Merged>, String> {
    let invalid = || "invalid pull request answer".to_owned();
    let listed = gh.page(
        "pulls?state=closed&sort=updated&direction=desc&per_page=30",
        None,
    )?;
    let mut out = Vec::new();
    for pull in &listed {
        let Some(at) = pull["merged_at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        else {
            continue;
        };
        if now - at.timestamp() > WINDOW || pull["base"]["ref"] != "main" {
            continue;
        }
        let number = pull["number"].as_u64().ok_or_else(invalid)?;
        let head = pull["head"]["sha"].as_str().ok_or_else(invalid)?;
        if receipts.has(&finished(number, head)) {
            continue;
        }
        let commits = gh.pages(&format!("pulls/{number}/commits?per_page=100"), None)?;
        out.push(Merged {
            number,
            head: head.to_owned(),
            messages: commits
                .iter()
                .filter_map(|commit| commit["commit"]["message"].as_str().map(str::to_owned))
                .collect(),
            body: pull["body"].as_str().unwrap_or_default().to_owned(),
        });
    }
    Ok(out)
}

/// The receipt name of a pull request head that needs no further look.
fn finished(number: u64, head: &str) -> String {
    format!("#{number}|{head}")
}

/// One tick's submits: the merged pull requests read from GitHub, then `run`.
pub(super) fn step(
    ctx: &Ctx<'_>,
    gh: &mut dyn Github,
    keeper: &dyn Keeper,
    dir: &Path,
    unread: &mut Vec<String>,
) -> Vec<Value> {
    let mut receipts = match Submitted::read(dir) {
        Ok(receipts) => receipts,
        Err(error) => {
            eprintln!("land-queue: unreadable submitted-json: {error}");
            unread.push("submitted-json".into());
            return Vec::new();
        }
    };
    match merged(gh, ctx.now, &receipts) {
        Ok(pulls) => run(keeper, &mut receipts, &pulls, ctx.act, ctx.now),
        Err(error) => {
            eprintln!(
                "land-queue: unreadable merged-pulls: {}",
                pull_requests::public(&error, ctx.home)
            );
            unread.push("merged-pulls".into());
            Vec::new()
        }
    }
}

/// Submit what the merged pull requests name in full. A row says what happened to an item: it was
/// submitted, another login holds its claim, nobody does, or the Keeper refused. An item that is
/// finished, cancelled or already in review needs nothing and has no row. The claim is never taken over.
pub(crate) fn run(
    keeper: &dyn Keeper,
    receipts: &mut Submitted,
    pulls: &[Merged],
    act: bool,
    now: i64,
) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut me: Option<Result<String, String>> = None;
    for pull in pulls {
        let keys = pull_requests::full_items(&pull.messages, &pull.body);
        let mut open = false;
        for key in keys {
            let row = |result: &str, extra: Value| {
                let mut row =
                    json!({"pr": pull.number, "head": pull.head, "key": key, "result": result});
                row.as_object_mut()
                    .unwrap()
                    .extend(extra.as_object().cloned().unwrap_or_default());
                row
            };
            let item = match keeper.show(&key) {
                Ok(item) => item,
                Err(error) => {
                    open = true;
                    rows.push(row("error", json!({"detail": format!("show: {error}")})));
                    continue;
                }
            };
            let state = item["state"].as_str().unwrap_or_default();
            if matches!(state, "done" | "cancelled" | "in_review") {
                continue;
            }
            if state != "claimed" {
                open = true;
                rows.push(row("not-claimed", json!({"state": state})));
                continue;
            }
            let who = me.get_or_insert_with(|| keeper.whoami());
            let me = match who {
                Ok(name) => name.as_str(),
                Err(error) => {
                    open = true;
                    rows.push(row("error", json!({"detail": format!("whoami: {error}")})));
                    continue;
                }
            };
            let holders = [item["claimed_by"].as_str(), item["delegate"].as_str()];
            if !holders.contains(&Some(me)) {
                open = true;
                let by = item["claimed_by"].as_str().unwrap_or_default();
                rows.push(row("claimed-by", json!({"by": by})));
                continue;
            }
            let (Some(epoch), round) =
                (item["epoch"].as_u64(), item["round"].as_u64().unwrap_or(0))
            else {
                open = true;
                rows.push(row("error", json!({"detail": "item without an epoch"})));
                continue;
            };
            let name = format!("{key}|{epoch}|{}", pull.head);
            if receipts.has(&name) {
                continue;
            }
            if !act {
                open = true;
                rows.push(row("would-submit", json!({"epoch": epoch})));
                continue;
            }
            let sent = keeper
                .add_evidence(&key, epoch, &pull.head)
                .and_then(|()| keeper.submit(&key, epoch, round));
            match sent {
                Ok(new_round) => {
                    let done = Done {
                        pr: pull.number,
                        round: new_round,
                        at: now,
                    };
                    if let Err(error) = receipts.set(name, done) {
                        open = true;
                        rows.push(row("error", json!({"detail": error})));
                    } else {
                        rows.push(row(
                            "submitted",
                            json!({"epoch": epoch, "round": new_round}),
                        ));
                    }
                }
                Err(error) => {
                    open = true;
                    rows.push(row("error", json!({"detail": error})));
                }
            }
        }
        // A head with nothing left to do is not read again.
        if !open && act {
            let done = Done {
                pr: pull.number,
                round: 0,
                at: now,
            };
            if let Err(error) = receipts.set(finished(pull.number, &pull.head), done) {
                eprintln!("land-queue: {error}");
            }
        }
    }
    rows
}
