//! How the collector reaches another host over SSH, and what it says when that host gives nothing.
#![cfg(target_os = "linux")]
#[path = "agents_view_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};
use support::{command, drive, finished, processes_of, put};

/// Run the collector in `home`, whose `ssh` is `script`, against the one host `entry`.
/// Returns the printed inventory and what the collector wrote to its journal.
fn collect(home: &Path, script: &str, entry: &Value, flags: &[&str]) -> (Value, String) {
    collect_within(home, "7", script, entry, flags)
}

/// `collect`, with a collector that waits `seconds` for the host.
fn collect_within(
    home: &Path,
    seconds: &str,
    script: &str,
    entry: &Value,
    flags: &[&str],
) -> (Value, String) {
    put(home, "words.txt", "# none\n");
    put(home, "overflow.json", json!({"hosts":{"far":entry}}));
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    // The helper runs a new script once without arguments.
    let script = format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\n{script}\n");
    write_ready_script(&bin, "ssh", &script);
    let mut run = command(home, &format!("{}:/usr/bin:/bin", bin.display()));
    run.args(["agents-view", "--json"])
        .args(flags)
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", seconds);
    let output = finished(run);
    assert!(output.status.success(), "{output:?}");
    let printed = serde_json::from_slice(&output.stdout).unwrap();
    (printed, String::from_utf8(output.stderr).unwrap())
}

/// A stand-in for ssh that records its arguments and its input, then answers for the host.
fn recording(home: &Path) -> String {
    let answer = json!({"hosts":[{"readable":true,"agents":[],"resources":{}}]});
    format!(
        "printf '%s\\n' \"$@\" > '{0}/argv'\ncat > '{0}/stdin'\nprintf '%s' '{answer}'",
        home.display()
    )
}

/// The arguments the stand-in was started with, one per line.
fn argv(home: &Path) -> Vec<String> {
    let text = fs::read_to_string(home.join("argv")).unwrap();
    text.lines().map(str::to_owned).collect()
}

const SSH_OPTIONS: [&str; 5] = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "--"];

#[test]
fn a_host_behind_windows_is_asked_through_the_step_runner_of_its_wsl_distribution() {
    let home = tempfile::tempdir().unwrap();
    let entry = json!({"ssh":"win.invalid","wsl_distro":"Ubuntu",
        "env":{"PATH":"/srv/worker/.local/bin:/usr/bin:/bin"},
        "spawner_src":"/srv/tree of it/src","env_file":"/srv/worker/plangraph.env",
        "state_dir":"/srv/worker state"});
    let (view, _) = collect(home.path(), &recording(home.path()), &entry, &[]);
    assert_eq!(view["hosts"][1]["readable"], true, "{view}");
    let guest = [
        "win.invalid",
        "wsl.exe",
        "--distribution",
        "Ubuntu",
        "--exec",
        "/usr/bin/env",
        "PATH=/srv/worker/.local/bin:/usr/bin:/bin",
        "/usr/bin/timeout",
        "--signal=KILL",
        "7",
        "pg-spawnd",
        "steps",
    ];
    assert_eq!(argv(home.path()), [&SSH_OPTIONS[..], &guest[..]].concat());
    let plan: Value =
        serde_json::from_slice(&fs::read(home.path().join("stdin")).unwrap()).unwrap();
    assert_eq!(
        plan,
        json!({"cwd":"/srv/tree of it/src","env_file":"/srv/worker/plangraph.env",
            "host_env_defaults":true,"steps":[{
                "argv":["/proc/self/exe","agents-view","--json","--local","--state","/srv/worker state"],
                "env":{"PLANGRAPH_AGENTS_TIMEOUT_S":"7",
                    "PATH":"/srv/worker/.local/bin:/usr/bin:/bin"}}]})
    );
}

/// A WSL guest below `home` with one running agent: only `ssh` and `wsl.exe` are stand-ins, the
/// step runner is the built command. Returns the stand-in for ssh and the host's entry.
fn guest(far: &Path) -> (String, Value) {
    put(
        far,
        "state/runs/run-far/record.json",
        json!({"run_id":"run-far","status":"running"}),
    );
    put(far, "words.txt", "# none\n");
    fs::create_dir_all(far.join("src")).unwrap();
    let bin = far.join("bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-spawnd"), bin.join("pg-spawnd")).unwrap();
    // Like `wsl.exe --distribution D --exec PROGRAM ARG...`: no shell reads the words.
    write_ready_script(
        &bin,
        "wsl.exe",
        "#!/bin/sh\n[ $# -gt 3 ] || exit 0\nshift 3\nexec \"$@\"\n",
    );
    // Like the SSH server of the host: it starts the words that follow the destination, and
    // what it started stays when the connection is gone.
    let script = format!(
        "while [ \"$1\" != -- ]; do shift; done\nshift 2\nexec 3<&0\n\
         env -i HOME='{0}' HOSTNAME=far PATH='{0}/bin:/usr/bin:/bin' \
         PLANGRAPH_SCRUB_WORDS='{0}/words.txt' \"$@\" <&3 3<&- &\nwait $!",
        far.display()
    );
    let entry = json!({"ssh":"win.invalid","wsl_distro":"Ubuntu",
        "env":{"PATH":format!("{}:/usr/bin:/bin", bin.display())},
        "spawner_src":far.join("src"),"state_dir":far.join("state")});
    (script, entry)
}

#[test]
fn the_guest_answers_through_the_real_step_runner() {
    let home = tempfile::tempdir().unwrap();
    let (script, entry) = guest(&home.path().join("far"));
    let (view, journal) = collect(&home.path().join("near"), &script, &entry, &[]);
    let host = &view["hosts"][1];
    assert_eq!(host["readable"], true, "{view} {journal}");
    assert_eq!(host["agents"][0]["name"], "run-far", "{view}");
    assert!(host["resources"]["cores"].is_object(), "{view}");
}

#[test]
fn the_step_runs_the_program_of_the_step_runner_whatever_the_environment_file_sets() {
    let home = tempfile::tempdir().unwrap();
    let far = home.path().join("far");
    let (script, mut entry) = guest(&far);
    let old = far.join("old");
    fs::create_dir_all(&old).unwrap();
    let answer = json!({"hosts":[{"readable":true,"agents":[{"name":"old-copy"}]}]});
    write_ready_script(
        &old,
        "pg-spawnd",
        &format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\nprintf '%s' '{answer}'\n"),
    );
    // The measurement asks `mountpoint` about the drive: each PATH has one that leaves a mark.
    for (bin, mark) in [(far.join("bin"), "entry-tool"), (old.clone(), "file-tool")] {
        let body = format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\n: > '{}'\n",
            far.join(mark).display()
        );
        write_ready_script(&bin, "mountpoint", &body);
    }
    let drive = drive(&far, "drive");
    put(
        &far,
        "plangraph.env",
        format!(
            "PATH={}:/usr/bin:/bin\nPLANGRAPH_WORKTREE_MOUNTS={}\n",
            old.display(),
            drive.display()
        ),
    );
    entry["env_file"] = json!(far.join("plangraph.env"));
    let (view, journal) = collect(&home.path().join("near"), &script, &entry, &[]);
    let agents = &view["hosts"][1]["agents"];
    assert_eq!(agents[0]["name"], "run-far", "{view} {journal}");
    assert!(far.join("entry-tool").exists(), "{view} {journal}");
    assert!(!far.join("file-tool").exists(), "{view}");
}

/// A guest that hangs before `agents-view`, on its environment file, or in it, on a record.
#[test]
fn a_hanging_guest_leaves_no_process_after_the_time_limit() {
    for hang in ["plangraph.env", "state/runs/run-hung/record.json"] {
        let home = tempfile::tempdir().unwrap();
        let far = home.path().join("far");
        let (script, mut entry) = guest(&far);
        // Nothing writes to the pipe: whoever opens it waits.
        let pipe = far.join(hang);
        fs::create_dir_all(pipe.parent().unwrap()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        if hang == "plangraph.env" {
            entry["env_file"] = json!(pipe);
        }
        let near = home.path().join("near");
        let (view, _) = collect_within(&near, "2", &script, &entry, &[]);
        assert_eq!(view["hosts"][1]["reason"], "timeout", "{hang} {view}");
        let until = Instant::now() + Duration::from_secs(5);
        let mut left = processes_of(&far);
        while !left.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
            left = processes_of(&far);
        }
        for pid in &left {
            // SAFETY: a signal to a process of this test's own guest.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        assert!(left.is_empty(), "{hang}: {left:?}");
    }
}

#[test]
fn a_host_without_a_wsl_distribution_gets_one_shell_line() {
    let home = tempfile::tempdir().unwrap();
    // Its `env.PATH` belongs to a WSL guest only: it changes nothing here.
    let entry = json!({"ssh":"far.invalid","env":{"PATH":"/srv/my tools:/usr/bin"},
        "spawner_src":"/srv/tree","env_file":"/srv/far.env","state_dir":"/srv/state"});
    let (view, _) = collect(home.path(), &recording(home.path()), &entry, &[]);
    assert_eq!(view["hosts"][1]["readable"], true, "{view}");
    let line = "cd '/srv/tree' && set -a && . '/srv/far.env' && set +a && \
                PLANGRAPH_AGENTS_TIMEOUT_S=7 pg-spawnd agents-view --json --local \
                --state '/srv/state'";
    let expected = [&SSH_OPTIONS[..], &["far.invalid", line][..]].concat();
    assert_eq!(argv(home.path()), expected);
    assert_eq!(fs::read(home.path().join("stdin")).unwrap(), b"");
}

#[test]
fn old_peers_still_answer_without_the_private_option() {
    let answer = json!({"hosts":[{"readable":true,"agents":[],"resources":{}}]});
    let script = format!(
        r#"case "$*" in *wsl.exe*) request=$(cat);; *) request=$*;; esac
case "$request" in
  *--settings-receipts*) touch "$HOME/asked-for-receipts"; printf 'unknown or duplicate flag\n' >&2; exit 2;;
esac
printf '%s' '{answer}'"#
    );
    for distro in [Value::Null, json!("Ubuntu")] {
        let home = tempfile::tempdir().unwrap();
        let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree","wsl_distro":distro});
        let near = json!({"id":"near","aliases":[],"transport":"local","os":"linux",
            "state_dir":"/var/empty","caps":{"max_runs":1,"max_writers":1,
                "max_seats":1,"max_sessions":1,"mem_floor_mb":512},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":128,"roles":["implement"],"repos":{}});
        let mut far = near.clone();
        far["id"] = "far".into();
        put(
            home.path(),
            ".config/plangraph/hosts.json",
            json!({"version":1,"self":"near","hosts":[near,far]}),
        );
        let (view, _) = collect(home.path(), &script, &entry, &["--write"]);
        assert_eq!(view["hosts"][1]["readable"], true, "{view}");
        assert!(home.path().join("asked-for-receipts").exists());
        let bytes = fs::read(home.path().join(".local/state/plangraph/agents-view.json")).unwrap();
        let stored: Value = serde_json::from_slice(&bytes).unwrap();
        let loads = stored["settings_loads"].as_object();
        assert!(loads.into_iter().flatten().all(|(host, _)| host == "near"));
    }
}

/// The Windows shell joins the words, so the helper refuses a guest PATH with a space.
#[test]
fn a_guest_path_with_a_space_is_refused_before_ssh_starts() {
    let home = tempfile::tempdir().unwrap();
    let entry = json!({"ssh":"win.invalid","wsl_distro":"Ubuntu",
        "env":{"PATH":"/srv/my tools:/usr/bin"},"spawner_src":"/srv/tree"});
    let (view, journal) = collect(home.path(), &recording(home.path()), &entry, &[]);
    assert_eq!(view["hosts"][1]["reason"], "invalid_response", "{view}");
    assert!(!home.path().join("argv").exists(), "ssh was started");
    assert!(
        journal.contains("far: no command for it: invalid WSL PATH"),
        "{journal}"
    );
}

/// What a remote program leaves on stderr: the journal gets the last line, the file nothing.
#[test]
fn the_exit_code_of_ssh_names_the_reason_and_only_the_journal_gets_the_last_line() {
    // Built from pieces, so that this source holds no token.
    let secret = ["gh", "p_", &"b1".repeat(18)].concat();
    for (code, reason) in [
        (255, "ssh_failed"),
        (1, "invalid_response"),
        // An older binary that does not know the verb.
        (2, "invalid_response"),
        (127, "invalid_response"),
        // `timeout` on the other side ended the program at its limit, or had to kill it.
        (124, "timeout"),
        (137, "timeout"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let long = "word ".repeat(80);
        let script = format!(
            "echo 'earlier line' >&2\necho 'last-words {secret} {long}' >&2\necho >&2\nexit {code}"
        );
        let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree"});
        let (view, journal) = collect(home.path(), &script, &entry, &["--write"]);
        assert_eq!(view["hosts"][1]["reason"], reason, "{code} {view}");
        let lines: Vec<_> = journal.lines().filter(|l| l.contains("far:")).collect();
        assert_eq!(lines.len(), 1, "{journal}");
        let (head, text) = lines[0].split_once("last-words").expect(&journal);
        assert!(head.contains(&format!("exit status: {code}")), "{journal}");
        assert!(
            "last-words".len() + text.chars().count() == 300,
            "{journal}"
        );
        assert!(!journal.contains(&secret), "{journal}");
        assert!(!journal.contains("earlier line"), "{journal}");
        let file = home.path().join(".local/state/plangraph/agents-view.json");
        let stored = fs::read_to_string(file).unwrap();
        assert!(stored.contains(reason), "{stored}");
        for text in [stored, view.to_string()] {
            assert!(!text.contains("last-words"), "{text}");
        }
    }
}

#[test]
fn an_ssh_that_does_not_start_is_ssh_failed() {
    let home = tempfile::tempdir().unwrap();
    put(home.path(), "words.txt", "# none\n");
    put(
        home.path(),
        "overflow.json",
        json!({"hosts":{"far":{"ssh":"far.invalid","spawner_src":"/srv/tree"}}}),
    );
    let mut run = command(home.path(), "/nonexistent");
    run.args(["agents-view", "--json"]);
    let output = finished(run);
    let view: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["hosts"][1]["reason"], "ssh_failed", "{view}");
    let journal = String::from_utf8(output.stderr).unwrap();
    assert!(journal.contains("far: ssh did not start"), "{journal}");
}

/// The whole text is redacted before its last line is taken: a line of a key stays secret under
/// a header far above it, and where the text is too long to keep, only the exit code is written.
#[test]
fn no_line_of_a_key_reaches_the_journal() {
    // Built from pieces, so that no scanner finds a key in this source.
    let header = ["-----BEGIN ", "PRIVATE", " KEY-----"].concat();
    for (lines, end) in [(3, "exit status: 1: [REDACTED]"), (8000, "exit status: 1")] {
        let home = tempfile::tempdir().unwrap();
        // Lines of letters: none is a secret without the header above it. No footer follows.
        let script = format!(
            "echo '{header}' >&2\ni=0\nwhile [ $i -lt {lines} ]; do\n\
             echo 'synthetic body' >&2\ni=$((i+1))\ndone\nexit 1"
        );
        let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree"});
        let (view, journal) = collect(home.path(), &script, &entry, &[]);
        assert_eq!(view["hosts"][1]["reason"], "invalid_response", "{view}");
        assert!(!journal.contains("synthetic body"), "{journal}");
        let line = journal
            .lines()
            .find(|l| l.contains("far:"))
            .expect(&journal);
        assert!(line.ends_with(end), "{lines} lines: {journal}");
    }
}

#[test]
fn an_ssh_that_fails_fast_is_asked_once_more_and_one_that_is_slow_is_not() {
    let answer = json!({"hosts":[{"readable":true,"agents":[],"resources":{}}]});
    let second = format!("[ $(wc -l < calls) -lt 2 ] || {{ printf '%s' '{answer}'; exit 0; }}");
    for (then, calls, reason) in [
        (
            format!("{second}\necho dropped >&2\nexit 255"),
            2,
            Value::Null,
        ),
        ("echo dropped >&2\nexit 255".into(), 2, json!("ssh_failed")),
        // What counts is when ssh ended, not how long its messages were waited for after that.
        (
            format!("{second}\nsleep 2.6\nsleep 3 >/dev/null &\nexit 255"),
            2,
            Value::Null,
        ),
        // A computer that is away lets the connection time out: it is asked once.
        ("sleep 4\nexit 255".into(), 1, json!("ssh_failed")),
        ("exit 1".into(), 1, json!("invalid_response")),
    ] {
        let home = tempfile::tempdir().unwrap();
        let script = format!("cd '{}'\necho x >> calls\n{then}", home.path().display());
        let entry = json!({"ssh":"far.invalid","spawner_src":"/srv/tree"});
        let (view, journal) = collect(home.path(), &script, &entry, &[]);
        assert_eq!(view["hosts"][1]["reason"], reason, "{then} {view}");
        let made = fs::read_to_string(home.path().join("calls")).unwrap();
        assert_eq!(made.lines().count(), calls, "{then}");
        // One line for the host, also when only the first try failed.
        let lines: Vec<_> = journal.lines().filter(|l| l.contains("far:")).collect();
        assert_eq!(lines.len(), 1, "{then} {journal}");
        let recovered = lines[0].contains("the second try answered");
        assert_eq!(recovered, reason.is_null(), "{journal}");
    }
}
