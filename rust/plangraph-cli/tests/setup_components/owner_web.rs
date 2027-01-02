use super::{fs, snapshot, Fixture, SENTINEL};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::SystemTime;

const EXAMPLE: &str = include_str!("../../../../deploy/systemd/owner-web.toml.example");

/// Require the complete diagnostic and verify that the check leaves the fixture untouched.
fn check(fixture: &Fixture, code: i32, expected: &str) {
    let before = snapshot(fixture.root.path());
    let output = fixture
        .command(&["check", "--component", "pg-owner-web"], None)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        row(expected, &fixture.config.join("owner-web.toml"))
    );
    assert_eq!(snapshot(fixture.root.path()), before);
}

/// The report names the settings file selected by the service environment.
fn row(status: &str, file: &Path) -> String {
    format!("pg-owner-web {status} (config {file:?})\n")
}

/// Hold the same exclusive lock that the pass waiter uses.
fn listening(pass: &Path, role: &str) -> fs::File {
    let lock = fs::File::create(pass.join(format!("{role}.lock"))).unwrap();
    lock.try_lock().unwrap();
    lock
}

/// Use the shipped example with fixture-owned settings and a private stub token.
fn settings(fixture: &Fixture) -> String {
    let token = fixture.home.join(SENTINEL);
    fs::write(&token, "stub-token").unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let token_setting = EXAMPLE
        .lines()
        .find(|line| line.starts_with("token_file = "))
        .unwrap();
    EXAMPLE
        .replace(token_setting, &format!("token_file = {token:?}"))
        .replace("proxy_uid = 101", "proxy_uid = 4000000")
}

/// Probe the file used by owner serve, including the accepted pass role markers.
#[test]
fn owner_web_setup_checks_notice_destination_without_writing() {
    let fixture = Fixture::new();
    let config_root = fixture.root.path().join("selected-config");
    let config = config_root.join("plangraph");
    fs::create_dir_all(&config).unwrap();
    let env_file = fixture.root.path().join("selected.env");
    fs::write(
        &env_file,
        format!("XDG_CONFIG_HOME={}\n", config_root.display()),
    )
    .unwrap();
    let before_settings = settings(&fixture);
    let file = fixture.config.join("owner-web.toml");
    fs::write(&file, &before_settings).unwrap();
    check(&fixture, 1, "unknown: pass_dir is not set");

    let pass = fixture.home.join("fixture-pass");
    fs::write(
        &file,
        format!("pass_dir = {pass:?}\noverseer_role = \"fixture-overseer\"\n{before_settings}"),
    )
    .unwrap();
    check(
        &fixture,
        1,
        "unknown: pass_dir does not exist or cannot be read",
    );
    fs::write(&pass, "").unwrap();
    check(
        &fixture,
        1,
        "unknown: pass_dir does not exist or cannot be read",
    );
    fs::remove_file(&pass).unwrap();
    fs::create_dir(&pass).unwrap();
    check(&fixture, 1, "unknown: pass_dir has no known role");
    fs::write(pass.join("fixture-overseer.urgent"), "00:00 notice\n").unwrap();
    check(&fixture, 1, "unknown: pass_dir has no known role");
    fs::create_dir(pass.join("fixture-overseer.events")).unwrap();
    check(&fixture, 1, "unknown: ROLE.events cannot be appended to");
    fs::remove_dir(pass.join("fixture-overseer.events")).unwrap();
    fs::write(pass.join("writer.seen"), "0\n").unwrap();
    check(&fixture, 1, "unknown: overseer_role is not known");
    let mark = pass.join("fixture-overseer.seen");
    for text in ["", "not a count\n"] {
        fs::write(&mark, text).unwrap();
        check(
            &fixture,
            1,
            "unknown: ROLE.seen is empty, malformed or unreadable",
        );
    }
    fs::write(&mark, "0\n").unwrap();
    fs::File::open(&mark)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    drop(listening(&pass, "fixture-overseer"));
    check(
        &fixture,
        1,
        "unknown: last wait ended at 1970-01-01T00:00:00Z, none runs now",
    );
    fs::remove_file(mark).unwrap();
    let _wait = listening(&pass, "fixture-overseer");
    check(&fixture, 0, "ready");

    fs::rename(&file, config.join("owner-web.toml")).unwrap();
    let before = snapshot(fixture.root.path());
    let output = fixture
        .command(&["check", "--component", "pg-owner-web"], None)
        .env_remove("XDG_CONFIG_HOME")
        .env("PLANGRAPH_ENV_FILE", env_file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(
        output.stdout,
        row("ready", &config.join("owner-web.toml")).as_bytes()
    );
    assert_eq!(snapshot(fixture.root.path()), before);
}

/// Each unusable path prevents readiness on its own, with no changes made by the probe.
#[test]
fn owner_web_setup_checks_each_path_needed_for_notices() {
    for (name, reason) in [
        ("overseer.lock", "ROLE.lock is not usable"),
        (
            "overseer.urgent.plangraph-lock",
            "ROLE.urgent.plangraph-lock is not usable",
        ),
        (
            "overseer.events.plangraph-lock",
            "ROLE.events.plangraph-lock is not usable",
        ),
        ("overseer.events", "ROLE.events cannot be appended to"),
        ("overseer.urgent", "ROLE.urgent cannot be appended to"),
        ("overseer.urgent.taken", "ROLE.urgent.taken cannot be read"),
        ("overseer.seen", "ROLE.seen cannot be replaced"),
        (
            "owner-web.sent.json.plangraph-lock",
            "owner-web.sent.json.plangraph-lock is not usable",
        ),
        ("owner-web.sent.json", "owner-web.sent.json cannot be read"),
    ] {
        let fixture = Fixture::new();
        let pass = fixture.home.join("pass");
        fs::create_dir(&pass).unwrap();
        fs::write(
            fixture.config.join("owner-web.toml"),
            format!("pass_dir = {pass:?}\n{}", settings(&fixture)),
        )
        .unwrap();
        let broken = pass.join(name);
        let corrupt_ledger = name == "owner-web.sent.json";
        if corrupt_ledger {
            fs::write(&broken, "{").unwrap();
        } else {
            fs::create_dir(&broken).unwrap();
        }
        let expected = format!("unknown: {reason}");
        if name == "overseer.lock" {
            check(&fixture, 1, &expected);
            fs::remove_dir(&broken).unwrap();
            let _wait = listening(&pass, "overseer");
            check(&fixture, 0, "ready");
        } else {
            let _wait = listening(&pass, "overseer");
            check(&fixture, 1, &expected);
            if corrupt_ledger {
                fs::remove_file(&broken).unwrap();
            } else {
                fs::remove_dir(&broken).unwrap();
            }
            check(&fixture, 0, "ready");
        }
    }
}

/// The setup command applies the service's proxy identity check before reporting readiness.
#[test]
fn owner_web_setup_rejects_the_service_user_as_proxy() {
    let fixture = Fixture::new();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let text = settings(&fixture).replace("proxy_uid = 4000000", &format!("proxy_uid = {uid}"));
    fs::write(fixture.config.join("owner-web.toml"), text).unwrap();
    check(
        &fixture,
        2,
        "unknown: proxy_uid is the user of this service; name the user of the proxy",
    );
}

/// Probe directory search and append permissions without modifying the destination.
#[test]
fn owner_web_setup_checks_pass_permissions() {
    // SAFETY: geteuid has no preconditions. Root can bypass the fixture's permissions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let fixture = Fixture::new();
    let pass = fixture.home.join("pass");
    let events = pass.join("overseer.events");
    fs::create_dir(&pass).unwrap();
    fs::write(
        fixture.config.join("owner-web.toml"),
        format!("pass_dir = {pass:?}\n{}", settings(&fixture)),
    )
    .unwrap();
    let open = fs::metadata(&pass).unwrap().permissions();
    fs::set_permissions(&pass, fs::Permissions::from_mode(0o600)).unwrap();
    check(
        &fixture,
        1,
        "unknown: pass_dir does not exist or cannot be read",
    );
    fs::set_permissions(&pass, open.clone()).unwrap();
    fs::write(pass.join("overseer.seen"), "0\n").unwrap();
    fs::write(&events, "00:00 fixture event\n").unwrap();
    fs::set_permissions(&events, fs::Permissions::from_mode(0o400)).unwrap();
    check(&fixture, 1, "unknown: ROLE.events cannot be appended to");
    fs::set_permissions(&events, fs::Permissions::from_mode(0o600)).unwrap();
    let mut closed = open.clone();
    closed.set_readonly(true);
    fs::set_permissions(&pass, closed).unwrap();
    check(&fixture, 1, "unknown: pass_dir cannot be written");
    fs::set_permissions(&pass, open).unwrap();
    let _wait = listening(&pass, "overseer");
    check(&fixture, 0, "ready");
}

/// A settings error names the file or setting without quoting supplied values.
#[test]
fn owner_web_setup_reports_settings_errors_without_values() {
    let fixture = Fixture::new();
    let file = fixture.config.join("owner-web.toml");
    check(&fixture, 2, "unknown: cannot read owner-web.toml");
    fs::write(&file, format!("{SENTINEL} = 123\n{}", settings(&fixture))).unwrap();
    check(&fixture, 2, "unknown: owner-web.toml cannot be parsed");
    fs::write(
        &file,
        format!("pass_dir = \"{SENTINEL}\"\n{}", settings(&fixture)),
    )
    .unwrap();
    check(
        &fixture,
        2,
        "unknown: owner-web.toml: pass_dir is not usable",
    );
    fs::write(&file, settings(&fixture)).unwrap();
    fs::set_permissions(
        fixture.home.join(SENTINEL),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    check(
        &fixture,
        2,
        "unknown: the token file of owner-web.toml must belong to the user of the service, with mode 0600",
    );
}
