//! What a release receipt reads about each unit on its own host.
use super::*;
use pg_worker_core::git_test_support;
use std::time::Instant;

const MANIFEST: &str = r#"
[[unit]]
name = "job"
files = ["job.service", "job.timer"]
hosts = ["all"]
first_run = "check"
[[unit]]
name = "daemon"
files = ["daemon.service", "daemon-alert.service", "ghost.service"]
enable = "daemon.service"
hosts = ["all"]
first_run = "check"
[[unit]]
name = "gone"
files = ["gone.service"]
hosts = ["all"]
first_run = "check"
"#;

/// Installation time of every fragment, and systemd's spelling of times around it.
const INSTALLED: u64 = 1_767_225_600_000_000;
const BEFORE: &str = "Wed 2025-12-31 23:59:00 UTC";
const AFTER: &str = "Thu 2026-01-01 00:01:00 UTC";

/// Date `file` as written at `micros` after the epoch.
fn date(file: &Path, micros: u64) {
    fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_micros(micros))
        .unwrap();
}

/// systemd prints whole seconds unless the call asks for microseconds.
fn precision(line: &str, argv: &[&str]) -> String {
    if argv.contains(&"--timestamp=us+utc") || !line.starts_with("ExecMain") {
        return line.to_owned();
    }
    match line.split_once('.') {
        Some((whole, rest)) => format!("{whole}{}", rest.trim_start_matches(char::is_numeric)),
        None => line.to_owned(),
    }
}

struct Host {
    root: tempfile::TempDir,
    head: String,
    shown: Vec<(String, String)>,
    published: Option<i64>,
    now: i64,
}

impl Host {
    fn answer(&self, argv: &[&str]) -> String {
        assert_eq!(argv[..3], ["env", "TZ=UTC", "systemctl"]);
        let asked = argv.iter().position(|arg| *arg == "-p").unwrap();
        let asked: Vec<_> = argv[asked + 1].split(',').collect();
        let blocks: Vec<_> = argv
            .iter()
            .filter_map(|arg| self.shown.iter().find(|(name, _)| name == arg))
            .map(|(name, props)| {
                format!("Id={name}\n{props}")
                    .lines()
                    .filter(|line| {
                        line.split_once('=')
                            .is_some_and(|(key, _)| asked.contains(&key))
                    })
                    .map(|line| precision(line, argv))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        blocks.join("\n\n")
    }

    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir_all(repo.join("deploy/systemd")).unwrap();
        fs::create_dir(repo.join("rust")).unwrap();
        fs::write(repo.join("rust/lib.rs"), "").unwrap();
        fs::write(repo.join("deploy/manifest.toml"), MANIFEST).unwrap();
        for name in [
            "job.service",
            "job.timer",
            "daemon-alert.service",
            "gone.service",
        ] {
            fs::write(repo.join("deploy/systemd").join(name), name).unwrap();
        }
        fs::write(
            repo.join("deploy/systemd/daemon.service"),
            "[Unit]\nOnFailure=daemon-alert.service\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            let output = git_test_support::command(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "u"]);
        let head = git(&["rev-parse", "HEAD"]);
        Self {
            root,
            head,
            shown: Vec::new(),
            published: None,
            now: INSTALLED as i64 + 120_000_000,
        }
    }

    /// Install the release's definition and report `state` for it.
    fn show(&mut self, name: &str, state: &str) {
        let fragment = self.root.path().join(name);
        let source = self.root.path().join("repo/deploy/systemd").join(name);
        pg_worker_core::executable_test_support::write_executable(
            &fragment,
            fs::read(source).unwrap(),
        );
        date(&fragment, INSTALLED);
        self.shown.retain(|(shown, _)| shown != name);
        self.shown.push((
            name.into(),
            format!(
                "LoadState=loaded\nNeedDaemonReload=no\nFragmentPath={}\n{state}",
                fragment.display()
            ),
        ));
    }

    fn health(&self, unit: &str) -> UnitHealth {
        let repo = self.root.path().join("repo");
        observe(&repo, &self.head, self.published, self.now, &|argv| {
            Some(self.answer(argv))
        })
        .remove(unit)
        .unwrap()
    }

    /// The facts of a unit that is current and did not fail.
    fn run_of(&self, unit: &str) -> Run {
        let health = self.health(unit);
        assert_eq!(
            (health.failed, health.current),
            (false, Some(true)),
            "{unit}"
        );
        health.run
    }
}

fn run(start: &str, result: &str, active: &str) -> String {
    format!("Type=oneshot\nActiveState={active}\nResult={result}\nExecMainStartTimestamp={start}\nExecMainExitTimestamp={start}\n")
}

fn service(start: &str, program: &Path) -> String {
    format!("Type=simple\nActiveState=active\nResult=success\nExecStart={{ path={} ; argv[]=job --serve ; }}\nExecMainStartTimestamp={start}\n", program.display())
}

#[test]
fn a_timer_driven_service_is_proven_after_a_good_run_of_the_installed_definition() {
    let mut host = Host::new();
    host.show("job.timer", "ActiveState=active\n");
    host.show("job.service", &run(AFTER, "success", "inactive"));
    assert_eq!(host.run_of("job.service"), Run::Proven);
    assert_eq!(host.run_of("job.timer"), Run::Proven);
    let released = host.health("job.service");
    assert_eq!((released.state.as_str(), released.on), ("ok", true));
    host.show("job.service", &run(BEFORE, "success", "inactive"));
    assert_eq!(host.run_of("job.service"), Run::Pending);
    host.show("job.service", &run("", "success", "inactive"));
    assert_eq!(host.run_of("job.service"), Run::Pending);
    host.show("job.service", &run(AFTER, "exit-code", "failed"));
    assert!(host.health("job.service").failed);
    host.show("job.service", &run(AFTER, "success", "inactive"));
    host.show("job.timer", "ActiveState=inactive\n");
    assert_eq!(host.run_of("job.service"), Run::TimerInactive);
    assert_eq!(host.run_of("job.timer"), Run::Inactive);
    // Without a reading of the timer nothing says it is off.
    host.shown.retain(|(name, _)| name != "job.timer");
    assert_eq!(host.run_of("job.service"), Run::Unknown);
}

/// A oneshot that is running now: systemd has reset `Result` and shows no exit time.
fn running(start: &str) -> String {
    format!("Type=oneshot\nActiveState=activating\nResult=success\nExecMainStartTimestamp={start}\nExecMainExitTimestamp=\n")
}

const LATER: &str = "Thu 2026-01-01 00:02:00 UTC";

#[test]
fn a_oneshot_that_runs_now_is_pending_whatever_the_run_before_it_did() {
    let mut host = Host::new();
    host.show("job.timer", "ActiveState=active\n");
    // The run before it failed, but systemd shows success while the next run is in progress.
    host.show("job.service", &running(AFTER));
    let health = host.health("job.service");
    assert_eq!((health.run, health.failed), (Run::Running, false));
    assert!(!health.activation_proven);
    // A run that started before the definition was written is no run of it.
    host.show("job.service", &running(BEFORE));
    assert_eq!(host.run_of("job.service"), Run::Pending);
    host.show("job.service", &run(AFTER, "exit-code", "failed"));
    assert!(host.health("job.service").failed);
}

#[test]
fn a_long_run_stays_pending_until_its_limit_and_then_counts_as_not_run() {
    let mut host = Host::new();
    host.show("job.timer", "ActiveState=active\n");
    host.show("job.service", &running(AFTER));
    host.now = INSTALLED as i64 + 60_000_000 + RUN_LIMIT_US;
    assert_eq!(host.run_of("job.service"), Run::Running);
    host.now += 1;
    let health = host.health("job.service");
    assert_eq!(
        (health.run, health.state.as_str()),
        (Run::Pending, "not_run")
    );
}

#[test]
fn only_a_run_that_started_after_the_programs_were_published_and_ended_well_proves_them() {
    let mut host = Host::new();
    host.show("job.timer", "ActiveState=active\n");
    // The unit file did not change; the programs were published after its last run began.
    host.published = Some(INSTALLED as i64 + 90_000_000);
    host.show("job.service", &run(AFTER, "success", "inactive"));
    let old = host.health("job.service");
    assert_eq!(old.run, Run::Pending);
    assert!(!old.activation_proven);
    // The first run with the new programs is still going: not proven.
    host.show("job.service", &running(LATER));
    let going = host.health("job.service");
    assert_eq!(going.run, Run::Running);
    assert!(!going.activation_proven);
    // It ended well after the publishing: proven.
    host.show("job.service", &run(LATER, "success", "inactive"));
    assert_eq!(host.run_of("job.service"), Run::Proven);
}

#[test]
fn a_running_service_proves_nothing_until_it_started_after_definition_and_program() {
    let mut host = Host::new();
    let program = host.root.path().join("daemon");
    fs::write(&program, "program").unwrap();
    date(&program, INSTALLED);
    host.show("daemon.service", &service(AFTER, &program));
    assert_eq!(host.run_of("daemon.service"), Run::Proven);
    host.show("daemon.service", &service(BEFORE, &program));
    assert_eq!(host.run_of("daemon.service"), Run::OldProcess);
    host.show("daemon.service", &service(AFTER, &program));
    date(&program, INSTALLED + 120_000_000);
    assert_eq!(host.run_of("daemon.service"), Run::OldProcess);
    // To the microsecond: a start at the moment of the write or later is the new process.
    host.show(
        "daemon.service",
        &service("Thu 2026-01-01 00:01:00.000002 UTC", &program),
    );
    for (written, run) in [(60_000_002, Run::Proven), (60_000_003, Run::OldProcess)] {
        date(&program, INSTALLED + written);
        assert_eq!(host.run_of("daemon.service"), run);
    }
    fs::remove_file(&program).unwrap();
    assert_eq!(host.run_of("daemon.service"), Run::Unknown);
    host.show("daemon-alert.service", &run("", "success", "inactive"));
    assert_eq!(host.run_of("daemon-alert.service"), Run::Proven);
}

#[test]
fn failed_is_asked_first_and_an_unreadable_definition_is_unknown() {
    let mut host = Host::new();
    host.show("daemon.service", "Type=simple\nActiveState=failed\n");
    fs::write(host.root.path().join("daemon.service"), "older").unwrap();
    let health = host.health("daemon.service");
    assert_eq!((health.failed, health.current), (true, Some(false)));
    // Neither the release nor the host has a definition to read: nothing compares equal.
    let absent = host.root.path().join("absent");
    host.shown.push((
        "ghost.service".into(),
        format!(
            "LoadState=loaded\nNeedDaemonReload=no\nFragmentPath={}\nActiveState=active\n",
            absent.display()
        ),
    ));
    assert_eq!(host.health("ghost.service").current, None);
    host.shown.push((
        "gone.service".into(),
        "LoadState=not-found\nActiveState=inactive\n".into(),
    ));
    assert_eq!(host.health("gone.service").run, Run::Missing);
    assert_eq!(host.health("job.service").run, Run::Unknown);
}

#[cfg(unix)]
#[test]
fn a_manager_that_does_not_answer_is_left_at_the_deadline() {
    let started = Instant::now();
    assert!(manager(&["sleep", "30"], Duration::from_millis(200)).is_none());
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// Artifact readback uses the boot it reads and the invocation that ran the published binaries.
#[cfg(target_os = "linux")]
#[test]
fn artifact_readback_binds_success_and_failure_to_binary_publication() {
    use super::super::{
        binary_dir, publish, readback, stamp_path, state_path, ReleaseReceipt, ReleaseStamp,
    };
    use crate::deploy_manifest::stamp::ArtifactRecord;

    const FIXTURE: &str = "PG_WATCH_ARTIFACT_HOME";
    if let Some(home) = std::env::var_os(FIXTURE) {
        let home = Path::new(&home);
        let repo = home.join("repo");
        let release = ReleaseStamp::from_repo(&repo).unwrap();
        let state = state_path(home);
        fs::create_dir_all(&state).unwrap();
        let stamp = stamp_path(&state, false);
        fs::write(state.join("release-install.lock"), "").unwrap();
        fs::write(&stamp, &release.rust_tree).unwrap();
        let bin = binary_dir(home);
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("plangraph");
        let artifact = home.join("artifact");
        fs::write(&artifact, "fixture").unwrap();
        let binaries = ["plangraph", "pg-spawnd"]
            .into_iter()
            .map(|name| {
                (
                    name.into(),
                    ArtifactRecord {
                        sha256: publish(&artifact, &bin.join(name), None).unwrap(),
                        release_stamp: release.digest.clone(),
                    },
                )
            })
            .collect();
        ReleaseReceipt {
            schema: 2,
            build_head: release.head.clone(),
            activated_head: None,
            rust_tree: release.rust_tree,
            binaries,
            units: BTreeMap::new(),
        }
        .save(&stamp)
        .unwrap();
        date(&home.join("job.service"), 1_000_000);
        let publication = [program.clone(), bin.join("pg-spawnd")]
            .iter()
            .map(|path| published(path).unwrap())
            .max()
            .unwrap();
        date(&stamp, (publication + 120_000_000).try_into().unwrap());
        let read = || {
            readback::readback_local(
                &repo,
                &release.head,
                home,
                false,
                readback::Readback::Artifacts,
            )
            .unwrap()
        };
        let manager = |offset, result, state| {
            let start = chrono::DateTime::from_timestamp_micros(publication + offset)
                .unwrap()
                .format("%a %Y-%m-%d %H:%M:%S%.6f UTC")
                .to_string();
            let service = run(&start, result, state);
            fs::write(home.join("manager"), format!(
                "Id=job.service\nLoadState=loaded\nNeedDaemonReload=no\nFragmentPath={}\nExecStart={{ path={} ; argv[]=fixture ; }}\n{service}\nId=job.timer\nLoadState=loaded\nActiveState=active\n",
                home.join("job.service").display(), program.display(),
            )).unwrap();
        };
        manager(-60_000_000, "success", "inactive");
        let older = read();
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
        assert_eq!(older["activation_boot"], boot.trim());
        // A run that began before the programs were published proves nothing about them.
        assert_eq!(older["unit_health"]["job.service"]["run"], "pending");
        assert_ne!(
            older["unit_health"]["job.service"]["activation_proven"],
            true
        );
        manager(60_000_000, "success", "inactive");
        assert_eq!(
            read()["unit_health"]["job.service"]["activation_proven"],
            true
        );
        manager(60_000_000, "exit-code", "failed");
        assert_eq!(
            read()["unit_health"]["job.service"]["activation_failed"],
            true
        );
        return;
    }
    let mut host = Host::new();
    host.show("job.service", "");
    let tools = host.root.path().join("tools");
    fs::create_dir(&tools).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        tools.join("systemctl"),
        b"#!/bin/sh\nexec /bin/cat \"$PG_WATCH_ARTIFACT_HOME/manager\"\n",
    );
    let path = std::env::join_paths(
        std::iter::once(tools).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(FIXTURE, host.root.path())
        .env("HOME", host.root.path())
        .env_remove("XDG_STATE_HOME")
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

/// A plain service that the owner keeps off with a condition drop-in reads as off and needs no
/// deploy check; without that drop-in, or when it failed, it keeps its own reading.
#[test]
fn a_service_off_by_its_drop_in_is_not_applicable_and_any_other_inactive_one_is_not() {
    let mut host = Host::new();
    let off = "Type=simple\nActiveState=inactive\nResult=success\nConditionResult=no\nDropInPaths=/x/50-off.conf\n";
    host.show("daemon.service", off);
    assert_eq!(host.run_of("daemon.service"), Run::Off);
    assert!(host.health("daemon.service").off());
    assert_eq!(host.health("daemon.service").state, "off");
    host.show(
        "daemon.service",
        "Type=simple\nActiveState=inactive\nResult=success\nConditionResult=no\n",
    );
    assert_eq!(host.run_of("daemon.service"), Run::Inactive);
    assert!(!host.health("daemon.service").off());
    host.show("daemon.service", &off.replace("inactive", "failed"));
    assert!(!host.health("daemon.service").off());
}
