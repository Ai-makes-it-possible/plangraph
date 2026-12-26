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
name = "launcher"
files = ["launcher.service"]
main_process = "replacement"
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
    fs::File::open(file)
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
        fs::write(repo.join("deploy/manifest.toml"), MANIFEST).unwrap();
        for name in [
            "job.service",
            "job.timer",
            "daemon-alert.service",
            "launcher.service",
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
        observe(&repo, &self.head, &|argv| Some(self.answer(argv)))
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

fn service(start: &str, program: &Path, pid: u32) -> String {
    format!("Type=simple\nActiveState=active\nResult=success\nExecStart={{ path={} ; argv[]=job --serve ; }}\nExecMainStartTimestamp={start}\nMainPID={pid}\n", program.display())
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

#[test]
#[cfg(target_os = "linux")]
fn a_running_service_proves_nothing_until_it_started_after_definition_and_program() {
    let mut host = Host::new();
    let program = host.root.path().join("daemon");
    pg_worker_core::executable_test_support::write_ready_executable(
        &program,
        fs::read("/usr/bin/sleep").unwrap(),
    );
    let mut child = Command::new(&program).arg("30").spawn().unwrap();
    let pid = child.id();
    date(&program, INSTALLED);
    host.show("daemon.service", &service(AFTER, &program, pid));
    assert_eq!(host.run_of("daemon.service"), Run::Proven);
    host.show("daemon.service", &service(BEFORE, &program, pid));
    assert_eq!(host.run_of("daemon.service"), Run::OldProcess);
    host.show("daemon.service", &service(AFTER, &program, pid));
    date(&program, INSTALLED + 120_000_000);
    assert_eq!(host.run_of("daemon.service"), Run::OldProcess);
    // To the microsecond: a start at the moment of the write or later is the new process.
    host.show(
        "daemon.service",
        &service("Thu 2026-01-01 00:01:00.000002 UTC", &program, pid),
    );
    for (written, run) in [(60_000_002, Run::Proven), (60_000_003, Run::OldProcess)] {
        date(&program, INSTALLED + written);
        assert_eq!(host.run_of("daemon.service"), run);
    }
    child.kill().unwrap();
    child.wait().unwrap();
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

#[cfg(target_os = "linux")]
#[test]
/// A freshly started process from another executable cannot prove the installed service.
fn a_service_running_another_executable_does_not_count_as_installed() {
    let mut host = Host::new();
    let program = host.root.path().join("daemon");
    fs::write(&program, "new program").unwrap();
    date(&program, INSTALLED);
    let state = service(AFTER, &program, std::process::id());
    host.show("daemon.service", &state);
    assert_eq!(host.run_of("daemon.service"), Run::OldProcess);
    assert_eq!(
        host.health("daemon.service").state,
        "installed, not running it"
    );
}

#[cfg(target_os = "linux")]
#[test]
/// A declared replacement process must have started after its launcher was installed.
fn close_proof_regression_replacement_main_process() {
    let mut host = Host::new();
    let program = host.root.path().join("launcher");
    fs::write(&program, "launcher fixture").unwrap();
    date(&program, INSTALLED);
    let pid = std::process::id();
    host.show("launcher.service", &service(AFTER, &program, pid));
    assert_eq!(host.run_of("launcher.service"), Run::Proven);
    host.show("launcher.service", &service(BEFORE, &program, pid));
    assert_eq!(host.run_of("launcher.service"), Run::OldProcess);
    host.show("launcher.service", &service(AFTER, &program, 0));
    assert_eq!(host.run_of("launcher.service"), Run::Unknown);
    host.show("launcher.service", &service(AFTER, &program, pid));
    date(&program, INSTALLED + 120_000_000);
    assert_eq!(host.run_of("launcher.service"), Run::OldProcess);
}

#[cfg(unix)]
#[test]
fn a_manager_that_does_not_answer_is_left_at_the_deadline() {
    let started = Instant::now();
    assert!(manager(&["sleep", "30"], Duration::from_millis(200)).is_none());
    assert!(started.elapsed() < Duration::from_secs(10));
}
