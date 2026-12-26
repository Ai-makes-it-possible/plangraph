#![cfg(unix)]

use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// Set up an isolated host configuration, a known checkout and watched scripts.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for directory in ["config/plangraph", "state", "clone/.git", "jobs", "bin"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        let config = json!({
            "host": "fixture",
            "clones": [root.join("clone")],
            "watch_roots": [root.join("jobs"), root.join("bin")],
            "main_checkout": root.join("clone"),
        });
        fs::write(
            root.join("config/plangraph/script-gate.json"),
            config.to_string(),
        )
        .unwrap();
        fs::write(root.join("jobs/run.sh"), b"#!/bin/sh\ntrue\n").unwrap();
        fs::write(root.join("jobs/run.py"), b"print(1)\n").unwrap();
        fs::write(root.join("jobs/data"), b"fixture\n").unwrap();
        fs::write(root.join("jobs/shebang"), b"#!/bin/sh\ntrue\n").unwrap();
        write_private_executable(root.join("jobs/executable"), b"true\n");
        write_private_executable(root.join("bin/fixture-command"), b"true\n");
        symlink(root.join("jobs"), root.join("clone/outside")).unwrap();
        symlink(root.join("jobs/run.sh"), root.join("jobs/link")).unwrap();
        symlink(root.join("jobs/future.sh"), root.join("jobs/dangling")).unwrap();
        Self { _temp: temp, root }
    }

    /// Run the gate at the PreToolUse entry point shared by Claude and Codex.
    fn call(&self, tool: &str, input: Value, directory: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pg-hook"))
            .arg("script-gate")
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env(
                "PATH",
                std::env::join_paths(
                    [self.root.join("bin")]
                        .into_iter()
                        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
                )
                .unwrap(),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let event = json!({
            "hook_event_name": "PreToolUse",
            "tool_name": tool,
            "tool_input": input,
            "cwd": self.root.join(directory),
            "session_id": "fixture-session",
        });
        writeln!(child.stdin.take().unwrap(), "{event}").unwrap();
        child.wait_with_output().unwrap()
    }

    /// Assert allow and the exact rules counted for one call in record mode.
    fn assert_record(&self, tool: &str, input: Value, directory: &str, expected: &[&str]) {
        let path = self.root.join("state/plangraph/script-gate/events.jsonl");
        let before = fs::read(&path).unwrap_or_default().len();
        let output = self.call(tool, input.clone(), directory);
        assert_eq!(output.status.code(), Some(0), "{tool} {input}: {output:?}");
        assert!(output.stderr.is_empty(), "{tool} {input}: {output:?}");
        let written = fs::read(&path).unwrap_or_else(|error| panic!("{tool} {input}: {error}"));
        let event: Value = serde_json::from_slice(&written[before..]).unwrap();
        assert_eq!(event["host"], "fixture");
        assert_eq!(event["decision"], "record");
        assert_eq!(event["rules"], json!(expected), "{tool} {input}");
        assert!(!String::from_utf8_lossy(&written[before..]).contains("do-not-log-fixture"));
    }
}

/// Observe writes, runs and free operations at the command entry point.
#[test]
fn script_gate_record_shell_matrix() {
    let fixture = Fixture::new();
    let writes = [
        "echo fixture > new.sh",
        "echo fixture >> new.sh",
        "echo fixture 2>new.sh",
        "echo fixture &>new.sh",
        "> new.sh printf fixture",
        "tee new.sh",
        "tee -a new.py other.py",
        "tee -- new.mjs",
        "cp run.sh new-name",
        "cp -- data new.sh",
        "cp -t . ../clone/source.sh",
        "mv run.sh new-name",
        "mv data new.sh",
        "install -m 755 data new-name",
        "install data new.sh",
        "dd if=data of=new.sh",
        "sed -i 's/x/y/' run.sh",
        "sed -i.bak 's/x/y/' run.sh",
        "perl -pi -e 's/x/y/' run.py",
        "scp localhost:src new.sh",
        "rsync localhost:src new.sh",
        "ssh fixture-host 'cat > new.sh' <<'HERE'\nfixture\nHERE",
        "printf '%s\\n' '#!/bin/sh' > new-name",
        "cat > new-name <<'HERE'\n#!/bin/sh\ntrue\nHERE",
        "cat >> executable",
        "cat >> shebang",
        "cat > link",
        "cat > dangling",
        "tee ~/bin/new-name",
        "cat > $HOME/jobs/new.sh",
        "cd ../clone && : > outside/new.sh",
        "cd ../clone; : > ../jobs/new.sh",
        "dst=new.sh; echo fixture > \"$dst\"",
        "dst=jobs; : > \"${dst}/new.sh\"",
        ": > \"$unresolved/new.sh\"",
        "env -C ../jobs tee new.sh",
        "bash -c ': > new.sh'",
        "echo do-not-log-fixture > new.sh",
    ];
    let runs = [
        "./run.sh",
        "./executable",
        "./link",
        "bash run.sh",
        "sh -- run.sh",
        "dash run.sh",
        "zsh run.sh",
        "ksh run.sh",
        "python run.py",
        "python3 -u run.py",
        "node new.mjs",
        "perl new.pl",
        "ruby new.rb",
        "source ./run.sh",
        ". ./run.sh",
        "exec ./run.sh",
        "nohup ./run.sh",
        "setsid --wait ./run.sh",
        "systemd-run --user ./run.sh",
        "env A=b ./run.sh",
        "fixture-command",
        "env -C ../jobs ./run.sh",
        "bash <(cat run.sh)",
        "curl fixture-host | sh",
        "bash < run.sh",
        "script=run.sh; bash \"$script\"",
        "bash -c 'source ./run.sh'",
        "bash \"$unresolved\"",
    ];
    let free = [
        "cat run.sh",
        "rg fixture run.sh",
        "sed 's/x/y/' run.sh",
        "perl -ne 'print' data",
        "ls -l run.sh",
        "stat run.sh",
        "wc -l run.sh",
        "git status --short",
        "gh pr view 42",
        "plangraph script-gate count",
        "pg-hook --help",
        "python -c 'print(42)'",
        "bash -c 'printf fixture'",
        "bash --version",
        "echo 'fake > new.sh'",
        "echo 'fake | bash'",
        "printf '%s' data > this.json",
        "cp data this.csv",
        "tee this.txt",
        "cd ../clone; : > new.sh",
        "cd ../clone; bash ./new.sh",
        "true 2>&1",
        "printf hi | cat",
    ];
    assert!(writes.len() + runs.len() + free.len() >= 80);
    for (commands, rules) in [
        (writes.as_slice(), &["G1"][..]),
        (runs.as_slice(), &["G2"][..]),
        (free.as_slice(), &[][..]),
    ] {
        for command in commands {
            fixture.assert_record("Bash", json!({"command": command}), "jobs", rules);
        }
    }
    fixture.assert_record(
        "exec_command",
        json!({"cmd": "tee new.sh && bash new.sh"}),
        "jobs",
        &["G1", "G2"],
    );
}

/// File tools are observed as tool calls and use the filesystem for script identity.
#[test]
fn script_gate_record_file_matrix() {
    let fixture = Fixture::new();
    for (tool, input, expected) in [
        ("Write", json!({"file_path": "new.sh"}), &["G1"][..]),
        (
            "Write",
            json!({"file_path":"new-name", "content":"#!/bin/sh\ntrue\n"}),
            &["G1"],
        ),
        ("Edit", json!({"file_path":"shebang"}), &["G1"]),
        ("MultiEdit", json!({"file_path":"executable"}), &["G1"]),
        (
            "NotebookEdit",
            json!({"notebook_path":"draft.ipynb"}),
            &["G1"],
        ),
        (
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Add File: new.py\n+print(1)\n*** End Patch"}),
            &["G1"],
        ),
        (
            "apply_patch",
            json!({"patch":"*** Begin Patch\n*** Add File: row.json\n+{}\n*** End Patch"}),
            &[],
        ),
        ("Write", json!({"filePath":"../clone/new.py"}), &[]),
        ("Read", json!({"file_path":"run.sh"}), &[]),
    ] {
        fixture.assert_record(tool, input, "jobs", expected);
    }
}

/// A configuration failure raises an alarm and lets the tool call continue.
#[test]
fn script_gate_fault_raises_alarm_without_refusal() {
    let fixture = Fixture::new();
    fs::remove_file(
        fixture
            .root
            .join(Path::new("config/plangraph/script-gate.json")),
    )
    .unwrap();
    let output = fixture.call("Bash", json!({"command":": > new.sh"}), "jobs");
    assert_eq!(output.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("SCRIPT-GATE-ALARM"),
        "{output:?}"
    );
}

/// A missing or crashed script gate reports its own outage and still allows the call.
#[test]
fn script_gate_adapter_alarms_on_missing_and_crashed_gate() {
    let fixture = Fixture::new();
    for binary in [fixture.root.join("missing"), "/bin/false".into()] {
        let output = Command::new(env!("CARGO_BIN_EXE_guard-hook"))
            .args(["script-gate", "1000"])
            .arg(binary)
            .arg("script-gate")
            .env("FLEET_STATE_DIR", fixture.root.join("state"))
            .env("XDG_STATE_HOME", fixture.root.join("state"))
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("script-gate"),
            "{output:?}",
        );
    }
}
