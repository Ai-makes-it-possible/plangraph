//! The coverage gate: a unit file under `deploy/` or a binary target of a workspace crate that
//! `deploy/manifest.toml` does not name fails here, in the existing `cargo test` job.
#[path = "../../test_support/cargo_manifest.rs"]
mod cargo_manifest;

use plangraph_cli::deploy_manifest::{scan, Manifest};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn repo() -> PathBuf {
    cargo_manifest::manifest_dir()
        .join("../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn claude_hook_paths_are_deployed_on_every_host() {
    let repo = repo();
    let mut manifest = Manifest::load_from_repo(&repo).unwrap();
    let settings = std::fs::read_to_string(repo.join(".claude/settings.json")).unwrap();
    let hooks = manifest.claude_hook_binaries(&settings).unwrap();
    let path = "~/.local/share/plangraph/hooks/pg-hook";
    assert_eq!(hooks.get(path), Some(&("pg-hook", "pg-hook")));
    manifest
        .binary
        .iter_mut()
        .find(|entry| entry.bin == "pg-hook")
        .unwrap()
        .install_paths
        .retain(|entry| entry.path != path);
    let error = manifest.claude_hook_binaries(&settings).unwrap_err();
    assert!(error.contains(path), "{error}");
}

#[test]
fn deploy_manifest_names_every_unit_file_and_binary_target() {
    let repo = repo();
    let manifest = Manifest::load_from_repo(&repo).unwrap();
    let problems = manifest.coverage(
        &scan::unit_files(&repo).unwrap(),
        &scan::bin_targets(&repo).unwrap(),
    );
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Refuse the retired landing-train timer even if both unit files are present again.
#[test]
fn deploy_manifest_rejects_reintroduced_landing_train_units() {
    let manifest = Manifest::parse(
        "[[unit]]\nname='pg-land-train-tick'\nfiles=['pg-land-train-tick.service','pg-land-train-tick.timer']\nhosts=['keeper']\nfirst_run='old tick'",
    ).unwrap();
    let units = [
        "systemd/pg-land-train-tick.service",
        "systemd/pg-land-train-tick.timer",
    ]
    .map(str::to_owned)
    .into();
    let problems = manifest.coverage(&units, &BTreeSet::new());
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("retired") && problem.contains("pg-land-train-tick")),
        "{problems:?}"
    );
}

#[test]
fn deploy_manifest_declares_every_path_a_unit_runs_a_binary_from_every_env_file_and_every_installer(
) {
    let repo = repo();
    let manifest = Manifest::load_from_repo(&repo).unwrap();
    let units = scan::unit_files(&repo).unwrap();
    let mut problems = manifest.consumer_problems(&scan::consumers(&repo, &units).unwrap());
    problems.extend(manifest.env_problems(&scan::unit_env_files(&repo, &units).unwrap()));
    problems.extend(manifest.installer_problems(&repo, &units));
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// The user timer starts the installed sampler on every role and retains completion notices.
#[test]
fn disk_pressure_manifest_matches_installed_binary_and_user_timer() {
    let repo = repo();
    let service =
        std::fs::read_to_string(repo.join("deploy/systemd/pg-disk-pressure.service")).unwrap();
    assert!(service.lines().any(|line| line == "LogLevelMax=notice"));
    assert!(service.lines().any(|line| line == "SyslogLevel=notice"));
    let manifest = Manifest::load_from_repo(&repo).unwrap();
    let family = manifest
        .unit
        .iter()
        .find(|unit| unit.name == "pg-disk-pressure")
        .unwrap();
    assert_eq!(family.scope, plangraph_cli::deploy_manifest::Scope::User);
    assert_eq!(family.hosts, ["all"]);
    assert_eq!(
        family.installed_enable_unit().unwrap(),
        "pg-disk-pressure.timer"
    );
    let units = family
        .files
        .iter()
        .map(|name| format!("systemd/{name}"))
        .collect();
    let consumers = scan::consumers(&repo, &units).unwrap();
    assert!(manifest.consumer_problems(&consumers).is_empty());
    assert!(manifest
        .env_problems(&scan::unit_env_files(&repo, &units).unwrap())
        .is_empty());
    assert!(consumers
        .iter()
        .any(|consumer| consumer.bin == "pg-disk-hygiene"
            && consumer.path == "~/.local/bin/pg-disk-hygiene"));
}

#[test]
fn deploy_manifest_scan_sees_the_known_targets() {
    let repo = repo();
    let units = scan::unit_files(&repo).unwrap();
    assert!(
        units.contains("systemd/pg-feeder.timer")
            && units.contains("systemd/pg-host-ssh-link@.service")
            && units.contains("pganchor/pganchor.socket")
    );
    assert!(!units.iter().any(|u| u.ends_with(".example")));
    let bins = scan::bin_targets(&repo).unwrap();
    for (package, bin) in [
        ("pg-spawnd", "pg-spawnd"),
        ("plangraph-cli", "plangraph"),
        ("plangraph-cli", "host-sync"),
        ("pg-worker-core", "pg-disk-hygiene"),
        ("pg-hook", "commit-msg"),
    ] {
        assert!(
            bins.contains(&(package.into(), bin.into())),
            "{package}/{bin} not found in {bins:?}"
        );
    }
}

/// A tracked unit of each deployed type must appear in the manifest.
#[test]
fn deploy_manifest_rejects_unlisted_tracked_units_of_each_type() {
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(repo)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["init", "--quiet"]);
    std::fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
    let names = [
        "fixture.service",
        "fixture.timer",
        "fixture.socket",
        "fixture.target",
        "fixture.mount",
        "fixture.path",
    ];
    for name in names {
        std::fs::write(repo.join("deploy/systemd").join(name), "").unwrap();
    }
    git(&["add", "--", "deploy"]);

    let units = scan::unit_files(repo).unwrap();
    let problems = Manifest::parse("")
        .unwrap()
        .coverage(&units, &BTreeSet::new());
    assert_eq!(problems.len(), names.len(), "{problems:?}");
    for name in names {
        let path = format!("deploy/systemd/{name}");
        assert!(
            problems.iter().any(|problem| problem.contains(&path)),
            "{path}: {problems:?}"
        );
    }

    std::fs::remove_file(repo.join("deploy/systemd/fixture.mount")).unwrap();
    let error = scan::unit_files(repo).unwrap_err();
    assert!(
        error.contains("fixture.mount") && error.contains("tracked but missing"),
        "{error}"
    );
}

/// Start recovery after the daemon and capture handoffs before it stops.
#[test]
fn fleet_lifecycle_unit_tracks_the_daemon() {
    let repo = repo();
    let unit =
        std::fs::read_to_string(repo.join("deploy/systemd/pg-fleet-lifecycle.service")).unwrap();
    let directives: BTreeSet<_> = unit.lines().collect();
    for directive in [
        "After=network-online.target claude-daemon.service",
        "PartOf=claude-daemon.service",
        "Type=oneshot",
        "RemainAfterExit=yes",
        "ExecStart=%h/.local/bin/pg-spawnd session-lifecycle boot-resume",
        "ExecStop=%h/.local/bin/pg-spawnd session-lifecycle pre-shutdown",
        "WantedBy=claude-daemon.service",
    ] {
        assert!(directives.contains(directive), "missing {directive}");
    }
}

fn roles(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|r| (*r).to_owned()).collect()
}

/// The committed manifest enables the feeder timer on a worker without the keeper role.
#[test]
fn deploy_manifest_selects_feeder_timer_for_a_worker() {
    let manifest = Manifest::load_from_repo(&repo()).unwrap();
    let has_feeder = |manifest: &Manifest| {
        manifest.units_for(&roles(&["worker"])).iter().any(|unit| {
            unit.name == "pg-feeder" && unit.installed_enable_unit().ok() == Some("pg-feeder.timer")
        })
    };
    assert!(has_feeder(&manifest));

    let mut keeper_only = manifest;
    keeper_only
        .unit
        .iter_mut()
        .find(|unit| unit.name == "pg-feeder")
        .unwrap()
        .hosts = vec!["keeper".into()];
    assert!(!has_feeder(&keeper_only));
}

#[test]
fn deploy_manifest_pg_spawnd_paths_follow_host_roles() {
    let repo = repo();
    let manifest = Manifest::load_from_repo(&repo).unwrap();
    let entries: Vec<_> = manifest
        .binary
        .iter()
        .filter(|b| b.package == "pg-spawnd" && b.bin == "pg-spawnd")
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "one entry carries every path of pg-spawnd"
    );
    let spawnd = entries[0];
    // The user-bin copy serves every role, the system copy only the WSL hosts.
    for role in ["keeper", "worker", "wsl"] {
        assert!(spawnd
            .install_paths_on(&roles(&[role]))
            .contains(&"~/.local/bin/pg-spawnd"));
    }
    assert_eq!(
        spawnd.install_paths_on(&roles(&["wsl"])),
        ["~/.local/bin/pg-spawnd", "/usr/local/bin/pg-spawnd"]
    );
    assert!(!spawnd
        .install_paths_on(&roles(&["keeper"]))
        .contains(&"/usr/local/bin/pg-spawnd"));
    // The units that run it say the same: the agents view (keeper) from the user bin directory, the
    // WSL cache guard (system unit on wsl) from /usr/local/bin.
    let units = scan::unit_files(&repo).unwrap();
    let found = scan::consumers(&repo, &units).unwrap();
    let path_of = |unit: &str| {
        found
            .iter()
            .find(|c| c.unit == unit && c.bin == "pg-spawnd")
            .map(|c| c.path.as_str())
    };
    assert_eq!(
        path_of("systemd/plangraph-agents-view.service"),
        Some("~/.local/bin/pg-spawnd")
    );
    assert_eq!(
        path_of("systemd/pg-wsl-cache-guard.service"),
        Some("/usr/local/bin/pg-spawnd")
    );
}

#[test]
fn deploy_manifest_installed_names_of_template_families_differ_from_their_sources() {
    let repo = repo();
    let manifest = Manifest::load_from_repo(&repo).unwrap();
    let unit = |name: &str| manifest.unit.iter().find(|u| u.name == name).unwrap();
    let ctx = unit("ctx-watchdog");
    assert_eq!(ctx.enable_unit().unwrap(), "ctx-watchdog.timer.in");
    assert_eq!(ctx.installed_enable_unit().unwrap(), "ctx-watchdog.timer");
    assert_eq!(
        ctx.installed_service_unit().as_deref(),
        Some("ctx-watchdog.service")
    );
    let stall = unit("stall-watchdog");
    assert_eq!(stall.enable_unit().unwrap(), "watchdog.timer");
    assert_eq!(
        stall.installed_enable_unit().unwrap(),
        "plangraph-stall-watchdog.timer"
    );
    assert_eq!(
        stall.installed_service_unit().as_deref(),
        Some("plangraph-stall-watchdog.service")
    );
}

#[test]
fn deploy_manifest_stall_watchdog_without_its_installer_fails_the_installer_check() {
    let repo = repo();
    let mut manifest = Manifest::load_from_repo(&repo).unwrap();
    let units = scan::unit_files(&repo).unwrap();
    assert!(manifest.installer_problems(&repo, &units).is_empty());
    manifest
        .unit
        .iter_mut()
        .find(|u| u.name == "stall-watchdog")
        .unwrap()
        .installer = None;
    let problems = manifest.installer_problems(&repo, &units);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("deploy/watchdog/watchdog.service")),
        "{problems:?}"
    );
}

/// A configured host without its checkout fails these units, although an installed plangraph
/// package would answer in the checkout's place.
#[cfg(target_os = "linux")]
#[test]
fn a_missing_checkout_fails_a_unit_that_an_installed_package_would_satisfy() {
    for (unit, config, source) in [
        (
            "pg-snapshot-pull.service",
            "reader.json",
            "code/plangraph/src/plangraph/keeper/cli.py",
        ),
        (
            "plangraph-prod-checkout.service",
            "prod-checkout.env",
            "code/plangraph/src/plangraph/fleet_sync/__init__.py",
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let configured = home.join(".config/plangraph").join(config);
        std::fs::create_dir_all(configured.parent().unwrap()).unwrap();
        std::fs::write(configured, "{}").unwrap();
        assert_eq!(start(unit, home), Start::Failed, "{unit}");
        let source = home.join(source);
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(source, "").unwrap();
        assert_eq!(start(unit, home), Start::Ran, "{unit}");
    }
}

/// How systemd would leave a unit: skipped by a condition, failed, or its program started.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
enum Start {
    Skipped,
    Failed,
    Ran,
}

/// Apply the unit's condition and checks as systemd does, then start a stand-in for the
/// installed package in place of `ExecStart`.
#[cfg(target_os = "linux")]
fn start(unit: &str, home: &std::path::Path) -> Start {
    let text = std::fs::read_to_string(repo().join("deploy/systemd").join(unit)).unwrap();
    let lines = |name: &'static str| {
        let home = home.to_str().unwrap();
        text.lines()
            .filter_map(move |line| Some(line.strip_prefix(name)?.replace("%h", home)))
    };
    let conditions: Vec<String> = lines("ConditionPathExists=").collect();
    assert!(!conditions.is_empty(), "{unit}");
    let run = |command: &str| {
        let mut words = command.split_whitespace();
        let mut process = std::process::Command::new(words.next().unwrap());
        process.args(words).status().unwrap().success()
    };
    if !conditions
        .iter()
        .all(|path| std::path::Path::new(path).exists())
    {
        return Start::Skipped;
    }
    if !lines("ExecStartPre=").all(|check| run(&check)) {
        return Start::Failed;
    }
    let started = home.join("installed-package-ran");
    let _ = std::fs::remove_file(&started);
    assert!(run(&format!("/usr/bin/touch {}", started.display())));
    Start::Ran
}
