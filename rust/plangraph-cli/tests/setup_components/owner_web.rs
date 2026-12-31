use super::{fs, snapshot, Fixture, SENTINEL};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

const CHECK: &[&str] = &["check", "--component", "pg-owner-web"];
const EXAMPLE: &str = include_str!("../../../../deploy/systemd/owner-web.toml.example");
const NO_LISTENER: &str = "pg-owner-web pass_dir has no waiting or previously seen role";
const UNKNOWN_OVERSEER: &str = "pg-owner-web overseer_role is unknown in pass_dir";
const READY: &str = "pg-owner-web notice delivery ready";

/// Check the exact diagnostics and ensure setup leaves the entire fixture untouched.
fn assert_check(fixture: &Fixture, command: &mut Command, code: i32, expected: &[&str]) {
    let before = snapshot(fixture.root.path());
    let output = command.output().unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(SENTINEL));
    }
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let rows = String::from_utf8(output.stdout).unwrap();
    assert_eq!(rows.lines().collect::<Vec<_>>(), expected);
    assert_eq!(snapshot(fixture.root.path()), before);
}

/// The owner write service check reports notice and storage readiness without writing.
#[test]
fn owner_web_setup_checks_notice_destination_without_writing() {
    let fixture = Fixture::new();
    let pass = fixture.home.join("fixture-pass");
    fs::create_dir(&pass).unwrap();
    let settings =
        format!("pass_dir = \"~/fixture-pass\"\noverseer_role = \"fixture-overseer\"\n{EXAMPLE}");
    fs::write(fixture.config.join("owner-web.toml"), settings).unwrap();
    let check = |code, expected: &[&str]| {
        assert_check(&fixture, &mut fixture.command(CHECK, None), code, expected);
    };

    check(1, &[NO_LISTENER, UNKNOWN_OVERSEER]);
    fs::write(pass.join("writer.seen"), "").unwrap();
    fs::write(pass.join("fixture-overseer.seen"), "").unwrap();
    check(1, &[NO_LISTENER, UNKNOWN_OVERSEER]);

    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(pass.join("writer.events"))
        .unwrap()
        .write_all(b"00:00 fixture event\n")
        .unwrap();
    fs::write(pass.join("writer.seen"), "1\n").unwrap();
    check(1, &[UNKNOWN_OVERSEER]);
    fs::write(pass.join("fixture-overseer.seen"), "0\n").unwrap();
    check(1, &[UNKNOWN_OVERSEER]);
    let lock = fs::File::create(pass.join("fixture-overseer.lock")).unwrap();
    lock.try_lock().unwrap();
    check(0, &[READY]);

    for (obstruction, diagnostic) in [
        (
            "fixture-overseer.events.plangraph-lock",
            "pg-owner-web overseer_role has no writable notice destination in pass_dir",
        ),
        (
            "owner-web.sent.json.plangraph-lock",
            "pg-owner-web notice delivery state is unusable",
        ),
    ] {
        let lock = pass.join(obstruction);
        fs::create_dir(&lock).unwrap();
        check(1, &[diagnostic]);
        fs::remove_dir(lock).unwrap();
        check(0, &[READY]);
    }

    let state_parent = fixture.home.join(".local/state");
    fs::create_dir_all(&state_parent).unwrap();
    let state = state_parent.join("plangraph");
    fs::write(&state, "fixture obstruction\n").unwrap();
    check(1, &["pg-owner-web notice delivery state is unusable"]);
    fs::write(
        pass.join("owner-web.sent.json"),
        r#"{"since":"2000-01-01T00:00:00Z","sent":{}}"#,
    )
    .unwrap();
    check(0, &[READY]);
    fs::remove_file(state).unwrap();
    check(0, &[READY]);
}

/// Missing settings request setup input while malformed or unreadable settings are refused.
#[test]
fn owner_web_setup_distinguishes_missing_malformed_and_unreadable_settings() {
    let fixture = Fixture::new();
    let settings = fixture.config.join("owner-web.toml");
    let check = |code, expected| {
        assert_check(
            &fixture,
            &mut fixture.command(CHECK, None),
            code,
            &[expected],
        );
    };

    check(1, "pg-owner-web owner-web.toml is missing");
    fs::write(&settings, format!("{SENTINEL} = [\n{EXAMPLE}")).unwrap();
    check(2, "pg-owner-web owner-web.toml cannot be parsed");
    fs::remove_file(&settings).unwrap();
    fs::create_dir(settings).unwrap();
    check(2, "pg-owner-web cannot read owner-web.toml");
}

/// Setup reads the XDG root selected by the same merged environment as owner serve.
#[test]
fn owner_web_setup_uses_config_from_the_environment_file() {
    let fixture = Fixture::new();
    let config = fixture.root.path().join("other-config");
    fs::create_dir_all(config.join("plangraph")).unwrap();
    let env = fixture.root.path().join("fixture.env");
    fs::write(&env, format!("XDG_CONFIG_HOME={}\n", config.display())).unwrap();
    fs::write(config.join("plangraph/owner-web.toml"), EXAMPLE).unwrap();
    let mut command = fixture.command(CHECK, None);
    command
        .env_remove("XDG_CONFIG_HOME")
        .env("PLANGRAPH_ENV_FILE", env);
    assert_check(&fixture, &mut command, 1, &[NO_LISTENER, UNKNOWN_OVERSEER]);
}

/// An explicit settings file takes precedence over the installed owner settings.
#[test]
fn owner_web_setup_uses_an_explicit_config_override() {
    let fixture = Fixture::new();
    fs::write(
        fixture.config.join("owner-web.toml"),
        format!("{SENTINEL} = [\n"),
    )
    .unwrap();
    let pass = fixture.home.join("fixture-pass");
    fs::create_dir(&pass).unwrap();
    fs::write(pass.join("overseer.seen"), "0\n").unwrap();
    let lock = fs::File::create(pass.join("overseer.lock")).unwrap();
    lock.try_lock().unwrap();
    let settings = fixture.config.join("explicit.toml");
    fs::write(
        &settings,
        format!("pass_dir = \"~/fixture-pass\"\n{EXAMPLE}"),
    )
    .unwrap();
    let mut command = fixture.command(CHECK, None);
    command.env("PLANGRAPH_OWNER_WEB_CONFIG", settings);
    assert_check(&fixture, &mut command, 0, &[READY]);
}
