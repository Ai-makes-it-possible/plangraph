use super::support::{answer, call, config_text, own_uid, Web};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use plangraph_cli::owner_web::{Config, Delivery};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Save through the service in all three states and confirm the stored Keeper message.
#[test]
fn owner_web_saves_with_each_notice_destination() {
    for roles in [&[][..], &["writer"][..], &["writer", "overseer"][..]] {
        let web = Web::new();
        let pass = web.dir.path().join("notice-pass");
        fs::create_dir(&pass).unwrap();
        for role in roles {
            fs::write(pass.join(format!("{role}.seen")), "0\n").unwrap();
        }
        let socket = web.instance_with(
            "notice",
            "[\"demo\", \"tools\"]",
            &format!("pass_dir = {pass:?}\n"),
            own_uid,
        );
        let request = answer(1, "demo:ASK", &["a"], "Fixture answer", 0)
            .showing(web.keeper().find("demo:ASK").unwrap());
        let (status, reply) = call(&socket, &request);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["saved"], true);
        assert_eq!(reply["sent"], json!({"seq": 1, "state": "saved"}));
        let (status, repeated) = call(&socket, &request);
        assert_eq!(status, 200, "{repeated}");
        assert_eq!(repeated["saved"], true);
        assert_eq!(repeated["seq"], reply["seq"]);
        let keeper = web.keeper();
        assert_eq!(keeper.posts, 1);
        assert_eq!(keeper.rows[0]["body"]["text"], "Fixture answer");
    }
}

/// Run a Plangraph command with only fixture-owned configuration and state.
fn command(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    command.env_clear().env("HOME", home).args(args);
    command
}

/// Install the fixture's settings at the path used by both commands.
fn settings(web: &Web, extra: &str) {
    let home = web.dir.path();
    let file = home.join(".config/plangraph/owner-web.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let text = config_text(home, web.url(), &home.join("service.sock"), "[\"demo\"]");
    fs::write(file, format!("{extra}{text}")).unwrap();
}

/// Complete a real wait immediately with a pass note that wakes the role.
fn wait_for_role(home: &Path, pass: &Path, role: &str) {
    for args in [&["pass", "note"][..], &["pass", "wait"][..]] {
        let mut command = command(home, args);
        command.arg("--dir").arg(pass).arg(role);
        if args[1] == "note" {
            command.args(["fixture", "--urgent"]);
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}

/// Fallback delivery appends events, while a completed wait records only its end time.
#[test]
fn owner_web_fallback_delivery_does_not_make_the_overseer_known() {
    let web = Web::new();
    let home = web.dir.path();
    let pass = home.join("pass");
    settings(&web, &format!("pass_dir = {pass:?}\n"));
    wait_for_role(home, &pass, "writer");
    let config = Config::load(&home.join(".config/plangraph/owner-web.toml"), home).unwrap();
    let delivery = Delivery::new(&config).unwrap();
    let check = |code, expected: &str| {
        let output = command(home, &["setup", "check", "--component", "pg-owner-web"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        assert_eq!(
            output.stdout,
            format!(
                "pg-owner-web {expected} (config {:?})\n",
                home.join(".config/plangraph/owner-web.toml")
            )
            .as_bytes()
        );
    };
    let start = Utc::now();
    delivery.tick(start);
    check(1, "unknown: overseer_role is not known");
    let (status, reply) = web.answer(1, "demo:ASK", &["a"], "Fixture answer", 0);
    assert_eq!(status, 200, "{reply}");
    delivery.tick(Utc::now() + TimeDelta::minutes(6));
    let events = fs::read_to_string(pass.join("overseer.events")).unwrap();
    assert!(events.contains("owner answer demo:ASK"));
    check(1, "unknown: overseer_role is not known");
    wait_for_role(home, &pass, "overseer");
    check(1, &last_wait(&pass));
}

/// Read the timestamp recorded by a real completed wait for the expected report.
fn last_wait(pass: &Path) -> String {
    let modified = fs::metadata(pass.join("overseer.seen"))
        .unwrap()
        .modified()
        .unwrap();
    let at = DateTime::<Utc>::from(modified).to_rfc3339_opts(SecondsFormat::Secs, true);
    format!("unknown: last wait ended at {at}, none runs now")
}

struct Service(Child);

impl Drop for Service {
    /// Reap the service on assertion failure as well as after a successful check.
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start the installed command and capture its actual stderr.
fn service(home: &Path, log: &Path) -> Service {
    Service(
        command(home, &["owner", "serve"])
            .stderr(fs::File::create(log).unwrap())
            .spawn()
            .unwrap(),
    )
}

/// Poll the service result without blocking indefinitely.
fn until(limit: Duration, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + limit;
    while !ready() {
        assert!(Instant::now() < deadline, "service observation timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The installed command reports unset even while its fallback folder is usable.
#[test]
fn owner_web_service_reports_unset_with_a_usable_default_pass_folder() {
    let web = Web::new();
    let home = web.dir.path();
    let pass = home.join(".local/state/plangraph/pass");
    wait_for_role(home, &pass, "overseer");
    settings(&web, "");
    let log = home.join("unset.log");
    let _service = service(home, &log);
    until(Duration::from_secs(10), || {
        pass.join("owner-web.sent.json").is_file()
    });
    assert_eq!(
        fs::read_to_string(log).unwrap(),
        "owner-web: notice delivery: unknown: pass_dir is not set\n"
    );
}

/// The running service sees the first live wait and completes another probe after recovery.
#[test]
fn owner_web_service_reports_readiness_recovery_once() {
    let web = Web::new();
    let home = web.dir.path();
    let pass = home.join("fixture-pass");
    wait_for_role(home, &pass, "writer");
    settings(&web, &format!("pass_dir = {pass:?}\n"));
    let mut service = Service(
        command(home, &["owner", "serve"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = service.0.stderr.take().unwrap();
    let (send, receive) = mpsc::channel();
    let _reader = std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            if send.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let expect = |limit, status: &str| {
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(limit)).unwrap(),
            format!("owner-web: notice delivery: {status}")
        );
    };
    expect(10, "unknown: overseer_role is not known");
    let mut waiter = Service(
        command(home, &["pass", "wait", "--dir"])
            .arg(&pass)
            .arg("overseer")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    expect(55, "ready");
    assert!(!pass.join("overseer.seen").exists());
    let wake = command(home, &["pass", "note", "--dir"])
        .arg(&pass)
        .args(["overseer", "fixture", "--urgent"])
        .output()
        .unwrap();
    assert!(wake.status.success(), "{wake:?}");
    let ended = receive.recv_timeout(Duration::from_secs(55)).unwrap();
    assert_eq!(
        ended,
        format!("owner-web: notice delivery: {}", last_wait(&pass))
    );
    assert!(waiter.0.wait().unwrap().success());
    assert!(service.0.try_wait().unwrap().is_none());
}
