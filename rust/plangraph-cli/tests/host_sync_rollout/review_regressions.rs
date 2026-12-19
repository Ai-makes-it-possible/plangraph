use super::*;
use std::io::Write;
use std::process::Stdio;

/// Land a fixture revision and return the receiving checkout to its prior release.
pub(super) fn amend(fixture: &mut Fixture, edit: impl FnOnce(&Path)) {
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    edit(&fixture.repo);
    Fixture::git_at(&fixture.repo, &["add", "."]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "review fixture",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(
        &fixture.temp.path().join("origin"),
        &["fetch", "../repo", "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
}

/// A selected md-sync service installs and enables the tracked timer after health.
#[test]
fn md_sync_rollout_installs_its_periodic_trigger_and_fetches_repos() {
    let mut fixture = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/systemd");
    amend(&mut fixture, |repo| {
        let deploy = repo.join("deploy");
        fs::write(deploy.join("manifest.toml"), "[[unit]]\nname='md-sync'\nfiles=['plangraph-md-sync.service','plangraph-md-sync.timer']\nenable='plangraph-md-sync.timer'\nenable_on_install=true\nhosts=['keeper']\nfirst_run='check'\n").unwrap();
        for name in ["plangraph-md-sync.service", "plangraph-md-sync.timer"] {
            fs::write(
                deploy.join("systemd").join(name),
                fs::read(source.join(name)).unwrap(),
            )
            .unwrap();
        }
    });
    set_units(&fixture, &["plangraph-md-sync.service"]);
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"\n",
    );
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let units = fixture.home.join(".config/systemd/user");
    let timer = fs::read_to_string(units.join("plangraph-md-sync.timer")).unwrap();
    assert!(timer.contains("OnUnitInactiveSec=10min") && timer.contains("WantedBy=timers.target"));
    let service = fs::read_to_string(units.join("plangraph-md-sync.service")).unwrap();
    assert!(service
        .lines()
        .any(|line| line.starts_with("ExecStartPre=-")
            && line.contains("tools/fetch_keeper_repos.py")
            && line.contains("keeper.json")));
    assert!(fs::read_to_string(fixture.home.join("systemctl.log"))
        .unwrap()
        .contains("--user enable --now plangraph-md-sync.timer"));
}

/// Change release-managed unit selections while retaining the fixture probes.
fn set_units(fixture: &Fixture, units: &[&str]) {
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["units"] = json!(units);
    fs::write(&fixture.config, config.to_string()).unwrap();
}

/// A partial copy before daemon-reload does not leave an unloaded unit or pending journal.
#[test]
fn rollback_retires_journal_when_unit_install_stops_before_reload() {
    let mut fixture = Fixture::new();
    amend(&mut fixture, |repo| {
        let manifest = repo.join("deploy/manifest.toml");
        let mut contents = fs::read_to_string(&manifest).unwrap();
        contents.push_str("\n[[unit]]\nname='missing'\nfiles=['missing.service']\nhosts=['all']\nfirst_run='check'\n");
        fs::write(manifest, contents).unwrap();
    });
    set_units(&fixture, &["fixture.service", "missing.service"]);
    write_executable(fixture.tools.join("systemctl"), "#!/bin/sh\nif [ \"$2\" = stop ] && [ ! -e \"$HOME/reloaded\" ]; then echo 'unit not loaded' >&2; exit 5; fi\nif [ \"$2\" = daemon-reload ]; then : > \"$HOME/reloaded\"; fi\n");
    let result = fixture.run();
    assert_eq!(result.status.code(), Some(1));
    assert!(
        !fixture
            .home
            .join(".local/state/plangraph/rollout-restore.json")
            .exists(),
        "{result:?}"
    );
    assert!(!fixture
        .home
        .join(".config/systemd/user/fixture.service")
        .exists());
}

/// Roots containing whitespace or quotes cannot become unquoted systemd argv.
#[test]
fn checkout_paths_that_split_systemd_words_are_refused() {
    let mut fixture = Fixture::new();
    amend(&mut fixture, |repo| {
        fs::write(
            repo.join("deploy/systemd/fixture.service"),
            "WorkingDirectory=%h/code/plangraph\n",
        )
        .unwrap()
    });
    let renamed = fixture.temp.path().join("spaced path's checkout");
    fs::rename(&fixture.repo, &renamed).unwrap();
    fixture.repo = renamed;
    fixture.configure("first", "first");
    let result = fixture.run();
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("path cannot be represented in a systemd unit"),
        "{result:?}"
    );
}

/// Dirty or absent deployment manifests cannot change the installed inventory.
#[test]
fn release_readback_uses_the_committed_inventory() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    assert!(fixture.run().status.success());
    let manifest = fixture.repo.join("deploy/manifest.toml");
    fs::write(
        &manifest,
        "[[binary]]\npackage='fixture'\nbin='missing-bin'\nhosts=['all']\nfirst_run='check'\n",
    )
    .unwrap();
    let check = || {
        fixture.command(&[
            "host-sync",
            "--check-release",
            fixture.repo.to_str().unwrap(),
            &fixture.tip,
        ])
    };
    let dirty = check();
    assert!(dirty.status.success(), "{dirty:?}");
    fs::remove_file(manifest).unwrap();
    let missing = check();
    assert!(missing.status.success(), "{missing:?}");
}

/// Each host role file selects the committed binaries required by that role.
#[test]
fn receipt_validation_uses_each_host_role_file() {
    for role in ["worker", "wsl", "keeper"] {
        let mut fixture = Fixture::new();
        amend(&mut fixture, |repo| {
            let manifest = repo.join("deploy/manifest.toml");
            let mut text = fs::read_to_string(&manifest).unwrap();
            text.push_str(&format!("\n[[binary]]\npackage='fixture'\nbin='{role}-extra'\nhosts=['{role}']\nfirst_run='check'\n"));
            fs::write(manifest, text).unwrap();
        });
        let result = fixture.run();
        assert!(result.status.success(), "{result:?}");
        let config = fixture.home.join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("host-roles"), role).unwrap();
        fs::write(
            fixture.repo.join("deploy/manifest.toml"),
            "# cannot hide deployed tools\n",
        )
        .unwrap();
        let result = fixture.command(&[
            "host-sync",
            "--check-release",
            fixture.repo.to_str().unwrap(),
            &fixture.tip,
        ]);
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains(&format!("lacks deployed binary fixture/{role}-extra")),
            "{result:?}"
        );
    }
}

/// Legacy activation requires a legacy journal and the exact backed-up supervisor.
#[cfg(target_os = "linux")]
#[test]
fn candidate_binds_legacy_journals_to_the_previous_supervisor_once() {
    use pg_worker_core::executable_test_support::write_private_executable;
    use std::io::Seek;

    let mut fixture = Fixture::new();
    amend(&mut fixture, |repo| {
        let deploy = repo.join("deploy");
        fs::write(deploy.join("manifest.toml"), "[[unit]]\nname='fixture'\nfiles=['fixture.service', 'fixture.timer']\nhosts=['all']\nfirst_run='check'\n").unwrap();
        fs::write(
            deploy.join("systemd/fixture.timer"),
            "[Timer]\nOnBootSec=1min\n",
        )
        .unwrap();
    });
    assert!(fixture.run().status.success());
    let units = fixture.home.join(".config/systemd/user");
    let timer = units.join("fixture.timer");
    if timer.exists() {
        fs::remove_file(&timer).unwrap();
    }
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$HOME/systemctl.log\"\n",
    );
    let state = fixture.home.join(".local/state/plangraph");
    let journal = state.join("rollout-restore.json");
    let lock = fs::File::open(state.join("host-rollout.plangraph-lock")).unwrap();
    lock.lock().unwrap();
    let backup = state.join("previous-cli");
    let config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    let activate = |config: &Value| {
        let mut stdin = tempfile::tempfile().unwrap();
        write!(stdin, "{}", json!({"sha": fixture.tip, "config": config})).unwrap();
        stdin.rewind().unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["host-sync", "--activate-candidate"])
            .env_clear()
            .env("HOME", &fixture.home)
            .env("PATH", &fixture.tools)
            .current_dir(&fixture.repo)
            .stdin(stdin)
            .output()
            .unwrap();
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    for (parent, matches) in [
        (fixture.tools.join("git"), false),
        (std::env::current_exe().unwrap(), true),
    ] {
        write_private_executable(&backup, fs::read(parent).unwrap());
        for (units_changed, admit) in [(Some(true), matches), (Some(false), matches), (None, false)]
        {
            let reload = units_changed.unwrap_or(true);
            let mut config = config.clone();
            let mut files =
                vec![json!({"target": fixture.home.join(".local/bin/plangraph"), "copy": backup})];
            if reload {
                files.push(json!({"target": units.join("fixture.service"), "copy": null}));
            } else {
                config["units"] = json!([]);
            }
            let mut before = json!({
                "path": journal, "repo": fixture.repo.canonicalize().unwrap(),
                "base": fixture.base, "sha": fixture.tip, "reload": reload, "files": files
            });
            if let Some(changed) = units_changed {
                before["units_changed"] = json!(changed);
            }
            fs::write(&journal, before.to_string()).unwrap();
            let reply = activate(&config);
            let saved: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
            if admit {
                assert_eq!(
                    reply["Ok"]["head"], fixture.tip,
                    "{units_changed:?}: {reply}"
                );
                assert_eq!(saved["units_changed"], before["units_changed"]);
                assert!(
                    !timer.exists(),
                    "only the upgraded supervisor can roll back a timer"
                );
            } else {
                assert_eq!(
                    saved, before,
                    "{units_changed:?}, matching parent {matches}"
                );
            }
            let denied = if admit { activate(&config) } else { reply };
            assert_eq!(denied["Err"]["step"], "candidate-activation", "{denied}");
            assert!(
                denied["Err"]["error"]
                    .as_str()
                    .unwrap()
                    .contains("not authorized"),
                "{denied}"
            );
        }
    }
    assert!(!fs::read_to_string(fixture.home.join("systemctl.log"))
        .unwrap()
        .contains("--user enable"));
}

/// A public stdin invocation alone cannot authorize another unit activation.
#[test]
fn candidate_rejects_an_unbound_activation_request() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    assert!(fixture.run().status.success());
    let journal = fixture
        .home
        .join(".local/state/plangraph/rollout-restore.json");
    let supervisor = fs::File::open(journal.with_file_name("host-rollout.plangraph-lock")).unwrap();
    supervisor.lock().unwrap();
    fs::write(
        &journal,
        json!({"path": journal, "repo": fixture.repo.canonicalize().unwrap(),
        "base": fixture.base, "sha": fixture.tip, "files": [], "reload": true})
        .to_string(),
    )
    .unwrap();
    let config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_plangraph"));
    cmd.env_clear()
        .env("HOME", &fixture.home)
        .env("PATH", &fixture.tools)
        .args(["host-sync", "--activate-candidate"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    write!(stdin, "{}", json!({"sha": fixture.tip, "config": config})).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["Err"]["step"], "candidate-activation", "{reply}");
    assert!(
        reply["Err"]["error"]
            .as_str()
            .unwrap()
            .contains("not authorized"),
        "{reply}"
    );
}

/// The effective env assignment is prefixed while program arguments stay literal.
#[test]
fn spawn_prefixes_only_the_effective_env_assignment() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    std::os::unix::fs::symlink("/usr/bin/env", fixture.tools.join("env")).unwrap();
    write_executable(fixture.tools.join("fixture-spawn"), "#!/bin/sh\n[ \"$PYTHONPATH\" = \"$PWD/src:/second\" ] && [ \"$1\" = 'PYTHONPATH=argument' ]\n");
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["spawn"] = json!([
        "env",
        "PYTHONPATH=/first",
        "PYTHONPATH=/second",
        "fixture-spawn",
        "PYTHONPATH=argument",
        "--dry-run"
    ]);
    fs::write(&fixture.config, config.to_string()).unwrap();
    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
}

/// Both Git index flags can hide a local modification from porcelain status.
#[test]
fn checkout_refuses_paths_hidden_by_index_flags() {
    for flag in ["--skip-worktree", "--assume-unchanged"] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        Fixture::git_at(&fixture.repo, &["update-index", flag, "rust/source"]);
        fs::write(fixture.repo.join("rust/source"), "hidden local bytes").unwrap();
        assert!(Fixture::git_at(&fixture.repo, &["status", "--porcelain"]).is_empty());
        let result = fixture.run();
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("hidden Git index flags"),
            "{result:?}"
        );
        assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
    }
}

/// A candidate readback failure leaves already-running units uninterrupted.
#[test]
fn readback_failure_does_not_restart_services() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let unit_dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).unwrap();
    fs::write(unit_dir.join("fixture.service"), "previous unit").unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        "#!/bin/sh\nif [ \"$2\" = restart ]; then echo restart >> \"$HOME/restarts\"; fi\n",
    );
    let stamp = fixture
        .home
        .join(".local/state/plangraph/release-built-tree");
    let original = fixture.tools.join("git-original");
    fs::rename(fixture.tools.join("git"), &original).unwrap();
    write_executable(fixture.tools.join("git"), format!("#!/bin/sh\nif [ \"$1\" = ls-tree ] && [ -f '{}' ]; then\n   if [ ! -f \"$HOME/stamp-moved\" ]; then echo bad > '{}'; : > \"$HOME/stamp-moved\"; fi\nfi\nexec /usr/bin/git \"$@\"\n", stamp.display(), stamp.display()));
    let result = fixture.run();
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(" readback:"),
        "{result:?}"
    );
    assert!(!fixture.home.join("restarts").exists());
}
