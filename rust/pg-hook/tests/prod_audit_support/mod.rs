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

/// Signal process `pid` if it runs under `dir`. The pidfd names the process that had the id
/// when it was opened, so a later process under the id is never signalled.
#[cfg(target_os = "linux")]
fn signal_in(pid: u32, dir: &Path, signal: i32) -> bool {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // SAFETY: pidfd_open takes a pid and zero flags and returns a new descriptor.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return false;
    }
    // SAFETY: the descriptor is new and nothing else owns it.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let info = std::ptr::null::<libc::siginfo_t>();
    // SAFETY: a live descriptor, no signal information and zero flags.
    runs_in(pid, dir)
        && unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, info, 0) }
            == 0
}

/// Without pidfds nothing is signalled.
#[cfg(not(target_os = "linux"))]
fn signal_in(_pid: u32, _dir: &Path, _signal: i32) -> bool {
    false
}

/// Process group, field 5 of the stat file, `None` once the process is gone.
fn group(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// Kills every recorded process and every member of its process group that is still a process of
/// the checkout, also when an assertion fails.
pub(crate) struct Reap {
    pids: PathBuf,
    checkout: PathBuf,
}

impl Drop for Reap {
    fn drop(&mut self) {
        let recorded = pids(&self.pids);
        // The recorded ones first: a killed leader starts no further member.
        for pid in &recorded {
            signal_in(*pid, &self.checkout, libc::SIGKILL);
        }
        for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse() else {
                continue;
            };
            if group(pid).is_some_and(|group| recorded.contains(&group)) {
                signal_in(pid, &self.checkout, libc::SIGKILL);
            }
        }
    }
}

/// Whether process `pid` runs in a directory under `dir`. An ended process does not, nor does
/// somebody else's process under a reused pid.
fn runs_in(pid: u32, dir: &Path) -> bool {
    fs::read_link(format!("/proc/{pid}/cwd")).is_ok_and(|cwd| cwd.starts_with(dir))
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
        // The installer reads the account's Git configuration; the repository's own wins.
        let hooks = checkout.repo.join(".git/hooks");
        checkout.run(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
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

    /// Whether `pid` still is a process of this checkout.
    pub(crate) fn holds(&self, pid: u32) -> bool {
        runs_in(pid, &self.repo)
    }

    /// Send `SIGTERM` to `pid` while it is a process of this checkout.
    pub(crate) fn terminate(&self, pid: u32) -> bool {
        signal_in(pid, &self.repo, libc::SIGTERM)
    }

    /// Kill what `pidfile` records of this checkout, on drop.
    pub(crate) fn reap(&self, pidfile: PathBuf) -> Reap {
        Reap {
            pids: pidfile,
            checkout: self.repo.clone(),
        }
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
            // Published by rename: a hook written in place can be busy when Git runs it.
            write_ready_executable(self.hook(name), hook);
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

/// The output of `command`, run under the bound of [`finish`].
pub(crate) fn bounded(mut command: Command) -> Output {
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    finish(child, "")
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

/// The version 2 stub as a release installed it, byte for byte. Frozen: a change of the
/// installer's text must not change what an installed hook looks like.
const RELEASED_V2: &str = r#"#!/bin/sh
# plangraph HEAD audit v2: observations must never block Git.
@GUARD@state=@STATE@

# Git runs non-bare hooks in the worktree root, including linked worktrees.
gitdir=${GIT_DIR:-.git}
if [ -f "$gitdir" ]; then
    IFS= read -r location < "$gitdir" || exit 0
    gitdir=${location#gitdir: }
fi
headref=
IFS= read -r headref < "$gitdir/HEAD" || exit 0
case "$headref" in
    'ref: refs/heads/'*) headref=${headref#ref: }; branch=${headref#refs/heads/} ;;
    *) branch=detached ;;
esac
key=main
[ ! -f "$gitdir/commondir" ] || key=wt-${gitdir##*/}
marker="$state/last-$key"
@SELECTION@command -v timeout >/dev/null 2>&1 || exit 0
command -v setsid >/dev/null 2>&1 || exit 0
# Capture ancestors before Git returns and they disappear from /proc.
# Log writes may finish after Git returns.
set --
pid=$$
count=0
while [ "$pid" -gt 0 ] && [ "$count" -lt 128 ]; do
    IFS= read -r stat 2>/dev/null < "/proc/$pid/stat" || break
    set -- "$@" "$stat"
    fields=${stat##*) }
    parent=${fields#* }
    parent=${parent%% *}
    case "$parent" in ''|*[!0-9]*) break ;; esac
    [ "$parent" != "$pid" ] || break
    pid=$parent
    count=$((count + 1))
done
setsid timeout -s KILL 1 @LAUNCH@ "$PWD" "$old" "$new" "$branch" "$gitdir" "$@" </dev/null >/dev/null 2>&1 &
exit 0
"#;
const RELEASED_POST_CHECKOUT: [&str; 2] = [
    r#"[ "${3-}" = 1 ] || exit 0
"#,
    r#"old=$1; new=$2
if [ -f "$marker" ]; then
    read -r before after previous_branch < "$marker" || true
    [ "$after $previous_branch" != "$new $branch" ] || exit 0
fi
printf '%s %s %s\n' "$old" "$new" "$branch" > "$marker" || exit 0
"#,
];
const RELEASED_REFERENCE_TRANSACTION: [&str; 2] = [
    r#"[ "${1-}" = committed ] || exit 0
"#,
    r#"old= new=
while read -r before after ref; do
    case "$before$after" in *[!0-9a-f]*) continue ;; esac
    case "${#before}:${#after}" in 40:40|64:64) ;; *) continue ;; esac
    case "$ref" in
        HEAD|"$headref") old=$before; new=$after ;;
    esac
done
[ -n "$new" ] || exit 0
printf '%s %s %s\n' "$old" "$new" "$branch" > "$marker" || exit 0
"#,
];

/// The released stub of hook `name`, with the state directory and launch command of `installed`.
pub(crate) fn released_v2(name: &str, installed: &str) -> String {
    let between = |from: &str, to: &str| {
        let start = installed.find(from).unwrap() + from.len();
        installed[start..start + installed[start..].find(to).unwrap()].to_owned()
    };
    let [guard, selection] = if name == "post-checkout" {
        RELEASED_POST_CHECKOUT
    } else {
        RELEASED_REFERENCE_TRANSACTION
    };
    RELEASED_V2
        .replace("@GUARD@", guard)
        .replace("@SELECTION@", selection)
        .replace("@STATE@", &between("\nstate=", "\n"))
        .replace(
            "@LAUNCH@",
            &between("setsid timeout -s KILL 1 ", " \"$PWD\""),
        )
}
