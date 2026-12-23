//! Fixtures of the detached HEAD audit tests: a repository with the installed audit.
use super::test_python;
use pg_worker_core::executable_test_support::write_ready_executable;
use serde_json::Value;
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// "No such process": what a read of an opened `/proc` file gives once its process is reaped.
pub(crate) const ESRCH: i32 = 3;
pub(crate) const HOOKS: [&str; 2] = ["post-checkout", "reference-transaction"];
/// A Git operation that waits for a stuck audit never ends, so any bound far above a loaded
/// host's Git proves that it did not wait.
pub(crate) const GIT_LIMIT: Duration = Duration::from_secs(5);

/// State letter in one read of a process status, `None` once the process has ended: a zombie,
/// a missing file at open and `ESRCH` at read all mean that.
pub(crate) fn running_state(read: io::Result<String>) -> Option<char> {
    match read {
        Ok(status) => status
            .lines()
            .find_map(|line| line.strip_prefix("State:"))?
            .trim()
            .chars()
            .next()
            .filter(|state| !matches!(state, 'Z' | 'X')),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(ESRCH) =>
        {
            None
        }
        Err(error) => panic!("cannot read a process status: {error}"),
    }
}

pub(crate) fn running(pid: u32) -> bool {
    running_state(fs::read_to_string(format!("/proc/{pid}/status"))).is_some()
}

/// Session id, field 6 of the stat file.
pub(crate) fn session(process: &str) -> u32 {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).unwrap();
    let rest = stat.rsplit_once(')').unwrap().1;
    rest.split_whitespace().nth(3).unwrap().parse().unwrap()
}

pub(crate) fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(Instant::now() < end, "timed out: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Whether process `pid` has `file` open.
pub(crate) fn has_open(pid: u32, file: &Path) -> bool {
    fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| fs::read_link(entry.path()).is_ok_and(|target| target == file))
    })
}

pub(crate) fn pids(file: &Path) -> Vec<u32> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|pid| pid.parse().ok())
        .collect()
}

pub(crate) fn kill(signal: &str, target: &str) -> bool {
    Command::new("kill")
        .args([signal, "--", target])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Kills the process group of every pid a fixture recorded, also when an assertion fails.
pub(crate) struct Reap(pub(crate) PathBuf);

impl Drop for Reap {
    fn drop(&mut self) {
        for pid in pids(&self.0) {
            kill("-KILL", &format!("-{pid}"));
            kill("-KILL", &pid.to_string());
        }
    }
}

pub(crate) struct Checkout {
    dir: tempfile::TempDir,
    pub(crate) repo: PathBuf,
    pub(crate) state: PathBuf,
}

impl Checkout {
    /// A repository with `commits` commits and the audit installed before the last one.
    pub(crate) fn new(commits: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let checkout = Checkout {
            repo: root.join("repo"),
            state: root.join("state"),
            dir,
        };
        fs::create_dir(&checkout.repo).unwrap();
        checkout.run(&["init", "-b", "main"]);
        checkout.run(&["commit", "--allow-empty", "-m", "one"]);
        checkout.install();
        for number in 1..commits {
            checkout.run(&["commit", "--allow-empty", "-m", &number.to_string()]);
        }
        checkout
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    pub(crate) fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture");
        command
    }

    pub(crate) fn run(&self, args: &[&str]) -> String {
        let out = self.command("git").args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    pub(crate) fn install(&self) {
        let out = test_python::command()
            .args(["-m", "plangraph.fleet_sync", "install-audit", "--repo"])
            .arg(&self.repo)
            .arg("--state-dir")
            .arg(&self.state)
            .arg("--apply")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    pub(crate) fn hook(&self, name: &str) -> PathBuf {
        self.repo.join(".git/hooks").join(name)
    }

    /// A `bin` directory holding one command, and the search path that finds it first.
    pub(crate) fn path_with(&self, name: &str, body: &str) -> String {
        let bin = self.file("bin");
        fs::create_dir_all(&bin).unwrap();
        write_ready_executable(bin.join(name), body);
        format!("{}:/bin:/usr/bin", bin.display())
    }

    /// Point both hooks at `fake` instead of the interpreter; returns that interpreter.
    pub(crate) fn replace_interpreter(&self, body: impl Fn(&str) -> String) -> String {
        let fake = self.file("fake-interpreter");
        let mut real = String::new();
        for name in HOOKS {
            let mut hook = fs::read_to_string(self.hook(name)).unwrap();
            let marker = "timeout -s KILL 1 ";
            let start = hook.find(marker).unwrap() + marker.len();
            let end = start + hook[start..].find(" -I -S ").unwrap();
            real = hook[start..end].to_owned();
            hook.replace_range(start..end, fake.to_str().unwrap());
            fs::write(self.hook(name), hook).unwrap();
        }
        write_ready_executable(&fake, body(&real));
        real
    }

    pub(crate) fn rows(&self) -> Vec<Value> {
        fs::read_to_string(self.state.join("head-moves.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()
            .unwrap_or_default()
    }

    pub(crate) fn logged(&self, count: usize) -> Vec<Value> {
        until("the audit log", || {
            Some(self.rows()).filter(|rows| rows.len() == count)
        })
    }
}

/// The output of `child`, which must end and close its pipes within [`GIT_LIMIT`].
pub(crate) fn finish(mut child: Child, input: &str) -> Output {
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let (done, ended) = mpsc::channel();
    thread::spawn(move || done.send(child.wait_with_output()));
    ended
        .recv_timeout(GIT_LIMIT)
        .expect("the audit holds the Git operation or its pipes")
        .unwrap()
}

/// The released version 2 stub: version 3 without its admission block and with the old marker.
pub(crate) fn version_two(current: &str) -> String {
    let start = current.find("# Slots live beside").unwrap();
    let last = "old=$previous ;;\nesac\n";
    let end = current.find(last).unwrap() + last.len();
    let mut stub = current.to_owned();
    stub.replace_range(start..end, "");
    stub.replacen("HEAD audit v3:", "HEAD audit v2:", 1)
        .replace(
            r#"marker="${0%/*}/head-audit-last-$key""#,
            r#"marker="$state/last-$key""#,
        )
}
