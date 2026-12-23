use super::*;
use pg_worker_core::executable_test_support::write_executable;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::symlink,
};

/// A Keeper host with a release from `base` to `sha` and one running Keeper process.
struct Host {
    root: tempfile::TempDir,
    base: String,
    sha: String,
    process: RefCell<(u32, &'static str)>,
    restarts: Cell<u32>,
    works: bool,
}

impl Sys for Host {
    fn run(&self, argv: &[&str]) -> Result<(bool, String), String> {
        let (pid, invocation) = *self.process.borrow();
        Ok((
            true,
            match argv[2] {
                "show" => format!(
                    "MainPID={pid}\nNRestarts=0\nInvocationID={invocation}\nWorkingDirectory={}\n",
                    self.path("repo").display()
                ),
                "reset-failed" => String::new(),
                other => panic!("unexpected systemctl {other}"),
            },
        ))
    }

    fn home(&self) -> PathBuf {
        self.root.path().into()
    }
}

/// The restart step of the fixture's user manager.
struct Manager<'a>(&'a Host);

impl Restarter for Manager<'_> {
    fn restart(&mut self, unit: &str) -> Result<(), String> {
        assert_eq!(unit, KEEPER);
        self.0.restarts.set(self.0.restarts.get() + 1);
        if self.0.works {
            self.0.start(20, "installed");
            *self.0.process.borrow_mut() = (20, "new");
            self.0.guard(20, 0);
        }
        Ok(())
    }
}

impl Host {
    /// Commit one changed file over a base that has the Keeper package.
    fn new(changed: &str, running: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir_all(repo.join("src/plangraph/keeper")).unwrap();
        let git = |args: &[&str]| super::super::git(&repo, args).unwrap();
        git(&["init", "-qb", "main"]);
        let commit = |path: &str, contents: &str| {
            fs::write(repo.join(path), contents).unwrap();
            git(&["add", "."]);
            git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "release",
            ]);
            git(&["rev-parse", "HEAD"])
        };
        fs::write(repo.join("src/plangraph/keeper/schema.py"), "form one").unwrap();
        let base = commit("src/plangraph/routing.py", "old");
        let sha = commit(changed, "new");
        fs::create_dir(root.path().join("bin")).unwrap();
        fs::write(root.path().join("bin/installed"), "new binary").unwrap();
        fs::write(root.path().join("bin/replaced"), "old binary").unwrap();
        write_executable(
            root.path().join("client"),
            "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\n",
        );
        let host = Self {
            root,
            base,
            sha,
            process: RefCell::new((10, "old")),
            restarts: Cell::new(0),
            works: true,
        };
        host.start(10, running);
        host.guard(10, 0);
        host.backup();
        host
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(name)
    }

    fn start(&self, pid: u32, program: &str) {
        let process = self.path(&format!("proc/{pid}"));
        fs::create_dir_all(&process).unwrap();
        symlink(self.path(&format!("bin/{program}")), process.join("exe")).unwrap();
    }

    fn guard(&self, pid: u32, schema: u32) {
        let directory = keeper_quiet::directory(&self.path("state/plangraph"));
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("keeper-quiet.json"),
            serde_json::json!({"pid": pid, "schema": schema}).to_string(),
        )
        .unwrap();
    }

    fn backup(&self) -> PathBuf {
        let directory = self.path(".local/share/plangraph/backups");
        fs::create_dir_all(&directory).unwrap();
        let dump = directory.join("keeper-schema-seq1-20260101T0000Z.dump");
        fs::write(&dump, "dump").unwrap();
        dump
    }

    /// Run one step against this release with no quiet or readiness wait.
    fn with<T>(&self, step: impl FnOnce(&Release<'_>, &Settings, &mut Manager<'_>) -> T) -> T {
        let repo = self.path("repo");
        let home = self.path("");
        let whoami = [self.path("client").display().to_string(), "whoami".into()];
        let mirrors = mirrors::Checkouts::new();
        let proc = self.path("proc");
        let release = Release {
            repo: &repo,
            home: &home,
            state: self.path("state/plangraph"),
            base: &self.base,
            sha: &self.sha,
            installed: self.path("bin/installed"),
            mirrors: &mirrors,
            whoami: &whoami,
            sys: self,
            proc: &proc,
        };
        let settings = Settings {
            incident_key: "demo:KEEPER".into(),
            quiet_wait_secs: 0,
            ready_wait_secs: 0,
        };
        step(&release, &settings, &mut Manager(self))
    }

    fn activate(&self) -> String {
        match self.with(|release, settings, manager| release.activate(settings, manager)) {
            Activation::Unneeded => "unneeded".into(),
            Activation::Restarted(_) => "restarted".into(),
            Activation::Busy(reason)
            | Activation::Blocked(reason)
            | Activation::Failed(reason, _) => reason,
        }
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.path("client.calls")).unwrap_or_default()
    }
}

/// A changed binary or a changed Python package restarts the Keeper once and reads it back.
#[test]
fn a_changed_binary_or_package_restarts_the_keeper_once() {
    for (changed, running) in [
        ("note", "replaced"),
        ("src/plangraph/routing.py", "installed"),
    ] {
        let host = Host::new(changed, running);
        assert_eq!(host.activate(), "restarted", "{changed}");
        assert_eq!(host.calls(), "whoami\nsnapshot\n");
        assert_ne!(host.activate(), "restarted");
        assert_eq!(host.restarts.get(), 1, "{changed}");
    }
    let host = Host::new("note", "installed");
    assert_eq!(host.activate(), "unneeded");
    assert_eq!(host.restarts.get(), 0);
}

/// Each missing condition restarts nothing and says which one it is.
#[test]
fn a_keeper_that_may_not_restart_is_left_running_with_its_reason() {
    let hold = |host: Host, reason: &str| {
        let answer = host.activate();
        assert!(answer.starts_with(reason), "{reason}: {answer}");
        assert_eq!(host.restarts.get(), 0, "{reason}");
    };
    let host = Host::new("note", "replaced");
    host.guard(10, 3);
    hold(host, "BLOCKED schema: the new code needs migration 0");
    hold(
        Host::new("src/plangraph/keeper/schema.py", "replaced"),
        "BLOCKED schema: the release changes",
    );
    let host = Host::new("note", "replaced");
    host.guard(11, 0);
    hold(host, "BLOCKED quiet capability");
    let host = Host::new("note", "replaced");
    let dump = host.backup();
    fs::File::options()
        .write(true)
        .open(dump)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3700))
        .unwrap();
    hold(host, "BLOCKED backup");
    let host = Host::new("note", "replaced");
    let write = keeper_quiet::admit(&keeper_quiet::directory(&host.path("state/plangraph")))
        .unwrap()
        .unwrap();
    hold(host, "BLOCKED busy");
    drop(write);
}

/// A failed readback restarts the restored release and files one incident, and never retries.
#[test]
fn a_failed_readback_recovers_and_files_one_incident() {
    let mut host = Host::new("note", "replaced");
    host.works = false;
    let answer = host.activate();
    assert!(answer.starts_with("Keeper readback failed"), "{answer}");
    host.with(|release, settings, manager| {
        release.recover(manager).unwrap();
        release.recover(manager).unwrap();
        release.report(settings, &answer).unwrap();
        release.report(settings, &answer).unwrap();
    });
    assert_eq!(host.restarts.get(), 2);
    let calls = host.calls();
    assert_eq!(
        calls.matches("incident demo:KEEPER --text").count(),
        1,
        "{calls}"
    );
    let again = host.activate();
    assert!(again.starts_with("BLOCKED attempt"), "{again}");
    assert_eq!(host.restarts.get(), 2);
}

/// Re-activating a release the Keeper already runs never restarts it back or files an incident.
#[test]
fn a_reactivation_of_the_running_release_undoes_nothing() {
    let mut host = Host::new("note", "replaced");
    assert_eq!(host.activate(), "restarted");
    host.base = host.sha.clone();
    host.with(|release, settings, manager| {
        release.recover(manager).unwrap();
        release.report(settings, "unrelated failure").unwrap();
    });
    assert_eq!(host.restarts.get(), 1);
    assert!(!host.calls().contains("incident"), "{}", host.calls());
}
