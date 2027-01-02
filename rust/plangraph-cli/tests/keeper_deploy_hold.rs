//! A decision hold is verified for one exact pair only, and it has no effect on merge-to-done.
use chrono::NaiveDate;
use pg_worker_core::hosts::HostRegistry;
use plangraph_cli::keeper_policy::deploy_hold::{lookup, Disposition, Snapshot, VerifiedHold};
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const UNIT: &str = "plangraph-review-probe.service";
const KEEPER: &str = "fixture-keeper";
const BUILD: &str = "fixture-build";

fn git(repo: &Path, args: &[&str]) {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn host(id: &str, alias: &str, roles: &str) -> Value {
    json!({
        "id": id, "aliases": [alias], "transport": "local", "os": "linux",
        "state_dir": "/fixture/state", "env": {"PG_HOST_ROLES": roles},
        "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1},
        "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
        "repos": {"plangraph": {"root": "/fixture/repo", "worktrees_root": "/fixture/lanes",
            "remote": "origin", "import_roots": [], "cache_env": {}}}
    })
}

/// One decision row whose decision cell is `cell`.
fn row(id: u32, cell: &str) -> String {
    format!("| D-{id} | plangraph | {cell} | operator | why |\n")
}

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    /// A release repository, a registry and a decisions checkout cloned from its origin.
    fn new(rows: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let fixture = Self { root };
        let registry = json!({"version": 1, "self": KEEPER, "hosts": [
            host(KEEPER, "keeper-alias", "keeper"), host(BUILD, "build-alias", "worker")]});
        std::fs::write(fixture.path("hosts.json"), registry.to_string()).unwrap();
        let author = fixture.path("author");
        std::fs::create_dir_all(&author).unwrap();
        git(&author, &["init", "-q", "-b", "main"]);
        fixture.decide_without_fetch(rows);
        git(
            fixture.root.path(),
            &["clone", "-q", "--bare", "author", "origin.git"],
        );
        git(
            fixture.root.path(),
            &["clone", "-q", "origin.git", "decisions"],
        );
        let state = fixture.path(".local/share/plangraph");
        std::fs::create_dir_all(&state).unwrap();
        let config = json!({"decisions_file": fixture.path("decisions/DECISIONS.md")});
        std::fs::write(state.join("keeper.json"), config.to_string()).unwrap();
        fixture
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    /// Commit `rows` as the decisions file of the author checkout.
    fn decide_without_fetch(&self, rows: &str) {
        let author = self.path("author");
        std::fs::write(author.join("DECISIONS.md"), book(rows)).unwrap();
        git(&author, &["add", "-A"]);
        git(
            &author,
            &["commit", "-q", "--allow-empty", "-m", "decisions"],
        );
    }

    /// The pairs one unit still misses, as the merge-close gate asks for them.
    fn missing(&self) -> Vec<String> {
        let request = json!({
            "targets": [UNIT], "named": [], "release": [], "parts": {}, "rows": [],
            "landings": ["landed"], "coverage": {}, "changes": [],
            "repo": null, "head": null, "own_repo": true,
        });
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["keeper-policy", "deploy-pending"])
            .env("HOME", self.root.path())
            .env("PG_LANDING_HOSTS", self.path("hosts.json"))
            .env_remove("PG_HOST_ROLES")
            .env_remove("PG_CONFIG")
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn a_decision_hold_does_not_clear_the_merge_close_gate() {
    let held =
        format!("Deploy-Hold: host={KEEPER} unit={UNIT}; Deploy-Hold: host={BUILD} unit={UNIT}");
    let fixture = Fixture::new(&row(7010, &held));
    assert_eq!(
        fixture.missing(),
        [BUILD, KEEPER].map(|host| format!("{host}:{UNIT}"))
    );
}

fn registry() -> HostRegistry {
    let hosts = [
        host(KEEPER, "keeper-alias", "keeper"),
        host(BUILD, "build-alias", "worker"),
    ];
    HostRegistry::from_json_str(&json!({"version": 1, "self": KEEPER, "hosts": hosts}).to_string())
        .unwrap()
}

fn book(rows: &str) -> String {
    format!("| id | project | decision | by | why |\n|---|---|---|---|---|\n{rows}")
}

fn read(rows: &str, host: &str, unit: &str) -> Disposition {
    read_text(&book(rows), host, unit)
}

fn read_text(text: &str, host: &str, unit: &str) -> Disposition {
    let snapshot = Snapshot {
        revision: "pinned".into(),
        text: text.into(),
    };
    let today = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
    lookup(Some(&snapshot), &registry(), host, unit, today)
}

#[test]
fn decision_hold_binds_exact_pair_and_never_proves_live() {
    let field = format!("Deploy-Hold: host=Keeper-Alias unit={UNIT} until=2026-12-23.");
    let active = row(10, &field);
    assert_eq!(
        read(&active, KEEPER, UNIT),
        Disposition::Held(VerifiedHold {
            host: KEEPER.into(),
            unit: UNIT.into(),
            decision: "D-10".into(),
            revision: "pinned".into(),
            until: NaiveDate::from_ymd_opt(2026, 12, 23),
        })
    );
    assert_eq!(read(&active, BUILD, UNIT), Disposition::NotHeld);
    assert_eq!(
        read(&active, KEEPER, "pg-feeder.service"),
        Disposition::NotHeld
    );
    assert_eq!(read("", KEEPER, UNIT), Disposition::NotHeld);
    let held = |rows: &str| matches!(read(rows, KEEPER, UNIT), Disposition::Held(_));
    for later in [
        "supersedes D-10",
        "Withdraws D-4 and D-10.",
        "replaces D-10",
        "corrects D-4, D-010",
        "supersedes D-10.",
    ] {
        assert!(!held(&(active.clone() + &row(11, later))), "{later}");
    }
    assert!(!held(&row(10, &format!("WITHDRAWN by D-12. {field}"))));
    // Only a later number retires, and a later number that only cites the hold leaves it.
    assert!(held(&(active.clone() + &row(9, "supersedes D-10"))));
    assert!(held(&(active.clone() + &row(11, "D-10 stays as planned"))));
    // A longer token is another name, not this decision.
    assert!(held(&(active.clone() + &row(11, "supersedes D-10A"))));
    assert!(!held(
        &(active.clone() + &row(10, "another row of this number"))
    ));
    assert!(!held(&format!("```\n{active}```\n")));
    for cell in [
        format!("Hold {UNIT} off on {KEEPER}."),
        format!("Write it as `Deploy-Hold: host={KEEPER} unit={UNIT}`."),
        format!("Write it as ``Deploy-Hold: host={KEEPER} unit={UNIT};``."),
        format!("Write it as ``a ` b Deploy-Hold: host={KEEPER} unit={UNIT};``."),
        format!("An open span `Deploy-Hold: host={KEEPER} unit={UNIT};"),
        format!("The form is \"Deploy-Hold: host={KEEPER} unit={UNIT}\""),
        format!("A `\"` mark, then \"Deploy-Hold: host={KEEPER} unit={UNIT};\" as the form."),
        format!("A `'` mark, then 'Deploy-Hold: host={KEEPER} unit={UNIT};' as the form."),
        // Escaped backticks are plain text, so they open no code span.
        format!("\\`\"\\` Deploy-Hold: host={KEEPER} unit={UNIT};\" is the form."),
        format!("A \\` mark, then `Deploy-Hold: host={KEEPER} unit={UNIT};`."),
        format!("X-Deploy-Hold: host={KEEPER} unit={UNIT}"),
        format!("Deploy-Hold: host={KEEPER} unit={UNIT} until 2026-01-01"),
        format!("Deploy-Hold: host={KEEPER} unit={UNIT} until=soon"),
        format!("Deploy-Hold: host={KEEPER} unit={UNIT} until=2026-12-22"),
        format!("Deploy-Hold: host={KEEPER} unit={UNIT} expires=2027-01-01"),
        format!("Deploy-Hold: unit={UNIT}"),
        format!("Deploy-Hold: host=unknown unit={UNIT}"),
    ] {
        assert!(!held(&row(10, &cell)), "{cell}");
    }
    assert!(held(&row(
        10,
        &format!("The keeper's timer: Deploy-Hold: host={KEEPER} unit={UNIT} Waives: a:b")
    )));
    assert!(held(&row(
        10,
        &format!("Keep `unit` off. Deploy-Hold: host={KEEPER} unit={UNIT}")
    )));
    // Inside a code span a backslash is code, so the next backtick still closes it.
    assert!(held(&row(
        10,
        &format!("Keep `C:\\` off. Deploy-Hold: host={KEEPER} unit={UNIT}")
    )));
    // A row counts only under a decision table header with the same number of columns.
    let text = |text: String| matches!(read_text(&text, KEEPER, UNIT), Disposition::Held(_));
    assert!(!text(active.clone()));
    assert!(!text(format!("| id | name |\n|---|---|\n{active}")));
    assert!(!text(book(&format!(
        "| D-10 | plangraph | {field} | operator |\n"
    ))));
    assert!(!text(book(&format!(
        "| D-10 | plangraph | {field} | operator | why | extra |\n"
    ))));
    assert!(!text(
        "| id | project | decision | decision | why |\n".to_owned() + &active
    ));
    // The header ends with its table: a later table of the same width inherits nothing.
    let other = "| id | name | example | by | why |\n|---|---|---|---|---|\n";
    for gap in ["\n", "Prose.\n", "```\n```\n"] {
        assert!(
            !text(book(&format!("{gap}{other}{active}"))),
            "{gap:?} then another table"
        );
        assert!(!text(book(&format!("{gap}{active}"))), "{gap:?} then a row");
    }
    // A field outside the decision cell carries no authority.
    assert!(!held(&format!(
        "| D-10 | plangraph | off | operator | {field} |\n"
    )));
}

/// An unreadable source keeps deployment held at every fence position.
#[test]
fn decision_hold_fails_closed_on_unclosed_fences() {
    let hold = row(10, &format!("Deploy-Hold: host={KEEPER} unit={UNIT}"));
    for fence in ["~~~\n", "~~~\n```\n", "````\n```\n", "```\n``` text\n"] {
        for (line, log) in [
            (1, format!("{fence}{}", book(&hold))),
            (3, book(&format!("{fence}{hold}"))),
            (4, format!("{}{fence}", book(&hold))),
        ] {
            assert_source_held(&log, line);
        }
    }
    assert_eq!(
        read_text(&format!("~~~\n{}~~~\n", book(&hold)), KEEPER, UNIT),
        Disposition::NotHeld
    );
}

#[test]
fn decision_hold_preserves_a_legacy_only_hold_and_disputed_retirement() {
    let hold = row(10, &format!("Deploy-Hold: host={KEEPER} unit={UNIT}"));
    for log in [
        format!("~~~\n```\n{}~~~\n", book(&hold)),
        format!(
            "{}~~~\n```\n{}~~~\n",
            book(&hold),
            row(11, "Withdraws D-10")
        ),
    ] {
        assert!(matches!(
            read_text(&log, KEEPER, UNIT),
            Disposition::Held(VerifiedHold { decision, .. }) if decision == "D-10"
        ));
    }
}

/// A duplicate, retirement or later closed example cannot lift an unreadable hold.
#[test]
fn decision_hold_rejects_fenced_duplicate_retirement_and_later_fence() {
    let hold = book(&row(10, &format!("Deploy-Hold: host={KEEPER} unit={UNIT}")));
    for example in [
        "| D-10 | x |\n",
        "| D-11 | x | Supersedes D-10 |\n",
        "```\n| D-11 | x | Supersedes D-10 |\n```\n",
    ] {
        assert_source_held(&format!("{hold}~~~\n{example}"), 4);
        assert!(matches!(
            read_text(&format!("{hold}~~~\n{example}~~~\n"), KEEPER, UNIT),
            Disposition::Held(_)
        ));
    }
}

/// Check the broken-source reason without treating a row as verified.
fn assert_source_held(log: &str, line: usize) {
    assert_eq!(
        read_text(log, KEEPER, UNIT),
        Disposition::HeldUnreadable(format!(
            "unclosed code fence in decision log at line {line}"
        )),
        "{log}"
    );
}

#[test]
fn decision_hold_and_local_owner_hold_have_distinct_readback() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
    assert_eq!(
        lookup(None, &registry(), KEEPER, UNIT, today),
        Disposition::Unavailable
    );
    let retired = "pg-land-train-tick.service";
    let rows = row(10, &format!("Deploy-Hold: host={KEEPER} unit={retired}"));
    assert_eq!(read(&rows, KEEPER, retired), Disposition::NotHeld);
    // The feeder's local owner hold is host state and supplies no decision authority.
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("feeder.off"), "").unwrap();
    assert!(pg_worker_core::host_launch::feeder_off(home.path()));
    assert_eq!(
        read(&row(10, "No hold here."), KEEPER, "pg-feeder.service"),
        Disposition::NotHeld
    );
}
