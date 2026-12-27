use super::*;

/// A follower uses the staged candidate's schema only after the exact canary receipt arrives.
#[test]
fn timer_installs_future_manifest_with_staged_candidate() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    fs::write(
        fixture.home.join(".config/plangraph/host-roles"),
        "keeper\n",
    )
    .unwrap();
    fs::write(
        fixture.home.join(".config/plangraph/throughput.env"),
        "PLANGRAPH_THROUGHPUT_REPO=fixture/repo\n",
    )
    .unwrap();
    fixture.configure("second", "first");
    let held = fixture.run();
    assert!(held.status.success(), "{held:?}");
    assert!(String::from_utf8_lossy(&held.stdout).contains("waiting for the canary receipt"));
    assert!(!fixture.home.join("candidate-builds").exists());
    let shared = fixture.shared.join("example~fixture");
    fs::write(
        shared.join(format!("{}.first.good", fixture.tip)),
        &fixture.tip,
    )
    .unwrap();
    let preview = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout)
        .contains("candidate planning and hook verification require staged artifacts"));
    assert!(String::from_utf8_lossy(&preview.stdout)
        .contains("PLAN refresh-settings prepare five-numbers.env"));
    assert!(!fixture
        .home
        .join(".config/plangraph/five-numbers.env")
        .exists());
    assert!(!fixture.home.join("candidate-builds").exists());
    let applied = fixture.run();
    assert!(applied.status.success(), "{applied:?}");
    assert!(String::from_utf8_lossy(&applied.stdout).contains("RELEASE HANDOFF v1"));
    assert!(shared
        .join(format!("{}.second.good", fixture.tip))
        .is_file());
    assert!(fixture
        .home
        .join(".config/systemd/user/handoff-fixture.service")
        .is_file());
    let repeat = fixture.run();
    assert!(repeat.status.success(), "{repeat:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join("candidate-builds")).unwrap(),
        "build\n"
    );
    let state = fixture.home.join(".local/state/plangraph");
    let journal = state.join("rollout-restore.json");
    // The direct installer reads this fixture as private JSON.
    pg_worker_core::executable_test_support::write_executable_with_mode(
        fixture.home.join(".config/plangraph/host-sync.json"),
        fs::read(&fixture.config).unwrap(),
        0o600,
    );
    fs::write(
        &journal,
        json!({
            "path":journal,"repo":fixture.repo,"base":fixture.base,"sha":fixture.tip,
            "files":[],"reload":false
        })
        .to_string(),
    )
    .unwrap();
    let direct = fixture.command(&[
        "host-sync",
        "--install-release",
        fixture.repo.to_str().unwrap(),
    ]);
    assert!(direct.status.success(), "{direct:?}");
    assert!(!journal.exists());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
}

/// A manual refresh uses the same staged CLI before advancing main.
#[test]
fn refresh_uses_staged_candidate_to_plan_units() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    let home = fixture.temp.path().join("linked-home");
    std::os::unix::fs::symlink(&fixture.home, &home).unwrap();
    fixture.home = home;
    let refreshed = fixture.command(&[
        "host-sync",
        "--refresh-main",
        fixture.repo.to_str().unwrap(),
    ]);
    assert!(refreshed.status.success(), "{refreshed:?}");
    assert!(String::from_utf8_lossy(&refreshed.stdout).contains("RELEASE HANDOFF v1"));
    assert!(fixture.home.join(super::hooks::PATH).is_file());
    assert!(fixture
        .home
        .join(".config/systemd/user/handoff-fixture.service")
        .is_file());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
}

/// A staged successor supplied by the producer uses its own manifest parser on the consumer.
#[test]
fn timer_stages_future_manifest_from_build_host() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    super::hooks::use_build_host(&fixture);
    write_executable(
        fixture.tools.join("cargo"),
        "#!/bin/sh\nprintf 'unexpected local cargo\n' >&2\nexit 19\n",
    );
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("RELEASE HANDOFF v1"));
    assert!(fixture.home.join(super::hooks::PATH).is_file());
    assert_eq!(
        fs::read_to_string(fixture.home.join("candidate-builds")).unwrap(),
        "build\n"
    );
}

/// Both entry points reject a staged but invalid unit plan before replacing the existing release.
#[test]
fn staged_candidate_refuses_bad_plan_before_activation() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    let manifest = fixture.repo.join("deploy/manifest.toml");
    let bad = fs::read_to_string(&manifest)
        .unwrap()
        .replace("[\"handoff-fixture.service\"]", "[\"absent.service\"]");
    fs::write(&manifest, bad).unwrap();
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "invalid candidate unit",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
    for output in [
        fixture.run(),
        fixture.command(&[
            "host-sync",
            "--refresh-main",
            fixture.repo.to_str().unwrap(),
        ]),
    ] {
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("absent.service"),
            "{output:?}"
        );
    }
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
    assert!(!fixture.home.join(super::hooks::PATH).exists());
    assert!(!fixture.home.join(".local/bin/plangraph").exists());
}

/// Offer a minimal future release with a real candidate CLI and a manifest extension.
fn candidate_cli(fixture: &mut Fixture) {
    candidate_cli_with_hook(fixture, "plangraph");
}

/// The same release with its registered Claude hook run from the program `hook_bin`.
pub(super) fn candidate_cli_with_hook(fixture: &mut Fixture, hook_bin: &str) {
    super::manifest_units::write_systemctl(fixture);
    let roles = fixture.home.join(".config/plangraph/host-roles");
    fs::create_dir_all(roles.parent().unwrap()).unwrap();
    fs::write(roles, "worker\n").unwrap();
    fs::write(fixture.home.join(".config/plangraph/handoff.json"), "{}\n").unwrap();
    super::unit_regressions::release_units(
        fixture,
        r#"
[[unit]]
name = "handoff-fixture"
files = ["handoff-fixture.service"]
hosts = ["all"]
config_files = ["handoff.json"]
first_run = "fixture starts"
"#,
        &["handoff-fixture.service"],
    );
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    fs::create_dir_all(fixture.repo.join(".claude")).unwrap();
    fs::write(fixture.repo.join(".claude/settings.json"), json!({"hooks": {"PreToolUse": [{"hooks":[
        {"type":"command", "command":format!(r#"sh -c 'exec "$1" example' _ "$HOME/{}""#, super::hooks::PATH)}
    ]}]}}).to_string()).unwrap();
    let manifest = fixture.repo.join("deploy/manifest.toml");
    let contents = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, format!("{contents}\n[[binary]]\npackage = \"plangraph-cli\"\nbin = \"{hook_bin}\"\nhosts = [\"all\"]\nfirst_run = \"fixture starts\"\ninstall_paths = [{{ path = \"~/{}\", hosts = [\"all\"] }}]\n
[[setup_component]]
name = \"telemetry\"
selector = {{ platform = \"linux\", roles = [\"keeper\"] }}
[setup_component.kind]
type = \"telemetry\"
", super::hooks::PATH)).unwrap();
    fs::write(
        fixture.repo.join("rust/Cargo.toml"),
        "[workspace]\nmembers = [\"plangraph-cli\"]\n",
    )
    .unwrap();
    fs::create_dir(fixture.repo.join("rust/plangraph-cli")).unwrap();
    fs::write(
        fixture.repo.join("rust/plangraph-cli/Cargo.toml"),
        "[package]\nname = \"plangraph-cli\"\n[package.metadata.plangraph]\nhost-binaries = [\"plangraph\", \"pg-spawnd\"]\n",
    )
    .unwrap();
    Fixture::git_at(&fixture.repo, &["add", "rust", "deploy", ".claude"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "candidate CLI",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
    let cli = fixture.home.join("candidate-cli");
    let stripped = Command::new("strip")
        .arg("-o")
        .arg(&cli)
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(stripped.status.success(), "{stripped:?}");
    write_executable(
        fixture.tools.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{"packages":[{"name":"plangraph-cli","metadata":{"plangraph":{"host-binaries":["plangraph","pg-spawnd"]}},"targets":[{"name":"plangraph","kind":["bin"]},{"name":"pg-spawnd","kind":["bin"]}]}]}\n'
else
  mkdir -p "$CARGO_TARGET_DIR/release"
  /usr/bin/ln -f "$HOME/candidate-cli" "$CARGO_TARGET_DIR/release/plangraph"
  /usr/bin/cp "$HOME/controller-release/pg-spawnd" "$CARGO_TARGET_DIR/release/pg-spawnd"
  printf 'build\n' >> "$HOME/candidate-builds"
fi
"#,
    );
}

/// The systemd command loads the default policy and waits for the exact canary receipt.
#[test]
fn timer_waits_for_exact_canary_receipt_on_each_follower() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-host-sync.service");
    let command: Vec<_> = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .unwrap()
        .split_whitespace()
        .skip(1)
        .collect();
    assert_eq!(command, ["host-sync", "run"]);

    for host in ["second", "third"] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        fixture.configure(host, "first");
        let policy = fixture.home.join(".config/plangraph/host-sync.json");
        fs::create_dir_all(policy.parent().unwrap()).unwrap();
        fs::rename(&fixture.config, policy).unwrap();
        let fleet = fixture.shared.join("example~fixture");
        fs::create_dir_all(&fleet).unwrap();
        let current = fleet.join(format!("{}.first.good", fixture.tip));
        fs::write(
            fleet.join(format!("{}.first.good", fixture.base)),
            &fixture.base,
        )
        .unwrap();
        for contents in [None, Some(&fixture.base)] {
            if let Some(contents) = contents {
                fs::write(&current, contents).unwrap();
            }
            let output = fixture.command(&command);
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("waiting for the canary receipt"),
                "{output:?}"
            );
            assert_eq!(
                Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
                fixture.base
            );
            assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
        }
        fs::write(&current, &fixture.tip).unwrap();
        let output = fixture.command(&command);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.tip
        );
        assert!(fleet.join(format!("{}.{host}.good", fixture.tip)).is_file());
    }
}

/// Remove the canary setting from the fixture's policy.
fn drop_canary(fixture: &Fixture) {
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy.as_object_mut().unwrap().remove("canary");
    fs::write(&fixture.config, policy.to_string()).unwrap();
}

/// A held inbox lock is a wait: the refusal keeps its error and status.
#[test]
fn a_busy_inbox_during_the_canary_refusal_reports_a_wait() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    drop_canary(&fixture);
    // The first refusal creates the inbox whose lock the second one meets.
    assert_eq!(fixture.run().status.code(), Some(1));
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(
            fixture
                .home
                .join(".local/state/plangraph/oversight/inbox.plangraph-lock"),
        )
        .unwrap();
    lock.lock().unwrap();
    let before = super::review::open_findings(&fixture);

    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("host-sync.json has no canary"), "{stderr}");
    assert!(stderr.contains("WAIT host-sync inbox: busy"), "{stderr}");
    assert!(!stderr.contains("FAIL host-sync inbox"), "{stderr}");
    assert_eq!(super::review::open_findings(&fixture), before);
    assert!(!fixture.shared.join("example~fixture").exists());

    // A policy that cannot be read is refused on its own path, with the same wait.
    fs::write(&fixture.config, "{").unwrap();
    let unread = fixture.run();
    assert_eq!(unread.status.code(), Some(1), "{unread:?}");
    let stderr = String::from_utf8_lossy(&unread.stderr);
    assert!(stderr.contains("FAIL host-sync configuration"), "{stderr}");
    assert!(stderr.contains("WAIT host-sync inbox: busy"), "{stderr}");
    assert!(!stderr.contains("FAIL host-sync inbox"), "{stderr}");
}

/// A policy without a canary is refused with the setting to add, before anything changes.
#[test]
fn a_missing_canary_setting_is_refused_with_its_remedy() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    drop_canary(&fixture);

    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("host-sync.json has no canary"), "{stderr}");
    assert!(stderr.contains("set \"canary\""), "{stderr}");
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
    assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
    assert!(!fixture.shared.join("example~fixture").exists());
}
