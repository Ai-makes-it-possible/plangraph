use super::{fs, snapshot, Fixture, SENTINEL};
use std::os::unix::fs::PermissionsExt;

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
        format!("pg-owner-web {expected}\n")
    );
    assert_eq!(snapshot(fixture.root.path()), before);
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
    check(&fixture, 1, "pass_dir is not set");

    let pass = fixture.home.join("fixture-pass");
    fs::write(
        &file,
        format!("pass_dir = {pass:?}\noverseer_role = \"fixture-overseer\"\n{before_settings}"),
    )
    .unwrap();
    check(&fixture, 1, "pass_dir does not exist or cannot be read");
    fs::write(&pass, "").unwrap();
    check(&fixture, 1, "pass_dir does not exist or cannot be read");
    fs::remove_file(&pass).unwrap();
    fs::create_dir(&pass).unwrap();
    check(&fixture, 1, "pass_dir has no known role");
    fs::write(pass.join("fixture-overseer.urgent"), "00:00 notice\n").unwrap();
    fs::create_dir(pass.join("fixture-overseer.events")).unwrap();
    check(&fixture, 1, "pass_dir has no known role");
    fs::write(pass.join("writer.seen"), "0\n").unwrap();
    check(&fixture, 1, "overseer_role is not known");
    fs::write(pass.join("fixture-overseer.seen"), "0\n").unwrap();
    check(&fixture, 1, "pass_dir cannot be written");
    fs::remove_dir(pass.join("fixture-overseer.events")).unwrap();
    check(&fixture, 0, "ready");

    fs::rename(&file, config.join("owner-web.toml")).unwrap();
    let output = fixture
        .command(&["check", "--component", "pg-owner-web"], None)
        .env_remove("XDG_CONFIG_HOME")
        .env("PLANGRAPH_ENV_FILE", env_file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, b"pg-owner-web ready\n");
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
        "proxy_uid is the user of this service; name the user of the proxy",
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
    check(&fixture, 1, "pass_dir does not exist or cannot be read");
    fs::set_permissions(&pass, open.clone()).unwrap();
    fs::write(pass.join("overseer.seen"), "0\n").unwrap();
    fs::write(&events, "00:00 fixture event\n").unwrap();
    fs::set_permissions(&events, fs::Permissions::from_mode(0o400)).unwrap();
    check(&fixture, 1, "pass_dir cannot be written");
    fs::set_permissions(&events, fs::Permissions::from_mode(0o600)).unwrap();
    let mut closed = open.clone();
    closed.set_readonly(true);
    fs::set_permissions(&pass, closed).unwrap();
    check(&fixture, 1, "pass_dir cannot be written");
    fs::set_permissions(&pass, open).unwrap();
    check(&fixture, 0, "ready");
}

/// A settings error names the file or setting without quoting supplied values.
#[test]
fn owner_web_setup_reports_settings_errors_without_values() {
    let fixture = Fixture::new();
    let file = fixture.config.join("owner-web.toml");
    check(&fixture, 2, "cannot read owner-web.toml");
    fs::write(&file, format!("{SENTINEL} = 123\n{}", settings(&fixture))).unwrap();
    check(&fixture, 2, "owner-web.toml cannot be parsed");
    fs::write(
        &file,
        format!("pass_dir = \"{SENTINEL}\"\n{}", settings(&fixture)),
    )
    .unwrap();
    check(&fixture, 2, "owner-web.toml: pass_dir is not usable");
    fs::write(&file, settings(&fixture)).unwrap();
    fs::set_permissions(
        fixture.home.join(SENTINEL),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    check(
        &fixture,
        2,
        "the token file of owner-web.toml must belong to the user of the service, with mode 0600",
    );
}
