//! A checkout with a real remote, stored GitHub answers and stored review records.
use super::super::{tick, Ctx, World};
use crate::{
    ci_watch::github::Github,
    land::main_state::{Answer, State},
};
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) const ITEM: &str = "plangraph:DEMO-ITEM";
const SLUG: &str = "fleet/plangraph";
const GATES: &str = "GATE_PATHS: tuple[str, ...] = (\n    \"deploy/*\",\n)\n";
const TESTS: &str =
    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn keeps() {}\n    #[test]\n    fn also() {}\n}\n";

/// The stored GitHub answers of one repository.
#[derive(Default, Clone)]
pub(super) struct Forge {
    pub pulls: Vec<Value>,
    pub queue: Vec<u64>,
    /// The conclusion of the required check per head; a missing head has none.
    pub checks: BTreeMap<String, String>,
    /// The read that fails.
    pub broken: Option<&'static str>,
}

impl Forge {
    fn fails(&self, read: &str) -> Result<(), String> {
        match self.broken {
            Some(broken) if broken == read => Err("GitHub is away".into()),
            _ => Ok(()),
        }
    }
}

impl Github for Forge {
    fn pages(&mut self, endpoint: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        let head = endpoint.split('/').nth(1).unwrap_or_default();
        Ok(self
            .checks
            .get(head)
            .map(|conclusion| {
                json!({"head_sha": head, "name": "ci-gate", "app": {"id": 1},
                    "status": "completed", "conclusion": conclusion})
            })
            .into_iter()
            .collect())
    }
    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        Err("not used".into())
    }
    fn log(&mut self, _: u64) -> Result<String, String> {
        Err("not used".into())
    }
    fn rerun(&mut self, _: u64) -> Result<(), String> {
        panic!("the tick never reruns a run")
    }
    fn value(&mut self, _: &str) -> Result<Value, String> {
        self.fails("required-checks")?;
        Ok(json!({"checks": [{"context": "ci-gate", "app_id": 1}]}))
    }
    fn graphql(&mut self, query: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        let queue = query.contains("mergeQueue(");
        self.fails(if queue {
            "merge-queue"
        } else {
            "pull-requests"
        })?;
        let (name, nodes) = if queue {
            let entries = self
                .queue
                .iter()
                .enumerate()
                .map(|(place, number)| {
                    json!({"position": place + 1, "pullRequest": {"number": number},
                        "headCommit": null})
                })
                .collect::<Vec<_>>();
            ("entries", entries)
        } else {
            ("pullRequests", self.pulls.clone())
        };
        let page = json!({"pageInfo": {"hasNextPage": false}, "nodes": nodes});
        Ok(if queue {
            json!({"data": {"repository": {"mergeQueue": {name: page}}}})
        } else {
            json!({"data": {"repository": {name: page}}})
        })
    }
}

/// How queue admission answers.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Admission {
    /// The head is queued.
    #[default]
    Queues,
    /// The deployment guard refuses.
    Refuses,
    /// The process ends before the mutation.
    DiesBefore,
    /// The process ends after the mutation may have left.
    DiesAfter,
    /// The first `sent` receipt cannot be written; later admissions queue.
    ReceiptFails,
}

pub(super) struct Fixture {
    root: tempfile::TempDir,
    pub forge: Forge,
    /// The tip of main GitHub names.
    pub tip: String,
    pub unknown_main: bool,
    pub keeper_away: bool,
    /// The keeper's family table cannot be asked.
    pub python_broken: bool,
    pub admission: Admission,
    /// The arguments of every admission call.
    pub calls: Vec<Vec<String>>,
    next_record: u32,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let origin = root.path().join("fleet/plangraph.git");
        fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "--bare", "-b", "main"]);
        let work = root.path().join("work");
        fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        git(
            &work,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        write(&work, "tools/ci_commit_gate.py", GATES);
        write(&work, "rust/demo/src/lib.rs", TESTS);
        write(&work, "deploy/unit.service", "[Service]\n");
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-qm", "base"]);
        git(&work, &["push", "-q", "origin", "main"]);
        let checkout = root.path().join("checkout");
        git(
            root.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                checkout.to_str().unwrap(),
            ],
        );
        fs::create_dir_all(root.path().join("home/.local/state/plangraph/runs")).unwrap();
        let tip = git(&work, &["rev-parse", "HEAD"]);
        Self {
            root,
            forge: Forge::default(),
            tip,
            unknown_main: false,
            keeper_away: false,
            python_broken: false,
            admission: Admission::Queues,
            calls: Vec::new(),
            next_record: 0,
        }
    }

    pub(super) fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    pub(super) fn checkout(&self) -> PathBuf {
        self.root.path().join("checkout")
    }

    /// A file of the tick's state folder.
    pub(super) fn state(&self, name: &str) -> PathBuf {
        super::super::state::dir(&self.home()).join(name)
    }

    /// Open pull request `number` with one commit that writes `files`, green on its head.
    pub(super) fn pull(&mut self, number: u64, files: &[(&str, &str)]) -> String {
        self.pull_with(
            number,
            files,
            &format!("change\n\nPlan-Item: {ITEM}\nWriter: claude-sonnet-5-6\n"),
        )
    }

    pub(super) fn pull_with(
        &mut self,
        number: u64,
        files: &[(&str, &str)],
        message: &str,
    ) -> String {
        let work = self.root.path().join("work");
        git(&work, &["checkout", "-qB", "topic", "main"]);
        for (path, text) in files {
            write(&work, path, text);
        }
        git(&work, &["add", "-A"]);
        let file = self.root.path().join("message");
        fs::write(&file, message).unwrap();
        git(&work, &["commit", "-qF", file.to_str().unwrap()]);
        let head = git(&work, &["rev-parse", "HEAD"]);
        let reference = format!("HEAD:refs/pull/{number}/head");
        git(&work, &["push", "-qf", "origin", &reference]);
        git(&work, &["checkout", "-q", "main"]);
        self.forge.pulls.push(json!({
            "number": number, "title": "change", "url": "", "body": "", "isDraft": false,
            "mergeable": "MERGEABLE", "reviewDecision": null, "createdAt": "", "updatedAt": "",
            "author": {"__typename": "User", "login": "writer"}, "labels": {"nodes": []},
            "baseRefName": "main", "baseRefOid": self.tip, "headRefName": "topic",
            "headRefOid": head, "headRepository": {"nameWithOwner": SLUG},
            "history": {"totalCount": 1, "nodes": []},
            "head": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": null}}]}}));
        self.forge.checks.insert(head.clone(), "success".into());
        head
    }

    /// Move main on the remote without the checkout knowing.
    pub(super) fn advance_main(&mut self) {
        let work = self.root.path().join("work");
        write(&work, "later.txt", "later\n");
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-qm", "later"]);
        git(&work, &["push", "-q", "origin", "main"]);
        self.tip = git(&work, &["rev-parse", "HEAD"]);
    }

    /// Move main to a tip without the commit gate, so its path table cannot be read.
    pub(super) fn remove_gate_table(&mut self) {
        let work = self.root.path().join("work");
        git(&work, &["rm", "-q", "tools/ci_commit_gate.py"]);
        git(&work, &["commit", "-qm", "no table"]);
        git(&work, &["push", "-q", "origin", "main"]);
        self.tip = git(&work, &["rev-parse", "HEAD"]);
    }

    /// Store one finished review run of `head`.
    pub(super) fn review(&mut self, head: &str, family: &str, answer: &str) {
        self.record(seat(head, family, answer));
    }

    pub(super) fn record(&mut self, record: Value) {
        self.next_record += 1;
        let dir = self.home().join(format!(
            ".local/state/plangraph/runs/run-{}",
            self.next_record
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }

    /// Run one tick; the record is `None` when another tick holds the lock.
    pub(super) fn run(&mut self, act: bool) -> Option<Value> {
        let (home, checkout, tip) = (self.home(), self.checkout(), self.tip.clone());
        let broken = self.python_broken;
        let python = move || match broken {
            true => std::process::Command::new("false"),
            false => crate::test_python::command(),
        };
        let receipts = self.state("queued.json");
        let ctx = Ctx {
            home: &home,
            repo: &checkout,
            slug: SLUG,
            act,
            now: 1_000,
            python: &python,
            unread: Vec::new(),
        };
        let mut forge = self.forge.clone();
        let (unknown, away, mut admission) = (self.unknown_main, self.keeper_away, self.admission);
        let calls = RefCell::new(Vec::new());
        let mut main = || Answer {
            tip: if unknown { String::new() } else { tip.clone() },
            state: if unknown {
                State::StateUnknown {
                    failing_read: "read ref".into(),
                }
            } else {
                State::Green
            },
            runs: Vec::new(),
            bound_t: 0,
            at: 0,
        };
        let mut items = || {
            if away {
                Err("keeper is away".to_owned())
            } else {
                Ok(BTreeSet::from([ITEM.to_owned()]))
            }
        };
        let mut admit = |args: &[String], hook: &mut dyn FnMut() -> Result<(), String>| {
            calls.borrow_mut().push(args.to_vec());
            let base = value(args, "--base");
            git(
                &checkout,
                &["cat-file", "-e", &format!("{base}^{{commit}}")],
            );
            match admission {
                Admission::Refuses => Err("queue admission refused:\ndeploy_overdue: x".to_owned()),
                Admission::DiesBefore => Err("gh api graphql: cut off".to_owned()),
                Admission::DiesAfter => {
                    hook()?;
                    Err("gh api graphql: cut off".to_owned())
                }
                Admission::ReceiptFails => {
                    admission = Admission::Queues;
                    // A directory in its place makes the write fail; the old file returns.
                    let kept = fs::read(&receipts).unwrap();
                    fs::remove_file(&receipts).unwrap();
                    fs::create_dir(&receipts).unwrap();
                    let answer = hook();
                    fs::remove_dir(&receipts).unwrap();
                    fs::write(&receipts, kept).unwrap();
                    answer.map(|()| vec!["QUEUED".to_owned()])
                }
                Admission::Queues => {
                    if args.iter().any(|arg| arg == "--apply") {
                        hook()?;
                    }
                    Ok(vec!["QUEUED".to_owned()])
                }
            }
        };
        let record = tick(
            &ctx,
            &mut World {
                gh: &mut forge,
                main: &mut main,
                items: &mut items,
                admit: &mut admit,
            },
        )
        .unwrap();
        self.calls.extend(calls.into_inner());
        record
    }

    /// The numbers admission was asked for, in order.
    pub(super) fn asked(&self) -> Vec<u64> {
        self.calls
            .iter()
            .map(|args| value(args, "--pr").parse().unwrap())
            .collect()
    }
}

/// The record of one finished review seat whose family the gateway witnessed.
pub(super) fn seat(head: &str, family: &str, answer: &str) -> Value {
    json!({"role": "review", "status": "completed", "exit_code": 0, "head_sha": head,
        "chosen_leg": {"family": family}, "served_family": family, "stdout_tail": answer})
}

fn value<'a>(args: &'a [String], flag: &str) -> &'a str {
    let at = args.iter().position(|arg| arg == flag).unwrap();
    &args[at + 1]
}

/// The refusals of pull request `number` in a tick's record.
pub(super) fn refusals(record: &Value, number: u64) -> Vec<String> {
    let row = record["pulls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["pr"] == number)
        .unwrap_or_else(|| panic!("no row for {number}: {record}"));
    row["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|word| word.as_str().unwrap().to_owned())
        .collect()
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_test_support::command(dir)
        .env("GIT_AUTHOR_NAME", "fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture.invalid")
        .env("GIT_COMMITTER_NAME", "fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture.invalid")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
