//! `decision record` over real Git remotes and a stand-in for GitHub.
use super::*;
use crate::wait::Outcome;
use crate::wait_ci::Run;
use pg_worker_core::git_test_support::command as git_command;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LOG: &str =
    "# Decisions log\n\n| id | project | decision | by | why |\n|---|---|---|---|---|\n| D-7170 | plangraph | old row | operator |  |\n";

#[test]
fn decision_record_refuses_a_legacy_hidden_table_before_reservation() {
    let fx = Fixture::new(&format!("~~~\n```\n~~~\n{LOG}"));
    let before = git(&fx.origin(), &["show-ref"]);
    let (code, report) = record(&fx.request("fixture"), &mut fx.host());
    assert_ne!(code, 0, "{report}");
    assert_eq!(git(&fx.origin(), &["show-ref"]), before);

    let safe = Fixture::new(&format!("~~~\nexample\n~~~\n{LOG}"));
    let (code, report) = record(&safe.request("fixture"), &mut safe.host());
    assert_eq!(code, 0, "{report}");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = git_command(dir);
    let out = command.arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A bare data repository, one clone of it for the command and one for the merges.
struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new(log: &str) -> Self {
        let fixture = Self {
            root: tempfile::tempdir().unwrap(),
        };
        let root = fixture.root.path();
        let seed = root.join("seed");
        std::fs::create_dir_all(seed.join("router/docs")).unwrap();
        git(&seed, &["init", "-q", "-b", "main"]);
        std::fs::write(seed.join("router/docs/decisions-log.md"), log).unwrap();
        identity(&seed);
        git(&seed, &["add", "-A"]);
        git(&seed, &["commit", "-qm", "seed"]);
        let origin = fixture.origin();
        git(
            root,
            &[
                "clone",
                "-q",
                "--bare",
                seed.to_str().unwrap(),
                origin.to_str().unwrap(),
            ],
        );
        for clone in [fixture.data(), root.join("merger")] {
            git(
                root,
                &[
                    "clone",
                    "-q",
                    origin.to_str().unwrap(),
                    clone.to_str().unwrap(),
                ],
            );
            identity(&clone);
        }
        fixture
    }

    fn origin(&self) -> PathBuf {
        self.root.path().join("o/router-data.git")
    }

    fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    fn request(&self, text: &str) -> Request {
        Request {
            project: "plangraph".into(),
            by: "routing-1".into(),
            text: text.into(),
            why: "because".into(),
            data_repo: self.data(),
        }
    }

    fn host(&self) -> Forge {
        Forge {
            origin: self.origin(),
            merger: self.root.path().join("merger"),
            pulls: Arc::default(),
            while_waiting: None,
            die_after: None,
            merged_during_fetch: false,
        }
    }

    fn log(&self) -> String {
        git(
            &self.origin(),
            &["show", "main:router/docs/decisions-log.md"],
        )
    }

    /// The rows on main that hold `text`.
    fn rows(&self, text: &str) -> Vec<String> {
        self.log()
            .lines()
            .filter(|line| line.contains(&format!("| {text} |")))
            .map(str::to_owned)
            .collect()
    }

    fn refs(&self, under: &str) -> String {
        git(
            &self.origin(),
            &["for-each-ref", "--format=%(refname)", under],
        )
    }
}

/// An identity in the clone's own configuration, for the commits of the command.
fn identity(dir: &Path) {
    for (key, value) in [("user.name", "t"), ("user.email", "fixture")] {
        git(dir, &["config", key, value]);
    }
}

#[derive(Default)]
struct Pulls {
    /// Head branch of each pull request by number - 1, and whether it is open.
    all: Vec<(String, bool)>,
}

/// The step after whose success the process is gone.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Reservation,
    Push,
    Merge,
}

type Meanwhile = Box<dyn FnOnce() + Send>;

/// Real Git, with GitHub's pull requests kept in memory and merged in a clone.
struct Forge {
    origin: PathBuf,
    merger: PathBuf,
    pulls: Arc<Mutex<Pulls>>,
    while_waiting: Option<Meanwhile>,
    die_after: Option<Step>,
    /// Whether somebody held the fetch lock of the data clone at a merge.
    merged_during_fetch: bool,
}

impl Forge {
    fn die(&mut self, step: Step) {
        if self.die_after == Some(step) {
            panic!("the process ends here");
        }
    }

    fn merge(&mut self, number: usize, sha: &str) -> Result<String, String> {
        let branch = self.pulls.lock().unwrap().all[number - 1].0.clone();
        let tip = git(&self.origin, &["rev-parse", &branch]);
        if tip != sha {
            return Err("head moved".into());
        }
        git(&self.merger, &["fetch", "-q", "origin"]);
        git(&self.merger, &["reset", "-q", "--hard", "origin/main"]);
        let mut command = git_command(&self.merger);
        command
            .arg("-C")
            .arg(&self.merger)
            .args(["merge", "-q", "--no-ff", sha, "-m", "merge"]);
        if !command.output().unwrap().status.success() {
            git(&self.merger, &["merge", "--abort"]);
            return Err("Pull Request is not mergeable".into());
        }
        git(&self.merger, &["push", "-q", "origin", "HEAD:main"]);
        self.pulls.lock().unwrap().all[number - 1].1 = false;
        let lock = self.origin.parent().unwrap().parent().unwrap();
        let lock = lock.join("data/.git/decision-fetch");
        self.merged_during_fetch |= !crate::atomic::lock_available(&lock).unwrap();
        self.die(Step::Merge);
        Ok(r#"{"merged":true}"#.into())
    }
}

impl Host for Forge {
    fn run(&mut self, mut command: Command) -> Result<String, String> {
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        if command.get_program() == "git" {
            let out = command.output().map_err(|error| error.to_string())?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into_owned());
            }
            if args.iter().any(|arg| arg == "push") {
                if args.iter().any(|arg| arg.contains("refs/decision-ids/")) {
                    self.die(Step::Reservation);
                } else {
                    self.die(Step::Push);
                }
            }
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let value = |key: &str| {
            args.iter()
                .find_map(|arg| arg.strip_prefix(key))
                .unwrap_or_default()
                .to_owned()
        };
        let mut pulls = self.pulls.lock().unwrap();
        if let Some(query) = args.iter().find(|arg| arg.contains("pulls?state=open")) {
            let branch = query.rsplit(':').next().unwrap_or_default();
            let open = pulls
                .all
                .iter()
                .position(|(head, open)| *open && head == branch);
            return Ok(open.map_or("[]".into(), |at| format!(r#"[{{"number":{}}}]"#, at + 1)));
        }
        if args.iter().any(|arg| arg == "POST") {
            pulls.all.push((value("head="), true));
            return Ok(format!(r#"{{"number":{}}}"#, pulls.all.len()));
        }
        let number: usize = args
            .iter()
            .filter_map(|arg| arg.split("/pulls/").nth(1))
            .filter_map(|rest| rest.split('/').next()?.parse().ok())
            .next()
            .ok_or_else(|| format!("unexpected call {args:?}"))?;
        if args.iter().any(|arg| arg == "PATCH") {
            pulls.all[number - 1].1 = false;
            return Ok("{}".into());
        }
        drop(pulls);
        self.merge(number, &value("sha="))
    }

    fn tests_run(&mut self, _: &str, _: &str, _: &str) -> Result<Option<Run>, String> {
        Err("not read".into())
    }

    fn wait_pr(&mut self, _: &str, _: u64, _: &str, _: Duration) -> Outcome {
        if let Some(meanwhile) = self.while_waiting.take() {
            meanwhile();
        }
        Outcome::Green {
            detail: "green".into(),
        }
    }

    fn time(&self) -> String {
        "12:00".into()
    }
}

/// The id of a row of the log.
fn id(row: &str) -> &str {
    row.split('|').nth(1).unwrap().trim()
}

#[test]
fn two_calls_at_once_get_two_ids_and_both_rows_land() {
    let fixture = Fixture::new(LOG);
    let mut first = fixture.host();
    let mut second = fixture.host();
    second.pulls = first.pulls.clone();
    let other = fixture.request("second");
    let answer = Arc::new(Mutex::new(None));
    let kept = answer.clone();
    first.while_waiting = Some(Box::new(move || {
        *kept.lock().unwrap() = Some(record(&other, &mut second));
    }));
    let (code, line) = record(&fixture.request("first"), &mut first);
    let (other_code, other_line) = answer.lock().unwrap().take().unwrap();
    assert_eq!((code, other_code), (0, 0), "{line} / {other_line}");
    assert!(line.starts_with("D-7171 on main "), "{line}");
    assert!(other_line.starts_with("D-7172 on main "), "{other_line}");
    assert_eq!(id(&fixture.rows("first")[0]), "D-7171");
    assert_eq!(id(&fixture.rows("second")[0]), "D-7172");
    assert_eq!(fixture.rows("old row").len(), 1);
}

/// A closed fence hides a row from authority checks without releasing its ID.
#[test]
fn decision_record_allocates_above_the_highest_quoted_id() {
    let fixture = Fixture::new(&format!("{LOG}\n~~~\n| D-9000 | demo | example |\n~~~\n"));
    let mut host = fixture.host();
    let (code, line) = record(&fixture.request("new decision"), &mut host);
    assert_eq!(code, 0, "{line}");
    assert!(line.starts_with("D-9001 on main "), "{line}");
    assert_eq!(
        fixture.refs("refs/decision-ids"),
        "refs/decision-ids/D-9001"
    );
}

/// The record command checks that its row would be visible before reserving an ID.
#[test]
fn a_refused_row_is_not_published() {
    for (log, diagnostic) in [
        (
            "# Decisions log\n\n```\n| id | a |\n|---|---|\n```\n",
            "readers",
        ),
        (
            "# Decisions log\n\n~~~\n```\n| id | a |\n|---|---|\n",
            "unclosed code fence in decision log at line 3",
        ),
    ] {
        let fixture = Fixture::new(log);
        let mut host = fixture.host();
        let (code, line) = record(&fixture.request("first"), &mut host);
        assert_eq!(code, 1, "{line}");
        assert!(line.contains(diagnostic), "{line}");
        assert_eq!(fixture.refs("refs/decision-ids"), "");
        assert_eq!(fixture.refs("refs/heads"), "refs/heads/main");
        assert!(host.pulls.lock().unwrap().all.is_empty());
    }
}

/// A broken source prevents reservation even when the new row would be outside the fence.
#[test]
fn decision_record_refuses_unclosed_fences_without_writing() {
    for (opening, log) in crate::decision_ledger::open_fence_positions("| D-10 | demo | prior |") {
        let fixture = Fixture::new(&log);
        let mut host = fixture.host();
        let (code, line) = record(&fixture.request("first"), &mut host);
        assert_eq!(code, 1, "{line}");
        assert!(
            line.contains(&format!(
                "unclosed code fence in decision log at line {opening}"
            )),
            "{line}"
        );
        assert_eq!(fixture.refs("refs/decision-ids"), "");
        assert_eq!(fixture.refs("refs/heads"), "refs/heads/main");
        assert!(host.pulls.lock().unwrap().all.is_empty());
    }
}

#[test]
fn a_restart_in_the_middle_ends_with_one_row() {
    for step in [Step::Reservation, Step::Push, Step::Merge] {
        let fixture = Fixture::new(LOG);
        let mut host = fixture.host();
        host.die_after = Some(step);
        let request = fixture.request("first");
        let ended =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(&request, &mut host)));
        assert!(ended.is_err());
        host.die_after = None;
        let (code, line) = record(&request, &mut host);
        assert_eq!(code, 0, "{line}");
        assert!(line.starts_with("D-7171 on main "), "{line}");
        assert_eq!(fixture.rows("first").len(), 1);
        assert_eq!(
            fixture.refs("refs/decision-ids"),
            "refs/decision-ids/D-7171"
        );
    }
}

#[test]
fn a_pipe_or_line_break_is_refused() {
    let fixture = Fixture::new(LOG);
    let mut host = fixture.host();
    for field in 0..4 {
        for bad in ["a|b", "a\nb", "a\rb", "a\u{2028}b"] {
            let mut request = fixture.request("first");
            *[
                &mut request.project,
                &mut request.by,
                &mut request.text,
                &mut request.why,
            ][field] = bad.into();
            let (code, line) = record(&request, &mut host);
            assert_eq!(code, 2, "{field} {bad:?}: {line}");
        }
    }
    assert_eq!(fixture.refs("refs/decision-ids"), "");
    assert_eq!(fixture.refs("refs/heads"), "refs/heads/main");
    assert!(host.pulls.lock().unwrap().all.is_empty());
}

#[test]
fn two_identical_calls_at_once_end_with_one_row() {
    let fixture = Fixture::new(LOG);
    let mut first = fixture.host();
    let mut second = fixture.host();
    second.pulls = first.pulls.clone();
    let request = fixture.request("first");
    let other = request.clone();
    let running = Arc::new(Mutex::new(None));
    let kept = running.clone();
    first.while_waiting = Some(Box::new(move || {
        *kept.lock().unwrap() = Some(std::thread::spawn(move || record(&other, &mut second)));
        std::thread::sleep(Duration::from_millis(500));
    }));
    let one = record(&request, &mut first);
    let two = running.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!(one.0, 0, "{}", one.1);
    assert_eq!(one, two);
    assert_eq!(fixture.rows("first").len(), 1);
    assert_eq!(
        fixture.refs("refs/decision-ids"),
        "refs/decision-ids/D-7171"
    );
    assert_eq!(first.pulls.lock().unwrap().all.len(), 1);
}

#[test]
fn space_around_a_value_is_the_same_call() {
    let fixture = Fixture::new(LOG);
    let mut host = fixture.host();
    let one = record(&fixture.request("first"), &mut host);
    let mut padded = fixture.request("  first ");
    padded.by = " routing-1 ".into();
    padded.why = "  because ".into();
    let two = record(&padded, &mut host);
    assert_eq!(one, two);
    assert_eq!(
        fixture.refs("refs/decision-ids"),
        "refs/decision-ids/D-7171"
    );
}

/// The check before the merge reads main under the same lock as every other read of it.
#[test]
fn the_merge_waits_for_another_fetch_of_the_clone() {
    let fixture = Fixture::new(LOG);
    let mut host = fixture.host();
    let lock = fixture.data().join(".git/decision-fetch");
    let other = Arc::new(Mutex::new(None));
    let kept = other.clone();
    host.while_waiting = Some(Box::new(move || {
        let held = crate::atomic::lock(&lock).unwrap();
        *kept.lock().unwrap() = Some(std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            drop(held);
        }));
    }));
    let (code, line) = record(&fixture.request("first"), &mut host);
    other.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!(code, 0, "{line}");
    assert!(!host.merged_during_fetch);
}

#[test]
fn an_empty_data_repository_is_no_directory() {
    let flags = [
        "--project",
        "p",
        "--by",
        "b",
        "--text",
        "t",
        "--data-repo",
        "",
    ]
    .map(str::to_owned);
    // Never `run`: Git reads an empty directory as the one it stands in.
    assert!(parse(&flags, None).is_err());
    assert!(parse(&flags, Some("data".into())).is_err());
}

#[test]
fn a_second_clone_reads_the_reservations_it_does_not_have() {
    let fixture = Fixture::new(LOG);
    let second = fixture.root.path().join("data2");
    git(
        fixture.root.path(),
        &[
            "clone",
            "-q",
            fixture.origin().to_str().unwrap(),
            second.to_str().unwrap(),
        ],
    );
    identity(&second);
    let mut host = fixture.host();
    host.die_after = Some(Step::Reservation);
    let request = fixture.request("first");
    let ended =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(&request, &mut host)));
    assert!(ended.is_err());
    host.die_after = None;
    let mut other = fixture.request("other");
    other.data_repo = second.clone();
    let (code, line) = record(&other, &mut host);
    assert_eq!(code, 0, "{line}");
    assert!(line.starts_with("D-7172 on main "), "{line}");
    let mut again = request.clone();
    again.data_repo = second;
    let (code, line) = record(&again, &mut host);
    assert_eq!(code, 0, "{line}");
    assert!(line.starts_with("D-7171 on main "), "{line}");
}

#[test]
fn a_later_call_names_the_commit_that_landed_the_row() {
    let fixture = Fixture::new(LOG);
    let mut host = fixture.host();
    let request = fixture.request("first");
    let one = record(&request, &mut host);
    let merger = fixture.root.path().join("merger");
    git(&merger, &["pull", "-q", "origin", "main"]);
    std::fs::write(merger.join("later.txt"), "later\n").unwrap();
    git(&merger, &["add", "-A"]);
    git(&merger, &["commit", "-qm", "later"]);
    git(&merger, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(record(&request, &mut host), one);
}

#[test]
fn a_reserved_id_without_a_successor_is_an_error() {
    let fixture = Fixture::new(LOG);
    git(
        &fixture.origin(),
        &[
            "update-ref",
            &format!("refs/decision-ids/D-{}", u64::MAX),
            "main",
        ],
    );
    let (code, line) = record(&fixture.request("first"), &mut fixture.host());
    assert_eq!(code, 1, "{line}");
}
