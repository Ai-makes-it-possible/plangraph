#![cfg(target_os = "linux")]
//! The wrapper runs the fixture writer from a private state directory.

mod common;

use common::{init_git, rig, write, Rig};
use pg_session_resume::host::Host;
use pg_session_resume::launch::{read_claim_sidecar, Claim, ClaimProcess, Identity};
use pg_session_resume::record::load_all;
use pg_session_resume::system::{proc_start_ticks, start_wrapper, System};
use pg_worker_core::executable_test_support::write_ready_executable;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

const CLAIM: &str = "test-claim";
const PROMPT: &str = "Fix café's test.\n$(literal)\n";

struct Launch {
    r: Rig,
    state: PathBuf,
    program: PathBuf,
    sidecar: PathBuf,
    output: PathBuf,
    head: String,
}

impl Launch {
    /// Set up a stopped OpenCode writer with a pending claim and a fixture executable.
    fn new(hold: bool) -> Self {
        let r = rig("writer", json!({}));
        let state = r._dir.path().join("state");
        let program = r._dir.path().join("opencode");
        let output = r._dir.path().join("out");
        let head = init_git(&r.wt);
        let worktree = System {
            proc_root: "/proc".into(),
            exit_wait_ms: 0,
            log_file: state.join("session-lifecycle.log"),
            log_failed: false,
        }
        .worktree_id(&r.wt)
        .unwrap();
        let sidecar = state.join("launch/resume-claims/test-claim.json");
        fs::create_dir_all(state.join("launch/sessions")).unwrap();
        fs::write(
            state.join("launch/sessions/writer.json"),
            json!({
                "session_name": "writer", "agent": "opencode", "opencode_session": "session",
                "lane": "lane-a", "state": "stopped", "cwd": r.wt, "ts": 1000,
                "resume": {
                    "launch_ts": 1000, "handle": "session", "head": head, "round": 0, "worktree":worktree,
                    "claim": {"id": CLAIM, "lane": "lane-a", "round": 1, "head": head,
                        "cwd": r.wt, "offset": 0, "number":1, "claimed_at":1000}
                }
            })
            .to_string(),
        )
        .unwrap();
        write(&r, "lane-a.status", &format!("HEAD: {head}\n"));
        write(&r, "lane-a.findings.0000000001.head", &format!("{head}\n"));
        write(&r, "lane-a.findings.0000000001.txt", PROMPT);
        let script = "#!/bin/sh\nset -eu\ntest \"$#\" -eq 5 || exit 0\ncp \"$FIXTURE_SIDECAR\" \"$FIXTURE_OUTPUT.owner\"\nprintf '%s\\n' \"$PG_RESUME_CLAIM\" \"$1\" \"$2\" \"$3\" \"$4\" > \"$FIXTURE_OUTPUT.args\"\nprintf '%s' \"$5\" > \"$FIXTURE_OUTPUT\"\n";
        let gate = "left=300\nwhile test \"$left\" -gt 0 && test -d \"$FIXTURE_DIR\"; do\n  test ! -f \"$FIXTURE_OUTPUT.release\" || exit 7\n  sleep .1\n  left=$((left - 1))\ndone\n";
        write_ready_executable(
            &program,
            format!("{script}{}exit 7\n", if hold { gate } else { "" }),
        );
        Self {
            r,
            state,
            program,
            sidecar,
            output,
            head,
        }
    }

    /// Make the wrapper command inherit just this fixture's search path and record locations.
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pg-session-resume"));
        cmd.args(["launch", "--claim", CLAIM, "--state"])
            .arg(&self.state)
            .arg("--pr-dir")
            .arg(&self.r.cfg.pr_dir)
            .current_dir(&self.r.wt)
            .env("PG_RESUME_CLAIM", CLAIM);
        self.configure(&mut cmd);
        cmd
    }

    /// Apply fixture-only program and output paths to either launcher.
    fn configure(&self, cmd: &mut Command) {
        cmd.env(
            "PATH",
            format!("{}:/usr/bin:/bin", self.program.parent().unwrap().display()),
        )
        .env("FIXTURE_DIR", self.r._dir.path())
        .env("FIXTURE_SIDECAR", &self.sidecar)
        .env("FIXTURE_OUTPUT", &self.output);
    }

    /// The claim instance the fixture saved in its stopped record.
    fn claim(&self) -> Claim {
        Claim {
            id: CLAIM.into(),
            lane: "lane-a".into(),
            round: 1,
            head: self.head.clone(),
            cwd: self.r.wt.clone(),
            offset: 0,
        }
    }

    /// Inspect real procfs without consulting a user's session state.
    fn host(&self) -> System {
        System {
            proc_root: "/proc".into(),
            exit_wait_ms: 0,
            log_file: self.state.join("session-lifecycle.log"),
            log_failed: false,
        }
    }

    /// Wait for this fixture's child to copy the owner record and publish its argv.
    fn started(&self, child: &mut Child) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(data) = fs::read(&self.sidecar) {
                let value: Value = serde_json::from_slice(&data).unwrap();
                if value["spawned"] == true && self.output.is_file() {
                    return value;
                }
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "wrapper exited before publishing"
            );
            assert!(Instant::now() < deadline, "wrapper never published");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Let the fixture writer exit and join its wrapper.
    fn finish(&self, mut child: Child) -> Value {
        fs::write(self.output.with_extension("release"), "").unwrap();
        assert!(child.wait().unwrap().success());
        common::read(&self.sidecar)
    }
}

/// The live process must agree with each of the recorded claim pins.
#[test]
fn adoption_needs_claim_env_cwd_and_start_time() {
    let launch = Launch::new(true);
    let mut child = launch.command().spawn().unwrap();
    launch.started(&mut child);
    let sidecar = read_claim_sidecar(&launch.state, CLAIM).unwrap().unwrap();
    let identity = sidecar.child.unwrap();
    let host = launch.host();
    let claim = launch.claim();
    assert_eq!(host.claim_process(identity, &claim), ClaimProcess::Matches);
    assert_eq!(
        host.claim_process(
            Identity {
                start: identity.start + 1,
                ..identity
            },
            &claim
        ),
        ClaimProcess::Reused
    );
    assert_eq!(
        host.claim_process(
            identity,
            &Claim {
                cwd: launch.state.clone(),
                ..claim.clone()
            }
        ),
        ClaimProcess::Mismatch
    );
    assert_eq!(
        host.claim_process(
            identity,
            &Claim {
                id: "another-claim".into(),
                ..claim
            }
        ),
        ClaimProcess::Mismatch
    );
    launch.finish(child);
}

/// Similar command lines supply no claim evidence.
#[test]
fn unrelated_shell_with_handle_and_resume_flag_is_never_adopted() {
    let launch = Launch::new(false);
    let mut unrelated = Command::new("sh")
        .args(["-c", "read -r ignored", "fixture", "--resume", "session"])
        .stdin(std::process::Stdio::piped())
        .env_remove("PG_RESUME_CLAIM")
        .current_dir(&launch.r.wt)
        .spawn()
        .unwrap();
    let pid = unrelated.id();
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let start = proc_start_ticks(&stat).unwrap();
    let observed = launch
        .host()
        .claim_process(Identity { pid, start }, &launch.claim());
    // The command is the test's own child, blocked in the shell's read builtin.
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
    assert_eq!(observed, ClaimProcess::Mismatch);
}

/// The subprocess that stands in for a tick and calls the production group launcher.
#[test]
#[ignore = "helper run by killed_tick_leaves_a_recoverable_launch"]
fn fixture_tick() {
    let get = |key| PathBuf::from(std::env::var_os(key).unwrap());
    let claim: Claim = serde_json::from_str(&std::env::var("FIXTURE_CLAIM").unwrap()).unwrap();
    let mut child = start_wrapper(
        PathBuf::from(env!("CARGO_BIN_EXE_pg-session-resume")).as_path(),
        &get("FIXTURE_STATE"),
        &get("FIXTURE_PR"),
        &claim,
    )
    .unwrap();
    child.wait().unwrap();
}

/// Killing the supervisor leaves the wrapper, its lock and its exit receipt recoverable.
#[test]
fn killed_tick_leaves_a_recoverable_launch() {
    let launch = Launch::new(true);
    let mut tick = Command::new(std::env::current_exe().unwrap());
    tick.args(["--ignored", "--exact", "fixture_tick"])
        .env(
            "FIXTURE_CLAIM",
            serde_json::to_string(&launch.claim()).unwrap(),
        )
        .env("FIXTURE_STATE", &launch.state)
        .env("FIXTURE_PR", &launch.r.cfg.pr_dir);
    launch.configure(&mut tick);
    let mut tick = tick.spawn().unwrap();
    let owned = launch.started(&mut tick);
    tick.kill().unwrap();
    tick.wait().unwrap();
    let sidecar = read_claim_sidecar(&launch.state, CLAIM).unwrap().unwrap();
    let wrapper = sidecar.wrapper;
    assert_eq!(
        launch.host().claim_process(wrapper, &launch.claim()),
        ClaimProcess::Matches
    );
    // SAFETY: getpgid only reads the group of the wrapper we just identified.
    assert_eq!(
        unsafe { libc::getpgid(wrapper.pid as i32) },
        wrapper.pid as i32
    );
    let replacement = launch.sidecar.with_extension("replacement");
    fs::write(&replacement, owned.to_string()).unwrap();
    fs::rename(replacement, &launch.sidecar).unwrap();
    let duplicate = launch.command().output().unwrap();
    assert!(!duplicate.status.success());
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("claim-lock-busy"));
    assert_eq!(common::read(&launch.sidecar), owned);
    fs::write(launch.output.with_extension("release"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let settled = read_claim_sidecar(&launch.state, CLAIM).unwrap().unwrap();
        if let Some(exit) = settled.exit {
            assert_eq!(exit.code, Some(7));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "orphaned wrapper never recorded exit"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The child sees a persisted wrapper identity and the exact argv.
#[test]
fn sidecar_has_wrapper_identity_before_child_argv_is_delivered() {
    let launch = Launch::new(false);
    let result = launch.command().output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let owner = common::read(&launch.output.with_extension("owner"));
    assert!(owner["wrapper"]["pid"].as_u64().unwrap() > 1);
    assert!(owner["wrapper"]["start"].as_u64().unwrap() > 0);
    assert_eq!(owner["wrapper"], common::read(&launch.sidecar)["wrapper"]);
    assert_eq!(owner["exec_pending"], true);
    assert_eq!(
        fs::read_to_string(launch.output.with_extension("args")).unwrap(),
        "test-claim\nrun\n--session\nsession\n--\n"
    );
    assert_eq!(fs::read_to_string(launch.output).unwrap(), PROMPT);
}

/// A child that exits quickly still has a start time and a terminal receipt.
#[test]
fn sidecar_records_child_exit_after_writer_exited() {
    let launch = Launch::new(false);
    let result = launch.command().output().unwrap();
    assert!(result.status.success(), "{result:?}");
    let sidecar = common::read(&launch.sidecar);
    assert_eq!(sidecar["claim"], CLAIM);
    assert_eq!(sidecar["spawned"], true);
    assert!(sidecar["child"]["pid"].as_u64().unwrap() > 1);
    assert!(sidecar["child"]["start"].as_u64().unwrap() > 0);
    assert_eq!(sidecar["exit"]["code"], 7);
    let duplicate = launch.command().output().unwrap();
    assert!(
        !duplicate.status.success(),
        "a completed claim cannot launch twice"
    );
    assert!(String::from_utf8_lossy(&duplicate.stderr).contains("claim-already-owned"));
    assert_eq!(common::read(&launch.sidecar), sidecar);
}

/// The canonical record loader excludes all claim receipts.
#[test]
fn sidecar_is_not_loaded_as_a_launch_record() {
    let launch = Launch::new(false);
    let result = launch.command().output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(launch.sidecar.is_file());
    let records = load_all(&launch.state.join("launch/sessions"));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].label(), "writer");
}

/// Invalid claim evidence or a failed owner publication keeps argv from the child.
#[test]
fn launch_refuses_a_tampered_pair_or_failed_owner_write_before_argv_delivery() {
    for cause in [
        "prompt-contains-nul",
        "claim-sidecar-write",
        "worktree-dirty",
    ] {
        let launch = Launch::new(false);
        match cause {
            "claim-sidecar-write" => {
                fs::create_dir_all(launch.sidecar.with_extension("json.tmp")).unwrap()
            }
            "worktree-dirty" => {
                fs::write(launch.r.wt.join("untracked"), "change after claim").unwrap()
            }
            _ => write(&launch.r, "lane-a.findings.0000000001.txt", "\0"),
        }
        let result = launch.command().output().unwrap();
        assert!(!result.status.success(), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(cause), "{stderr}");
        assert!(!launch.output.exists());
    }
}

#[path = "launch/argv.rs"]
mod argv;
