//! Check refusal publication and the original grant across an interrupted batch return.
#[path = "../common/mod.rs"]
mod common;

use super::{spawnd_env, Fixture};
use pg_worker_core::run::chain_record::{self, Admission, Receipt};
use serde_json::{json, Value};
use std::{
    fs,
    process::Command,
    time::{Duration, Instant},
};

/// Repeat the registered batch command with the current single-item launch roster.
pub(super) fn single_item(command: &Command) -> Command {
    let mut result = Command::new(command.get_program());
    result
        .env_clear()
        .envs(
            command
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .env("FIXTURE_BATCH_RETURN_ONCE", "1");
    let mut args = command.get_args();
    while let Some(arg) = args.next() {
        if arg == "--item" {
            let item = args.next().unwrap();
            if item == "demo:ONE" {
                result.arg(arg).arg(item);
            }
        } else {
            result.arg(arg);
        }
    }
    result
}

/// Save the original multi-item admission controls and a separate single-grant retry case.
pub(super) fn admission(card: &Value, retry: bool) -> Receipt<Admission> {
    let mut row = json!({
        "schema":1, "batch_id":"batch-1", "writer_run_id":"run-fixture", "repository":"demo/repo",
        "time":chrono::Utc::now(), "attempt":1, "state":"admitted",
        "items":[{"key":"demo:ONE","revision":"r1"},{"key":"demo:TWO","revision":"r2"}],
        "epochs":{"demo:ONE":7,"demo:TWO":8}, "launch_claimed":["demo:ONE","demo:TWO"],
        "claimant":"fixture-claimant", "computer":"fixture", "branch":card["push_ref"],
        "base_commit":card["batch_steps"]["base"],
    });
    if retry {
        row["items"].as_array_mut().unwrap().truncate(1);
        row["epochs"] = json!({"demo:ONE":7});
        row["launch_claimed"] = json!(["demo:ONE"]);
    }
    serde_json::from_value(row).unwrap()
}

/// Verify a replay cannot return again and maintenance can settle a previously uncertain return.
pub(super) fn verify(
    fixture: &Fixture,
    command: &Command,
    original: &Receipt<Admission>,
    retry: bool,
) {
    let root = fixture.root();
    let admission = || {
        chain_record::read::<Admission>(root, "run-fixture")
            .unwrap()
            .unwrap()
    };
    let path = fixture.request().with_file_name("record.json");
    let terminal = fs::read(&path).unwrap();
    if retry {
        assert_eq!(&admission(), original);
        assert_eq!(
            fs::read_to_string(root.join("token.failed-once")).unwrap(),
            "demo:ONE:7\n"
        );
        assert!(!root.join("token.released").exists());
        replay_unprojected_refusal(fixture, command, &terminal);
    } else {
        assert_eq!(admission().common.state, "released");
    }
    let replay = Command::new(spawnd_env::spawnd_binary())
        .env_clear()
        .env("HOME", root)
        .arg("native-writer")
        .arg(fixture.request())
        .output()
        .unwrap();
    assert_eq!(replay.status.code(), Some(2), "{replay:?}");
    assert!(
        String::from_utf8_lossy(&replay.stderr).contains("cpu_short:"),
        "{replay:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), terminal);

    if retry {
        assert_eq!(&admission(), original);
        let socket = common::spawnd_socket::private_socket(root);
        let mut daemon = Command::new(command.get_program());
        daemon
            .env_clear()
            .envs(
                command
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(root);
        let (_stderr, _daemon) = common::ChildGuard::spawn_socket(&mut daemon, &socket);
        let deadline = Instant::now() + Duration::from_secs(15);
        while admission().common.state != "released" {
            assert!(
                Instant::now() < deadline,
                "maintenance did not settle the retained admission"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let released = admission();
        assert_eq!(released.common.attempt, original.common.attempt + 1);
        assert_eq!(released.detail.epochs, original.detail.epochs);
        assert_eq!(fs::read(&path).unwrap(), terminal);
    }
    let releases = fs::read_to_string(root.join("token.released")).unwrap();
    let mut grants: Vec<_> = releases.lines().collect();
    grants.sort_unstable();
    assert_eq!(
        grants,
        if retry {
            &["demo:ONE:7"][..]
        } else {
            &["demo:ONE:7", "demo:TWO:8"][..]
        }
    );
}

/// Simulate a durable refusal row whose projection did not reach the run record.
fn replay_unprojected_refusal(fixture: &Fixture, command: &Command, terminal: &[u8]) {
    let journal = fixture.root().join("run-lifecycle");
    let watermark = journal.join("published");
    let seq: u64 = fs::read_to_string(&watermark).unwrap().parse().unwrap();
    let row: Value =
        serde_json::from_slice(&fs::read(journal.join(format!("{seq}.json"))).unwrap()).unwrap();
    assert_eq!(
        row["record"],
        serde_json::from_slice::<Value>(terminal).unwrap()
    );
    let request = fixture.request();
    let before: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    let path = request.with_file_name("record.json");
    fs::write(&path, before["record"].to_string()).unwrap();
    fs::write(watermark, (seq - 1).to_string()).unwrap();
    fs::write(
        fixture.root().join("proc/pressure/cpu"),
        "some avg60=0.00 total=1\n",
    )
    .unwrap();
    let mut replay = Command::new(command.get_program());
    replay
        .env_clear()
        .envs(
            command
                .get_envs()
                .filter_map(|(key, value)| value.map(|value| (key, value))),
        )
        .args(command.get_args());
    let output = replay.output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cpu_short:"),
        "{output:?}"
    );
    assert_eq!(fs::read(path).unwrap(), terminal);
}
