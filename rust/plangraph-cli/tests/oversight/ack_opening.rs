use super::{fixture_host, fs, oversight_command};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Output;

const ID: &str = "F-fixture-opening";
const FIX: &str = "0123456789abcdef0123456789abcdef01234567";

struct Fleet {
    home: tempfile::TempDir,
    emitter: PathBuf,
}

impl Fleet {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let emitter = home.path().join("emitter");
        for (path, name) in [
            (home.path(), "fixture-collector"),
            (emitter.as_path(), "fixture-emitter"),
        ] {
            let config = path.join(".config/plangraph");
            fs::create_dir_all(&config).unwrap();
            let registry = json!({"version":1,"self":name,"hosts":[
                fixture_host("fixture-collector", &[]),
                fixture_host("fixture-emitter", &["fixture-alias"])
            ]});
            pg_worker_core::hosts::HostRegistry::from_json_str(&registry.to_string()).unwrap();
            fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
        }
        let script = format!(
            "#!/bin/sh\n[ \"$6\" = fixture-emitter ] || exit 1\nshift 8\n\
             if [ \"$1\" = ack ]; then\n\
               printf '%s\\n' \"$*\" >> \"$HOME/dispatches\"\n\
               if [ -f \"$HOME/legacy-ack\" ]; then printf 'ACK %s\\n' \"$2\"; exit 0; fi\n\
               if [ -f \"$HOME/next-opening\" ]; then\n\
                 /bin/cp \"$HOME/next-opening\" \"$HOME/emitter/.local/state/plangraph/oversight/inbox/orchestrator/open/{ID}.json\" || exit 1\n\
               fi\n\
             fi\n\
             HOME=\"$HOME/emitter\"\nPLANGRAPH_ENV_FILE=\"$HOME/empty.env\"\nexport HOME PLANGRAPH_ENV_FILE\n\
             exec '{}' oversight \"$@\"\n",
            env!("CARGO_BIN_EXE_plangraph")
        );
        write_private_executable(home.path().join("ssh"), script);
        let state = state(&emitter);
        fs::create_dir_all(&state).unwrap();
        save(
            &state.join("heartbeat.json"),
            &json!({"at":chrono::Utc::now(),"host":"fixture-emitter","runner_version":"fixture","checks":{}}),
        );
        Self { home, emitter }
    }

    fn ack(&self, options: &[&str]) -> Output {
        oversight_command(self.home.path())
            .args([
                "ack",
                ID,
                "--role",
                "orchestrator",
                "--item",
                "fixture:ITEM",
            ])
            .args(options)
            .output()
            .unwrap()
    }

    fn stored(&self, row: &Value) -> Value {
        serde_json::from_slice(&fs::read(row_path(&self.emitter, row)).unwrap()).unwrap()
    }

    fn assert_visible_with(&self, filters: &[&str]) {
        for format in [&[][..], &["--json"][..]] {
            let output = oversight_command(self.home.path())
                .args(["inbox", "--hosts", "all", "--role", "orchestrator"])
                .args(filters)
                .args(format)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8(output.stdout).unwrap().contains(ID));
        }
    }

    fn assert_visible(&self) {
        self.assert_visible_with(&["--open", "--actionable"]);
    }
}

fn state(home: &Path) -> PathBuf {
    home.join(".local/state/plangraph/oversight")
}

fn row_path(home: &Path, row: &Value) -> PathBuf {
    let dir = if row["state"] == "open" {
        "open"
    } else {
        "cleared/2026-12"
    };
    state(home).join(format!("inbox/orchestrator/{dir}/{ID}.json"))
}

fn save(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value.to_string()).unwrap();
}

fn finding(reopened: u64, cleared: bool) -> Value {
    json!({
        "schema":1,"id":ID,"check":"friction.untracked","key":"fixture cause",
        "host":"fixture-emitter","to":["orchestrator"],"severity":"WARN",
        "state":if cleared {"cleared"} else {"open"},
        "first_seen":"2026-12-11T06:04:00Z","last_seen":"2026-12-11T06:06:00Z",
        "opened_at":100+reopened as i64,"count":1,"reopened":reopened,"revision":reopened+1,
        "cleared_at":cleared.then_some("2026-12-11T06:07:00Z"),
        "summary":"fixture alarm","evidence":{},"suggest":""
    })
}

fn assert_refusal(output: Output) {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!String::from_utf8(output.stdout).unwrap().contains("ACK "));
}

#[test]
fn ack_opening_stale_mirror_cannot_ack_reopening() {
    for options in [&[][..], &["--host", "fixture-alias"][..]] {
        let fleet = Fleet::new();
        let mirror = finding(0, false);
        let current = finding(1, false);
        save(&row_path(fleet.home.path(), &mirror), &mirror);
        save(&row_path(&fleet.emitter, &mirror), &mirror);
        fleet.assert_visible();
        save(&row_path(&fleet.emitter, &current), &current);
        if !options.is_empty() {
            save(
                &state(fleet.home.path()).join("collect/orchestrator/fixture-emitter.json"),
                &json!([current]),
            );
        }
        assert_refusal(fleet.ack(options));
        assert_eq!(fleet.stored(&current), current);
        let mirror_path = row_path(fleet.home.path(), &mirror);
        let local: Value = serde_json::from_slice(&fs::read(mirror_path).unwrap()).unwrap();
        assert_eq!(local, mirror);
        fleet.assert_visible();
    }
}

#[test]
fn a_second_terminal_cannot_replace_the_selected_opening() {
    for host in ["fixture-emitter", "fixture-alias"] {
        let fleet = Fleet::new();
        let mirror = finding(0, false);
        let current = finding(1, false);
        save(&row_path(fleet.home.path(), &mirror), &mirror);
        save(&row_path(&fleet.emitter, &mirror), &mirror);
        fleet.assert_visible();
        save(&row_path(&fleet.emitter, &current), &current);
        // Another terminal reads the new opening for the same role.
        fleet.assert_visible();
        assert_refusal(fleet.ack(&[]));
        assert_refusal(fleet.ack(&["--host", host]));
        assert_refusal(fleet.ack(&["--host", host, "--opening", "0:100"]));
        assert_eq!(fleet.stored(&current), current);
        let accepted = fleet.ack(&["--host", host, "--opening", "1:101"]);
        assert!(accepted.status.success(), "{accepted:?}");
        assert_eq!(fleet.stored(&current)["ack"]["item"], "fixture:ITEM");
    }
}

#[test]
fn inspected_opening_failed_cache_cannot_ack_unseen_reopening() {
    let fleet = Fleet::new();
    let inspected = finding(0, false);
    let unseen = finding(1, false);
    save(&row_path(&fleet.emitter, &inspected), &inspected);
    fs::create_dir_all(state(fleet.home.path()).join("collect/orchestrator/fixture-emitter.json"))
        .unwrap();
    fleet.assert_visible();
    save(&row_path(&fleet.emitter, &unseen), &unseen);
    assert_refusal(fleet.ack(&["--host", "fixture-alias", "--opening", "0:100"]));
    assert_eq!(fleet.stored(&unseen), unseen);
    fleet.assert_visible();
    assert!(fleet
        .ack(&["--host", "fixture-alias", "--opening", "1:101"])
        .status
        .success());
    assert_eq!(fleet.stored(&unseen)["ack"]["item"], "fixture:ITEM");
}

#[test]
fn inspected_opening_unrecorded_view_requires_explicit_selection() {
    let fleet = Fleet::new();
    let shown = finding(0, false);
    let unseen = finding(1, false);
    save(&row_path(&fleet.emitter, &shown), &shown);
    for path in [
        "collect/orchestrator/fixture-emitter.json",
        "inspected/orchestrator.json",
    ] {
        fs::create_dir_all(state(fleet.home.path()).join(path)).unwrap();
    }
    fleet.assert_visible();
    save(&row_path(&fleet.emitter, &unseen), &unseen);
    save(&row_path(fleet.home.path(), &unseen), &unseen);
    assert_refusal(fleet.ack(&["--host", "fixture-alias"]));
    assert!(!fleet.home.path().join("dispatches").exists());
    assert_refusal(fleet.ack(&["--host", "fixture-alias", "--opening", "0:100"]));
    assert_eq!(fleet.stored(&unseen), unseen);
    fleet.assert_visible();
    assert!(fleet
        .ack(&["--host", "fixture-alias", "--opening", "1:101"])
        .status
        .success());
}

#[test]
fn ack_opening_change_between_discovery_and_dispatch_is_refused() {
    let fleet = Fleet::new();
    let discovered = finding(0, false);
    let changed = finding(1, false);
    save(&row_path(&fleet.emitter, &discovered), &discovered);
    fleet.assert_visible();
    fs::remove_file(state(fleet.home.path()).join("collect/orchestrator/fixture-emitter.json"))
        .unwrap();
    save(&fleet.home.path().join("next-opening"), &changed);
    assert_refusal(fleet.ack(&["--host", "fixture-emitter", "--opening", "0:100"]));
    assert!(fleet.home.path().join("dispatches").is_file());
    assert_eq!(fleet.stored(&changed), changed);
    fleet.assert_visible();
}

#[test]
fn ack_opening_stale_cache_cannot_fix_a_later_cleared_opening() {
    let fleet = Fleet::new();
    let cached = finding(0, true);
    let current = finding(1, true);
    save(&row_path(&fleet.emitter, &cached), &cached);
    fleet.assert_visible_with(&[]);
    save(&row_path(&fleet.emitter, &current), &current);
    assert_refusal(fleet.ack(&[
        "--host",
        "fixture-emitter",
        "--opening",
        "0:100",
        "--fix",
        FIX,
    ]));
    assert_eq!(fleet.stored(&current), current);
}

#[test]
fn ack_opening_accepts_same_opening_with_a_different_revision() {
    let fleet = Fleet::new();
    let current = finding(1, true);
    let mut cached = current.clone();
    cached["revision"] = json!(1);
    save(&row_path(&fleet.emitter, &cached), &cached);
    fleet.assert_visible_with(&[]);
    save(&row_path(&fleet.emitter, &current), &current);

    let output = fleet.ack(&[
        "--host",
        "fixture-alias",
        "--opening",
        "1:101",
        "--lesson",
        "LE-FIXTURE",
        "--fix",
        FIX,
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("ACK {ID}")
    );
    let persisted = fleet.stored(&current);
    assert_eq!(persisted["revision"], 3);
    assert_eq!(persisted["ack"]["by"], "orchestrator");
    assert_eq!(persisted["ack"]["item"], "fixture:ITEM");
    assert_eq!(persisted["ack"]["lesson"], "LE-FIXTURE");
    assert_eq!(persisted["ack"]["fix_commit"], FIX);
}

#[test]
fn ack_opening_pinned_receiver_requires_the_selected_opening() {
    let fleet = Fleet::new();
    let current = finding(1, false);
    save(&row_path(&fleet.emitter, &current), &current);
    let pinned = |args: &[&str]| {
        oversight_command(&fleet.emitter)
            .args([
                "ack",
                ID,
                "--role",
                "orchestrator",
                "--item",
                "fixture:PINNED",
                "--host",
                "fixture-alias",
                "--local-only",
            ])
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &[][..],
        &["--opening", "0:100"][..],
        &["--opening", "invalid"][..],
    ] {
        assert_refusal(pinned(args));
        assert_eq!(fleet.stored(&current), current);
    }
    let accepted = pinned(&["--opening", "1:101"]);
    assert!(accepted.status.success(), "{accepted:?}");
    assert_eq!(
        String::from_utf8(accepted.stdout).unwrap().trim(),
        format!("ACK {ID} opening=1:101")
    );
    assert_eq!(fleet.stored(&current)["ack"]["item"], "fixture:PINNED");
}

#[test]
fn ack_opening_unbound_legacy_confirmation_is_refused() {
    let fleet = Fleet::new();
    let current = finding(0, false);
    save(&row_path(&fleet.emitter, &current), &current);
    fleet.assert_visible();
    fs::write(fleet.home.path().join("legacy-ack"), "").unwrap();

    assert_refusal(fleet.ack(&["--host", "fixture-emitter", "--opening", "0:100"]));
    assert_eq!(fleet.stored(&current), current);
    let dispatched = fs::read_to_string(fleet.home.path().join("dispatches")).unwrap();
    assert_eq!(dispatched.lines().count(), 1, "{dispatched}");
    assert!(
        dispatched.contains("--local-only --opening 0:100"),
        "{dispatched}"
    );
}

#[test]
fn the_collector_acknowledges_findings_about_remote_subjects_locally() {
    for (check, subject) in [
        ("oversight.stale", "fixture-emitter"),
        ("ci.test-timing", "ci"),
    ] {
        let fleet = Fleet::new();
        let mut row = finding(0, false);
        row["check"] = json!(check);
        row["host"] = json!(subject);
        let path = row_path(fleet.home.path(), &row);
        save(&path, &row);
        let output = fleet.ack(&[]);
        assert!(output.status.success(), "{output:?}");
        assert!(!fleet.home.path().join("dispatches").exists());
        let row: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(row["host"], subject);
        assert_eq!(row["ack"]["item"], "fixture:ITEM");
    }
}
