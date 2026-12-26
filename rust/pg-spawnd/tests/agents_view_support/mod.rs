//! A computer in a temporary home, and the built command that sees only that home.
// Each test binary uses a part of these helpers.
#![allow(dead_code)]
use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

pub const GIB: f64 = 1_073_741_824.0;

/// Write one file below `home`, with its parent directories.
pub fn put(home: &Path, path: &str, text: impl ToString) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text.to_string()).unwrap();
}

/// A home whose registry names `name`, whose host profile is `profile` and which runs one
/// native writer.
pub fn computer(home: &Path, name: &str, profile: &str) -> Value {
    let registry = json!({"version":1,"self":name,"hosts":[{"id":name,"aliases":[],
        "caps":{"mem_floor_mb":1024},
        "repos":{"plangraph":{"root":home.join("checkout"),"worktrees_root":home.join("trees")}}}]});
    put(home, ".config/plangraph/hosts.json", &registry);
    put(
        home,
        &format!("checkout/configuration/hosts/{name}.toml"),
        format!("host = \"{name}\"\n{profile}"),
    );
    put(
        home,
        "state/runs/run-writer/record.json",
        json!({"run_id":"run-writer","run_kind":"native-codex","role":"implement",
            "status":"running"}),
    );
    put(home, "words.txt", "# none\n");
    registry
}

/// The built command in an environment that sees only `home`.
pub fn command(home: &Path, search: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    command
        .env_clear()
        .env("HOME", home)
        .env("HOSTNAME", "here")
        .env("PATH", search)
        .env("PLANGRAPH_SPAWN_STATE", home.join("state"))
        .env("PLANGRAPH_OVERFLOW_HOSTS", home.join("overflow.json"))
        .env("PLANGRAPH_SCRUB_WORDS", home.join("words.txt"))
        // A folder without processes: the agents of this machine are not the computer's.
        .env("PLANGRAPH_AGENTS_PROC", home);
    command
}

/// The output of `command`, which must end well inside half a minute.
pub fn finished(mut command: Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            panic!("the command did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

/// The JSON reported by the command, on disk when a write was requested.
pub fn printed(command: Command) -> Value {
    collected(command).0
}

/// The collected inventory and the diagnostics written to stderr.
pub fn collected(command: Command) -> (Value, String) {
    let stored = command.get_args().any(|arg| arg == "--write").then(|| {
        let home = command
            .get_envs()
            .find_map(|(name, value)| (name == "HOME").then_some(value).flatten())
            .unwrap();
        Path::new(home).join(".local/state/plangraph/agents-view.json")
    });
    let output = finished(command);
    assert!(output.status.success(), "{output:?}");
    let bytes = if let Some(path) = stored {
        let journal = std::str::from_utf8(&output.stdout).unwrap();
        assert!(
            journal.starts_with("agents-view:") && journal.lines().count() == 1,
            "{journal}"
        );
        fs::read(path).unwrap()
    } else {
        output.stdout
    };
    (
        serde_json::from_slice(&bytes).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// What `agents-view` prints with `args`.
pub fn view(home: &Path, search: &str, args: &[&str]) -> Value {
    let mut command = command(home, search);
    command.arg("agents-view").args(args);
    printed(command)
}

/// Seconds since the epoch of one collector timestamp.
pub fn seconds(stamp: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(stamp.as_str().unwrap())
        .unwrap()
        .timestamp()
}

/// The precision of the published numbers.
pub fn tenth(number: f64) -> f64 {
    (number * 10.0).round() / 10.0
}

/// A search path on which `ssh` runs the remote command line here, in `far`, after the shell
/// lines `first`. Like ssh, it carries none of the caller's variables over. It leaves
/// `ssh-started` below `near`.
pub fn ssh_to(near: &Path, far: &Path, first: &str) -> String {
    let bin = near.join("bin");
    fs::create_dir_all(&bin).unwrap();
    write_ready_script(
        &bin,
        "ssh",
        &format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\n: > '{1}'\nfor last; do :; done\n{first}\nexec env -i HOME='{0}' HOSTNAME=far PATH=\"$PATH\" \
             PLANGRAPH_SCRUB_WORDS='{0}/words.txt' PLANGRAPH_AGENTS_PROC='{0}' /bin/sh -c \"$last\"\n",
            far.display(),
            near.join("ssh-started").display()
        ),
    );
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-spawnd"), bin.join("pg-spawnd")).unwrap();
    put(
        near,
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":far,
            "state_dir":far.join("state")}}}),
    );
    format!("{}:/usr/bin:/bin", bin.display())
}

/// A search path on which exactly `mounts` are mount points.
pub fn mounted(home: &Path, mounts: &[&Path]) -> String {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cases: String = mounts
        .iter()
        .map(|mount| format!("  '{}') exit 0 ;;\n", mount.display()))
        .collect();
    write_ready_script(
        &bin,
        "mountpoint",
        &format!("#!/bin/sh\nfor last; do :; done\ncase \"$last\" in\n{cases}esac\nexit 1\n"),
    );
    // No user manager answers unless a test gives one.
    write_ready_script(&bin, "systemctl", "#!/bin/sh\nexit 1\n");
    format!("{}:/usr/bin:/bin", bin.display())
}

/// Give the search path of [`mounted`] a user manager whose environment is `lines`.
pub fn manager(home: &Path, lines: &[String]) {
    put(home, "manager.env", lines.join("\n") + "\n");
    write_ready_script(
        &home.join("bin"),
        "systemctl",
        &format!(
            "#!/bin/sh\n[ \"$*\" = '--user show-environment' ] || exit 2\nexec cat '{}'\n",
            home.join("manager.env").display()
        ),
    );
}

/// Make `program` on the search path of [`mounted`] hang, with a child of its own; both write
/// their process ids to `pids` below `home`, and then `program` runs the shell line `then`.
pub fn hanging(home: &Path, program: &str, then: &str) {
    let pids = home.join("pids");
    write_ready_script(
        &home.join("bin"),
        program,
        &format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\necho $$ >> '{0}'\nsleep 40 &\necho $! >> '{0}'\n{then}\nwait\n",
            pids.display()
        ),
    );
}

/// Put a `program` on the search path of [`mounted`] that runs the shell lines `body` when it
/// is given arguments.
pub fn program(home: &Path, program: &str, body: &str) {
    write_ready_script(
        &home.join("bin"),
        program,
        &format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\n{body}\n"),
    );
}

/// A canonical directory `name` below `home` that can hold worktrees.
pub fn drive(home: &Path, name: &str) -> std::path::PathBuf {
    let drive = home.canonicalize().unwrap().join(name);
    fs::create_dir_all(drive.join("plangraph/worktrees")).unwrap();
    drive
}

/// Shell lines that wait some seconds at most for the file `mark`, and leave `seen` if it came.
pub fn await_mark(mark: &Path, seen: &Path) -> String {
    format!(
        "n=0\nwhile [ ! -e '{0}' ] && [ $n -lt 200 ]; do sleep 0.02; n=$((n+1)); done\n\
         [ -e '{0}' ] && : > '{1}'",
        mark.display(),
        seen.display()
    )
}

/// The running processes that have `home` as their home.
pub fn processes_of(home: &Path) -> Vec<i32> {
    let marker = format!("HOME={}", home.display()).into_bytes();
    fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let pid: i32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let environment = fs::read(format!("/proc/{pid}/environ")).ok()?;
            let ours = environment.split(|b| *b == 0).any(|value| value == marker);
            ours.then_some(pid)
        })
        .collect()
}
