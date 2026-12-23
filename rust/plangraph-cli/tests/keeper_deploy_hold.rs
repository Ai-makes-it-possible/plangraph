//! A unit that a decision holds off counts as satisfied only by a verified hold of that exact pair.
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
        let text = format!("| id | project | decision | by | why |\n|---|---|---|---|---|\n{rows}");
        std::fs::write(author.join("DECISIONS.md"), text).unwrap();
        git(&author, &["add", "-A"]);
        git(
            &author,
            &["commit", "-q", "--allow-empty", "-m", "decisions"],
        );
    }

    /// Publish `rows` to origin; the decisions checkout does not fetch them by itself.
    fn publish(&self, rows: &str) {
        self.decide_without_fetch(rows);
        let origin = self.path("origin.git");
        git(
            &self.path("author"),
            &["push", "-q", origin.to_str().unwrap(), "main"],
        );
    }

    /// The missing pairs of one unit, and what the command said beside them.
    fn missing(&self, health: Value) -> (Vec<String>, String) {
        let coverage = if health.is_null() {
            json!({})
        } else {
            json!({KEEPER: [["landed"], [], {UNIT: health}]})
        };
        let request = json!({
            "targets": [UNIT], "named": [], "release": [], "parts": {}, "proven": [],
            "landings": ["landed"], "coverage": coverage, "changes": [],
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
        (
            serde_json::from_slice(&output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    }
}

fn off() -> Value {
    json!({"state": "timer_inactive", "on": false, "failed": false, "current": true,
        "run": "timer_inactive"})
}

/// The pairs that stay missing; the fixture has no manifest, so every release host owes the unit.
fn both() -> Vec<String> {
    [BUILD, KEEPER]
        .map(|host| format!("{host}:{UNIT}"))
        .to_vec()
}

fn holds() -> String {
    row(
        7010,
        &format!(
            "Probe timer stays off. Deploy-Hold: host=keeper-alias unit={UNIT}; \
             Deploy-Hold: host={BUILD} unit={UNIT}"
        ),
    )
}

#[test]
fn a_verified_hold_satisfies_the_close_gate_and_names_its_decision() {
    let fixture = Fixture::new(&holds());
    let (missing, said) = fixture.missing(Value::Null);
    assert_eq!(missing, Vec::<String>::new(), "{said}");
    for host in [KEEPER, BUILD] {
        assert!(
            said.contains(&format!("{host}:{UNIT} is held off by D-7010")),
            "{said}"
        );
    }
    // Without the row the unit still waits for its deployment.
    let bare = Fixture::new(&row(
        7010,
        &format!("Keep {UNIT} off until further notice."),
    ));
    assert_eq!(bare.missing(Value::Null).0, both());
    // A row that names another unit holds nothing.
    let other = Fixture::new(&row(
        7010,
        &format!("Deploy-Hold: host={KEEPER} unit=pg-feeder.service"),
    ));
    assert_eq!(other.missing(Value::Null).0, both());
}

#[test]
fn a_hold_ends_when_the_unit_is_turned_on_or_failed() {
    let fixture = Fixture::new(&holds());
    assert_eq!(fixture.missing(off()).0, Vec::<String>::new());
    for (field, note) in [("on", "timer inactive"), ("failed", "unit failed")] {
        let mut health = off();
        health[field] = json!(true);
        assert_eq!(
            fixture.missing(health).0,
            [format!("{KEEPER}:{UNIT} ({note})")]
        );
    }
}

#[test]
fn a_withdrawal_at_origin_or_an_unreachable_origin_gives_no_hold() {
    let fixture = Fixture::new(&holds());
    fixture.publish(&(holds() + &row(7020, "Supersedes D-7010.")));
    assert_eq!(fixture.missing(Value::Null).0, both());

    let fixture = Fixture::new(&holds());
    std::fs::rename(fixture.path("origin.git"), fixture.path("gone.git")).unwrap();
    assert_eq!(fixture.missing(Value::Null).0, both());
}

fn registry() -> HostRegistry {
    let hosts = [
        host(KEEPER, "keeper-alias", "keeper"),
        host(BUILD, "build-alias", "worker"),
    ];
    HostRegistry::from_json_str(&json!({"version": 1, "self": KEEPER, "hosts": hosts}).to_string())
        .unwrap()
}

fn read(rows: &str, host: &str, unit: &str) -> Disposition {
    let snapshot = Snapshot {
        revision: "pinned".into(),
        text: rows.into(),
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
    ] {
        assert!(!held(&(active.clone() + &row(11, later))), "{later}");
    }
    assert!(!held(&row(10, &format!("WITHDRAWN by D-12. {field}"))));
    // Only a later number retires, and a later number that only cites the hold leaves it.
    assert!(held(&(active.clone() + &row(9, "supersedes D-10"))));
    assert!(held(&(active.clone() + &row(11, "D-10 stays as planned"))));
    assert!(!held(
        &(active.clone() + &row(10, "another row of this number"))
    ));
    assert!(!held(&format!("```\n{active}```\n")));
    for cell in [
        format!("Hold {UNIT} off on {KEEPER}."),
        format!("Write it as `Deploy-Hold: host={KEEPER} unit={UNIT}`."),
        format!("The form is \"Deploy-Hold: host={KEEPER} unit={UNIT}\""),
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
    // A field outside the decision cell carries no authority.
    assert!(!held(&format!(
        "| D-10 | plangraph | off | operator | {field} |\n"
    )));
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
    // A hold marker on the host is local state and supplies no decision authority.
    let fixture = Fixture::new(&row(10, "No hold here."));
    let config = fixture.path(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("review-probe.hold"), "held").unwrap();
    assert_eq!(fixture.missing(Value::Null).0, both());
}
