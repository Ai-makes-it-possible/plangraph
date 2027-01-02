//! A checkout with a real remote, stored GitHub answers and stored review records.
use super::super::{tick, Ctx, World};
#[path = "forge.rs"]
pub(in crate::land_queue) mod forge;
use crate::land::main_state::{Answer, State};
use forge::Forge;
use pg_worker_core::git_test_support;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

pub(in crate::land_queue) const ITEM: &str = "plangraph:DEMO-ITEM";
pub(in crate::land_queue) const SLUG: &str = "fleet/plangraph";
const GATES: &str = "GATE_PATHS: tuple[str, ...] = (\n    \"deploy/*\",\n)\n";
const TESTS: &str =
    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn keeps() {}\n    #[test]\n    fn also() {}\n}\n";

/// How queue admission answers.
#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::land_queue) enum Admission {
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
    /// GitHub refuses the mutation for its request limit after the receipt was written.
    Limited,
}

pub(in crate::land_queue) struct Fixture {
    root: tempfile::TempDir,
    pub forge: Forge,
    /// The tip of main GitHub names.
    pub tip: String,
    pub unknown_main: bool,
    pub keeper_away: bool,
    /// The keeper's family table cannot be asked.
    pub python_broken: bool,
    pub admission: Admission,
    pub before_admit: Option<Box<dyn FnOnce()>>,
    /// The arguments of every admission call.
    pub calls: Vec<Vec<String>>,
    /// The time of the next tick.
    pub now: i64,
    /// When the Keeper says the item was created; `None` when it says nothing.
    pub item_created: Option<i64>,
    /// How often a tick started the interpreter.
    pub python_calls: Arc<AtomicUsize>,
    next_record: u32,
}

impl Fixture {
    pub(in crate::land_queue) fn new() -> Self {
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
            before_admit: None,
            calls: Vec::new(),
            now: 1_000,
            item_created: Some(0),
            python_calls: Arc::default(),
            next_record: 0,
        }
    }

    pub(in crate::land_queue) fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    pub(in crate::land_queue) fn checkout(&self) -> PathBuf {
        self.root.path().join("checkout")
    }

    /// A file of the tick's state folder.
    pub(in crate::land_queue) fn state(&self, name: &str) -> PathBuf {
        super::super::state::dir(&self.home()).join(name)
    }

    /// Open pull request `number` with one commit that writes `files`, green on its head.
    pub(in crate::land_queue) fn pull(&mut self, number: u64, files: &[(&str, &str)]) -> String {
        self.pull_with(
            number,
            files,
            &format!("change\n\nPlan-Item: {ITEM}\nWriter: claude-sonnet-5-6\n"),
        )
    }

    pub(in crate::land_queue) fn pull_with(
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
        self.open(&work, number, &head);
        head
    }

    /// Publish the checked-out head as pull request `number`, green.
    fn open(&mut self, work: &Path, number: u64, head: &str) {
        let reference = format!("HEAD:refs/pull/{number}/head");
        git(work, &["push", "-qf", "origin", &reference]);
        git(work, &["checkout", "-q", "main"]);
        self.forge.pulls.push(json!({
            "number": number, "title": "change", "url": "", "body": "", "isDraft": false,
            "mergeable": "MERGEABLE", "reviewDecision": null, "createdAt": "", "updatedAt": "",
            "author": {"__typename": "User", "login": "writer"}, "labels": {"nodes": []},
            "baseRefName": "main", "baseRefOid": self.tip, "headRefName": "topic",
            "headRefOid": head, "headRepository": {"nameWithOwner": SLUG},
            "history": {"totalCount": 1, "nodes": []},
            "head": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": null}}]}}));
        self.forge.checks.insert(head.to_owned(), "success".into());
    }

    /// The head of one part of a joined pull request: one commit on main that writes `files`.
    pub(in crate::land_queue) fn part(&mut self, branch: &str, files: &[(&str, &str)]) -> String {
        let work = self.root.path().join("work");
        git(&work, &["checkout", "-qB", branch, "main"]);
        for (path, text) in files {
            write(&work, path, text);
        }
        git(&work, &["add", "-A"]);
        let message = format!("{branch}\n\nPlan-Item: {ITEM}\nWriter: claude-sonnet-5-6");
        git(&work, &["commit", "-qm", &message]);
        let head = git(&work, &["rev-parse", "HEAD"]);
        git(&work, &["checkout", "-q", "main"]);
        head
    }

    /// Open pull request `number` that merges `parts` one after the other onto main. `extra`
    /// writes files of its own into the last merge (`amend`) or in a commit on top.
    pub(in crate::land_queue) fn joined(
        &mut self,
        number: u64,
        parts: &[&str],
        extra: Option<(&str, bool)>,
    ) -> String {
        let work = self.root.path().join("work");
        git(&work, &["checkout", "-qB", "join", "main"]);
        for part in parts {
            git(
                &work,
                &["merge", "-q", "--no-ff", "-m", "Join a part", part],
            );
        }
        if let Some((path, amend)) = extra {
            write(&work, path, "own\n");
            git(&work, &["add", "-A"]);
            let how: &[&str] = if amend {
                &["commit", "-q", "--amend", "--no-edit"]
            } else {
                &["commit", "-qm", "own work"]
            };
            git(&work, how);
        }
        let head = git(&work, &["rev-parse", "HEAD"]);
        self.open(&work, number, &head);
        head
    }

    /// Move main on the remote without the checkout knowing.
    pub(in crate::land_queue) fn advance_main(&mut self) {
        let work = self.root.path().join("work");
        write(&work, "later.txt", "later\n");
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-qm", "later"]);
        git(&work, &["push", "-q", "origin", "main"]);
        self.tip = git(&work, &["rev-parse", "HEAD"]);
    }

    /// Move main to a tip without the commit gate, so its path table cannot be read.
    pub(in crate::land_queue) fn remove_gate_table(&mut self) {
        let work = self.root.path().join("work");
        git(&work, &["rm", "-q", "tools/ci_commit_gate.py"]);
        git(&work, &["commit", "-qm", "no table"]);
        git(&work, &["push", "-q", "origin", "main"]);
        self.tip = git(&work, &["rev-parse", "HEAD"]);
    }

    /// Store one finished review run of `head`.
    pub(in crate::land_queue) fn review(&mut self, head: &str, family: &str, answer: &str) {
        self.record(seat(head, family, answer));
    }

    pub(in crate::land_queue) fn record(&mut self, record: Value) {
        self.next_record += 1;
        let dir = self.home().join(format!(
            ".local/state/plangraph/runs/run-{}",
            self.next_record
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }

    /// Run one tick; the record is `None` when another tick holds the lock.
    pub(in crate::land_queue) fn run(&mut self, act: bool) -> Option<Value> {
        let (home, checkout, tip) = (self.home(), self.checkout(), self.tip.clone());
        let broken = self.python_broken;
        let count = self.python_calls.clone();
        let python = move || {
            count.fetch_add(1, Ordering::SeqCst);
            match broken {
                true => std::process::Command::new("false"),
                false => crate::test_python::command(),
            }
        };
        let receipts = self.state("queued.json");
        let ctx = Ctx {
            home: &home,
            repo: &checkout,
            slug: SLUG,
            act,
            now: self.now,
            python: &python,
            unread: Vec::new(),
        };
        let mut forge = self.forge.clone();
        let (unknown, away, mut admission) = (self.unknown_main, self.keeper_away, self.admission);
        let mut before_admit = self.before_admit.take();
        let calls = RefCell::new(Vec::new());
        let created = self.item_created;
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
                Ok(BTreeMap::from([(ITEM.to_owned(), created)]))
            }
        };
        let mut admit = |args: &[String], hook: &mut dyn FnMut() -> Result<(), String>| {
            calls.borrow_mut().push(args.to_vec());
            let base = value(args, "--base");
            git(
                &checkout,
                &["cat-file", "-e", &format!("{base}^{{commit}}")],
            );
            if let Some(change) = before_admit.take() {
                change();
            }
            match admission {
                Admission::Refuses => Err("queue admission refused:\ndeploy_overdue: x".to_owned()),
                Admission::DiesBefore => Err("gh api graphql: cut off".to_owned()),
                Admission::DiesAfter => {
                    hook()?;
                    Err("gh api graphql: cut off".to_owned())
                }
                Admission::Limited => {
                    hook()?;
                    Err(format!(
                        "{}GitHub request limit used up",
                        crate::land::queue_admit::NOT_SENT
                    ))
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
                wait: &|_| {},
            },
        )
        .unwrap();
        self.calls.extend(calls.into_inner());
        record
    }

    /// The numbers admission was asked for, in order.
    pub(in crate::land_queue) fn asked(&self) -> Vec<u64> {
        self.calls
            .iter()
            .map(|args| value(args, "--pr").parse().unwrap())
            .collect()
    }
}

/// The record of one finished review seat whose family the gateway witnessed.
pub(in crate::land_queue) fn seat(head: &str, family: &str, answer: &str) -> Value {
    json!({"role": "review", "status": "completed", "exit_code": 0, "head_sha": head,
        "chosen_leg": {"family": family}, "served_family": family, "stdout_tail": answer})
}

fn value<'a>(args: &'a [String], flag: &str) -> &'a str {
    let at = args.iter().position(|arg| arg == flag).unwrap();
    &args[at + 1]
}

/// The refusals of pull request `number` in a tick's record.
pub(in crate::land_queue) fn refusals(record: &Value, number: u64) -> Vec<String> {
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
