//! How the collector reaches another host over SSH, and what it says when that host gives nothing.
#![cfg(target_os = "linux")]
#[path = "agents_view_support/mod.rs"]
mod support;

use pg_worker_core::executable_test_support::write_ready_script;
use serde_json::{json, Value};
use std::{fs, path::Path};
use support::{command, finished, put};

/// Run the collector in `home`, whose `ssh` is `script`, against the one host `entry`.
/// Returns the printed inventory and what the collector wrote to its journal.
fn collect(home: &Path, script: &str, entry: &Value, flags: &[&str]) -> (Value, String) {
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
        .env("PLANGRAPH_AGENTS_TIMEOUT_S", "7");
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
                "argv":["pg-spawnd","agents-view","--json","--local","--state","/srv/worker state"],
                "env":{"PLANGRAPH_AGENTS_TIMEOUT_S":"7"}}]})
    );
}

/// The whole way with the real step runner: only ssh and `wsl.exe` are stand-ins.
#[test]
fn the_guest_answers_through_the_real_step_runner() {
    let home = tempfile::tempdir().unwrap();
    let near = home.path().join("near");
    let far = home.path().join("far");
    put(
        &far,
        "state/runs/run-far/record.json",
        json!({"run_id":"run-far","status":"running"}),
    );
    put(&far, "words.txt", "# none\n");
    fs::create_dir_all(far.join("src")).unwrap();
    let guest = far.join("bin");
    fs::create_dir_all(&guest).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_pg-spawnd"), guest.join("pg-spawnd")).unwrap();
    // Like `wsl.exe --distribution D --exec PROGRAM ARG...`: no shell reads the words.
    write_ready_script(
        &guest,
        "wsl.exe",
        "#!/bin/sh\n[ $# -gt 3 ] || exit 0\nshift 3\nexec \"$@\"\n",
    );
    // Like the SSH server of the host: it starts the words that follow the destination.
    let script = format!(
        "while [ \"$1\" != -- ]; do shift; done\nshift 2\n\
         exec env -i HOME='{0}' HOSTNAME=far PATH='{0}/bin:/usr/bin:/bin' \
         PLANGRAPH_SCRUB_WORDS='{0}/words.txt' \"$@\"",
        far.display()
    );
    let entry = json!({"ssh":"win.invalid","wsl_distro":"Ubuntu",
        "env":{"PATH":format!("{}:/usr/bin:/bin", guest.display())},
        "spawner_src":far.join("src"),"state_dir":far.join("state")});
    let (view, journal) = collect(&near, &script, &entry, &[]);
    let host = &view["hosts"][1];
    assert_eq!(host["readable"], true, "{view} {journal}");
    assert_eq!(host["agents"][0]["name"], "run-far", "{view}");
    assert!(host["resources"]["cores"].is_object(), "{view}");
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
        (127, "invalid_response"),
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
