use super::*;
use std::{cell::RefCell, collections::BTreeMap, fs, path::Path};

const CURRENT: &str = "1111111111111111111111111111111111111111";
const PARENT: &str = "2222222222222222222222222222222222222222";
const TIP: &str = "3333333333333333333333333333333333333333";

fn environment(dir: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "PLANGRAPH_LIVE_TREE".into(),
            dir.join("live").display().to_string(),
        ),
        (
            "PLANGRAPH_OUT".into(),
            dir.join("out").display().to_string(),
        ),
        (
            "PLANGRAPH_STATE".into(),
            dir.join("private/state.json").display().to_string(),
        ),
        (
            "PLANGRAPH_GH_TOKEN_FILE".into(),
            dir.join("token").display().to_string(),
        ),
        ("PLANGRAPH_REPO".into(), "owner/repo".into()),
        ("PLANGRAPH_TRUSTED_SRC".into(), "ignored".into()),
    ])
}

fn config(dir: &Path) -> Config {
    Config::read(&environment(dir)).unwrap()
}

#[path = "coverage_tests.rs"]
mod coverage;
#[path = "renamed_tests.rs"]
mod renamed;

fn run_row(sha: &str, event: &str, branch: &str, status: &str, conclusion: Value) -> Value {
    json!({
        "path":".github/workflows/tests.yml", "head_sha":sha,
        "head_repository":{"full_name":"owner/repo"}, "event":event, "head_branch":branch,
        "status":status, "conclusion":conclusion, "pull_requests":[]
    })
}

#[test]
fn merge_queue_success_is_enough_with_empty_pull_requests_and_pending_push() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    let merged = run_row(
        TIP,
        "merge_group",
        "gh-readonly-queue/main/pr-42",
        "completed",
        json!("success"),
    );
    let pending = run_row(TIP, "push", "main", "in_progress", Value::Null);
    let pr = run_row(TIP, "pull_request", "main", "completed", json!("success"));
    assert!(green(
        &cfg,
        TIP,
        &json!({"workflow_runs":[pending, pr.clone(), merged.clone()]})
    ));
    let failed_push = run_row(TIP, "push", "main", "completed", json!("failure"));
    assert!(green(
        &cfg,
        TIP,
        &json!({"workflow_runs":[merged.clone(), failed_push]})
    ));
    assert!(!green(&cfg, TIP, &json!({"workflow_runs":[pr]})));
    let mut from_ref = merged.clone();
    from_ref["path"] = json!(".github/workflows/tests.yml@refs/pull/42/merge");
    assert!(green(&cfg, TIP, &json!({"workflow_runs":[from_ref]})));
    for (key, value) in [
        ("path", Value::Null),
        ("head_sha", Value::Null),
        ("head_repository", Value::Null),
        ("status", json!("in_progress")),
        ("head_repository", json!({"full_name":"fork/repo"})),
        ("path", json!(".github/workflows/other.yml")),
        ("head_sha", json!(PARENT)),
        ("head_branch", json!("gh-readonly-queue/other/pr-42")),
        ("conclusion", json!("failure")),
    ] {
        let mut row = merged.clone();
        row[key] = value;
        assert!(!green(&cfg, TIP, &json!({"workflow_runs":[row]})), "{key}");
    }
}

struct Fake {
    tip: &'static str,
    head: &'static str,
    broken_head: bool,
    git_failure: Option<&'static str>,
    counts: RefCell<Vec<String>>,
    rows: BTreeMap<String, Value>,
    incident_results: RefCell<Vec<bool>>,
    incident_tries: RefCell<usize>,
    incident_messages: RefCell<Vec<String>>,
    alert_results: RefCell<Vec<bool>>,
    alert_tries: RefCell<usize>,
}

impl Fake {
    fn new(rows: BTreeMap<String, Value>) -> Self {
        Self {
            tip: TIP,
            head: CURRENT,
            broken_head: false,
            git_failure: None,
            counts: RefCell::new(Vec::new()),
            rows,
            incident_results: RefCell::new(Vec::new()),
            incident_tries: RefCell::new(0),
            incident_messages: RefCell::new(Vec::new()),
            alert_results: RefCell::new(Vec::new()),
            alert_tries: RefCell::new(0),
        }
    }
}

impl Effects for Fake {
    fn git(&self, args: &[&str]) -> Option<String> {
        self.counts.borrow_mut().push(args.join(" "));
        if Some(args[0]) == self.git_failure {
            return None;
        }
        match args {
            ["merge-base", "--is-ancestor", tip, head]
                if *tip == self.tip && *head == self.head && tip != head =>
            {
                None
            }
            ["rev-parse", "HEAD"] => (!self.broken_head).then(|| self.head.into()),
            ["rev-parse", _] => Some(self.tip.into()),
            ["rev-list", ..] => Some(format!("{TIP}\n{PARENT}\n{CURRENT}")),
            ["fetch", ..] | ["merge-base", ..] | ["merge", ..] => Some(String::new()),
            _ => panic!("unexpected Git call: {args:?}"),
        }
    }
    fn runs(&self, sha: &str, _token: &str) -> Option<Value> {
        self.counts.borrow_mut().push(format!("api {sha}"));
        self.rows.get(sha).cloned()
    }
    fn incident(&self, message: &str) -> bool {
        *self.incident_tries.borrow_mut() += 1;
        self.incident_messages.borrow_mut().push(message.to_owned());
        self.incident_results.borrow_mut().pop().unwrap_or(true)
    }
    fn alert(&self, _message: &str) -> bool {
        *self.alert_tries.borrow_mut() += 1;
        self.alert_results.borrow_mut().pop().unwrap_or(true)
    }
}

#[test]
fn follows_first_green_parent_once_by_exact_sha() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    fs::write(&cfg.token_file, "GITHUB_TOKEN='fixture'\n").unwrap();
    let rows =
        json!({"workflow_runs":[run_row(PARENT, "push", "main", "completed", json!("success"))]});
    let fake = Fake::new(BTreeMap::from([(PARENT.into(), rows)]));
    assert_eq!(
        follow(&cfg, &fake, 100.).unwrap(),
        outcome("moved", "ok", Some(PARENT))
    );
    assert_eq!(State::load(&cfg.state).green_sha.as_deref(), Some(PARENT));
    let calls = fake.counts.borrow();
    assert_eq!(
        calls
            .iter()
            .filter(|line| line.starts_with("api "))
            .cloned()
            .collect::<Vec<_>>(),
        [format!("api {TIP}"), format!("api {PARENT}")]
    );
    assert!(calls.contains(&format!("merge --ff-only {PARENT}")));
}

#[test]
fn legacy_state_stuck_alarm_retries_and_rearms_on_same_head() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.alert_cmd.push("placeholder".into());
    fs::write(&cfg.token_file, "export GH_TOKEN=fixture\n").unwrap();
    fs::create_dir_all(cfg.state.parent().unwrap()).unwrap();
    fs::write(
        &cfg.state,
        format!(r#"{{"green_sha":"{CURRENT}","green_since":100,"alerted":null}}"#),
    )
    .unwrap();
    let mut fake = Fake::new(BTreeMap::new());
    fake.incident_results.replace(vec![true, false]);
    fake.alert_results.replace(vec![true, false]);
    for now in [86_500., 172_901., 173_202., 173_503.] {
        follow(&cfg, &fake, now).unwrap();
    }
    assert_eq!(*fake.incident_tries.borrow(), 2);
    assert_eq!(*fake.alert_tries.borrow(), 2);
    let saved = State::load(&cfg.state);
    assert_eq!(saved.green_since, Some(100.));
    assert_eq!(saved.stuck_incident.as_deref(), Some(CURRENT));
    assert_eq!(saved.stuck_command.as_deref(), Some(CURRENT));

    fake.tip = CURRENT;
    follow(&cfg, &fake, 173_504.).unwrap();
    fake.tip = TIP;
    for now in [173_505., 259_906., 259_907.] {
        follow(&cfg, &fake, now).unwrap();
    }
    assert_eq!(*fake.incident_tries.borrow(), 3);
    assert_eq!(*fake.alert_tries.borrow(), 3);
    let messages = fake.incident_messages.borrow();
    assert_eq!(messages[0], messages[1]);
    assert!(messages[0].ends_with("(stall began at Unix time 86500)"));
    assert!(messages[2].ends_with("(stall began at Unix time 173505)"));
}

#[test]
fn stamp_grace_retry_and_rearm() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.alert_cmd.push("placeholder".into());
    fs::create_dir_all(&cfg.out).unwrap();
    let mut state = State::default();
    state.record(CURRENT, 100.);
    state.save(&cfg.state).unwrap();
    let fake = Fake::new(BTreeMap::new());
    fake.alert_results.replace(vec![true, false]);
    assert_eq!(check(&cfg, &fake, 1900.).unwrap()["status"], "stale");
    assert_eq!(check(&cfg, &fake, 1901.).unwrap()["status"], "stale");
    assert_eq!(check(&cfg, &fake, 1902.).unwrap()["status"], "alerted");
    assert_eq!(check(&cfg, &fake, 1903.).unwrap()["status"], "stale");
    fs::write(
        cfg.out.join("plan-cdn.html"),
        "<meta content='1111111111' name='plangraph-build'>",
    )
    .unwrap();
    assert_eq!(check(&cfg, &fake, 1904.).unwrap()["status"], "ok");
    fs::remove_file(cfg.out.join("plan-cdn.html")).unwrap();
    assert_eq!(check(&cfg, &fake, 1905.).unwrap()["status"], "alerted");
}

#[test]
fn token_file_uses_named_values_and_ignores_absent_or_empty() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    assert_eq!(read_token(&cfg.token_file), None);
    fs::write(
        &cfg.token_file,
        "unrelated\nGH_TOKEN=\" \"\nGITHUB_TOKEN='fallback'\nexport GH_TOKEN=\"\"\n",
    )
    .unwrap();
    assert_eq!(read_token(&cfg.token_file).as_deref(), Some("fallback"));
}

/// The export uses Git's committed bytes and rejects an unverified checkout and archive links.
#[cfg(unix)]
#[test]
fn export_requires_exact_head_and_rejects_link_without_replacing_previous_export() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    fs::create_dir(&cfg.tree).unwrap();
    let commit = |args: &[&str]| {
        output(
            Command::new("git")
                .arg("-C")
                .arg(&cfg.tree)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Fixture")
                .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
                .env("GIT_COMMITTER_NAME", "Fixture")
                .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid"),
        )
        .unwrap()
    };
    let values = BTreeMap::new();
    let runner = Process {
        cfg: &cfg,
        env: &values,
    };
    commit(&["init", "--quiet"]);
    let file = cfg.tree.join("page");
    fs::write(&file, "committed").unwrap();
    commit(&["add", "page"]);
    commit(&["commit", "-m", "fixture"]);
    let head = commit(&["rev-parse", "HEAD"]).trim().to_owned();
    assert!(export::tree(&cfg, &runner).is_err());
    let mut state = State::default();
    state.record(&head, 100.);
    state.save(&cfg.state).unwrap();
    std::os::unix::fs::symlink(dir.path().join("absent"), cfg.export()).unwrap();
    assert!(Config::read(&environment(dir.path())).is_ok());
    fs::write(&file, "local edit").unwrap();
    assert_eq!(export::tree(&cfg, &runner).unwrap(), head);
    assert_eq!(
        fs::read_to_string(cfg.export().join("page")).unwrap(),
        "committed"
    );
    fs::write(cfg.export().join("stale"), "obsolete").unwrap();
    assert_eq!(export::tree(&cfg, &runner).unwrap(), head);
    assert!(!cfg.export().join("stale").exists());
    std::os::unix::fs::symlink("page", cfg.tree.join("link")).unwrap();
    commit(&["add", "link"]);
    commit(&["commit", "-m", "link"]);
    let next = commit(&["rev-parse", "HEAD"]).trim().to_owned();
    state.record(&next, 101.);
    state.save(&cfg.state).unwrap();
    assert_eq!(export::tree(&cfg, &runner), Err(Some(next)));
    assert_eq!(
        fs::read_to_string(cfg.export().join("page")).unwrap(),
        "committed"
    );
    for path in ["../escape", "/escape", "safe/../escape"] {
        assert!(!export::safe_entries(&format!(
            "100644 blob {CURRENT}\t{path}\0"
        )));
    }
}

/// Follow supplies the installed executable and confines Python to the verified archive.
#[test]
fn service_uses_installed_gate_and_preserves_page_inode() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-render.service");
    assert!(unit.contains("ExecStartPre=-%h/.local/bin/plangraph live-page follow"));
    assert!(unit.contains("ExecStopPost=-%h/.local/bin/plangraph live-page check"));
    assert_eq!(unit.matches("python3 -P -m").count(), 1);
    assert!(!unit.contains("PLANGRAPH_TRUSTED_SRC"));
    let script = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart=:/bin/bash -o pipefail -c '"))
        .unwrap();
    let (script, args) = script.rsplit_once("' render ").unwrap();
    assert_eq!(args, "%h/.local/bin/plangraph");
    assert!(script.find("live-page export").unwrap() < script.find("mktemp").unwrap());
    assert!(script.contains(r#"PYTHONPATH="$R/src" PLANGRAPH_BUILD_SHA="$S""#));
    assert!(script.contains(r#"dirname "${PLANGRAPH_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/plangraph/live-follow.json}""#));
    assert!(script.contains(r#""$1" live-page publish --page "$T""#));
}

/// A quiet upstream never starts the alarm clock, and a stuck merge keeps it running.
#[test]
fn quiet_main_then_blocked_merge_starts_a_fresh_alarm_window() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(dir.path());
    fs::write(&cfg.token_file, "GH_TOKEN=fixture").unwrap();
    let row =
        json!({"workflow_runs":[run_row(TIP, "push", "main", "completed", json!("success"))]});
    let mut fake = Fake::new(BTreeMap::from([(TIP.into(), row)]));
    fake.tip = CURRENT;
    follow(&cfg, &fake, 1.).unwrap();
    fake.tip = TIP;
    fake.git_failure = Some("merge");
    assert_eq!(
        follow(&cfg, &fake, 100_000.).unwrap()["reason"],
        "ff_failed"
    );
    assert_eq!(*fake.incident_tries.borrow(), 0);
    assert_eq!(
        follow(&cfg, &fake, 186_401.).unwrap()["reason"],
        "ff_failed"
    );
    assert_eq!(*fake.incident_tries.borrow(), 1);
    fake.git_failure = Some("fetch");
    assert_eq!(
        follow(&cfg, &fake, 186_402.).unwrap()["reason"],
        "fetch_failed"
    );
    assert_eq!(*fake.incident_tries.borrow(), 1);
    fake.git_failure = None;
    fake.tip = CURRENT;
    follow(&cfg, &fake, 186_403.).unwrap();
    assert!(!fs::read_to_string(&cfg.state)
        .unwrap()
        .contains("behind_since"));
}

/// Keep hash-prefixed and quoted arguments as literal alert command words.
#[test]
fn alert_command_preserves_hash_words() {
    let temp = tempfile::tempdir().unwrap();
    let mut env = environment(temp.path());
    env.insert(
        "PLANGRAPH_ALERT_CMD".into(),
        r#"notify --channel #ops "two words" '' abc#def"#.into(),
    );
    assert_eq!(
        Config::read(&env).unwrap().alert_cmd,
        ["notify", "--channel", "#ops", "two words", "", "abc#def"]
    );
}
