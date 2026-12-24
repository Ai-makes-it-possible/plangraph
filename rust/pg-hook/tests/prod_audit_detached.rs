#![cfg(unix)]
//! The installed HEAD audit never holds a Git operation, whatever its processes do. The installer
//! under test is `src/plangraph/fleet_sync/drift.py`, the runtime it installs is
//! `src/plangraph/fleet_sync/head_audit.py`.
#![cfg(target_os = "linux")]
#[cfg(test)]
#[path = "../../test_support/python.rs"]
mod test_python;

mod prod_audit_support;

use prod_audit_support::*;
use serde_json::json;
use std::{
    fs, io,
    io::{BufRead, Read, Seek, Write},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[test]
fn an_unresponsive_audit_holds_neither_a_hook_nor_git() {
    for invocation in ["post-checkout", "reference-transaction", "git"] {
        let checkout = Checkout::new(1);
        let sha = checkout.run(&["rev-parse", "HEAD"]);
        let pidfile = checkout.file("audit-pid");
        let _reap = checkout.reap(pidfile.clone());
        // A supervisor no catchable signal stops, as one waiting on an unkillable child.
        let path = checkout.path_with(
            "timeout",
            &format!(
                "#!/bin/sh\n[ $# -gt 0 ] || exit 0\ntrap '' TERM ALRM\n\
                 echo $$ > {0}.tmp && mv {0}.tmp {0}\necho 'audit stdout'\n\
                 echo 'audit stderr' >&2\nwhile :; do sleep 60; done\n",
                pidfile.display()
            ),
        );
        let (mut command, input) = match invocation {
            "git" => {
                let mut git = checkout.command("git");
                git.args(["checkout", "--detach", &sha]);
                (git, String::new())
            }
            "post-checkout" => {
                let mut hook = checkout.command(checkout.hook(invocation));
                hook.args([&sha, &sha, "1"]);
                (hook, String::new())
            }
            _ => {
                let mut hook = checkout.command(checkout.hook(invocation));
                hook.arg("committed");
                (hook, format!("{sha} {sha} HEAD\n"))
            }
        };
        let child = command
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let out = finish(child, &input);
        assert!(out.status.success(), "{invocation}: {out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("audit stdout"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("audit stderr"));
        let pid = until("the audit to start", || pids(&pidfile).first().copied());
        assert_ne!(
            session(&pid.to_string()),
            session("self"),
            "the audit has its own session"
        );
        assert!(checkout.terminate(pid));
        assert!(
            running(pid) && checkout.holds(pid),
            "{invocation}: the audit outlives the hook and Git"
        );
        assert_eq!(checkout.run(&["rev-parse", "HEAD"]), sha);
    }
}

#[test]
fn the_teardown_spares_a_recorded_id_that_is_not_a_process_of_the_checkout() {
    let checkout = Checkout::new(1);
    let pidfile = checkout.file("reused-pid");
    // Somebody else's process under an id the fixture recorded.
    let mut other = Command::new("cat")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // A group of the checkout: a recorded leader and its unrecorded member.
    let mut leader = checkout
        .command("sh")
        .args(["-c", "sleep 60 & echo $!; wait"])
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let mut line = String::new();
    io::BufReader::new(leader.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let member = line.trim().parse().unwrap();
    fs::write(&pidfile, format!("{} {}", other.id(), leader.id())).unwrap();
    assert!(!checkout.holds(other.id()) && !checkout.terminate(other.id()));
    drop(checkout.reap(pidfile));
    assert_eq!(leader.wait().unwrap().code(), None, "the leader ran on");
    until("the member to end", || (!running(member)).then_some(()));
    // A killed process answers nothing.
    let mut input = other.stdin.take().unwrap();
    input.write_all(b"alive\n").ok();
    drop(input);
    assert_eq!(other.wait_with_output().unwrap().stdout, b"alive\n");
}

#[test]
fn a_detached_runtime_still_has_an_external_deadline() {
    let checkout = Checkout::new(1);
    let pidfile = checkout.file("runtime-pid");
    let _reap = checkout.reap(pidfile.clone());
    // Ignores what it can; descriptor 9 keeps the audit slot through `timeout`.
    checkout.replace_interpreter(|_| {
        format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\ntrap '' TERM ALRM\n: <&9\n\
             pwd -P > {0}.cwd\necho $$ > {0}.tmp && mv {0}.tmp {0}\nexec sleep 60\n",
            pidfile.display()
        )
    });
    let sha = checkout.run(&["rev-parse", "HEAD"]);
    let start = Instant::now();
    let mut git = checkout.command("git");
    git.args(["checkout", "--detach", &sha]);
    let out = bounded(git);
    assert!(out.status.success(), "{out:?}");
    assert!(start.elapsed() < GIT_LIMIT);
    let pid = until("the runtime to start", || pids(&pidfile).first().copied());
    // Only a process of the checkout can be told from a later one under its id.
    let cwd = fs::read_to_string(checkout.file("runtime-pid.cwd")).unwrap();
    assert!(Path::new(cwd.trim()).starts_with(&checkout.repo), "{cwd}");
    until("the external one-second deadline", || {
        (!checkout.holds(pid)).then_some(())
    });
}

#[test]
fn the_installer_upgrades_prior_foreground_stubs() {
    for form in ["snapshots", "detached", "bounded", "unbounded"] {
        let checkout = Checkout::new(1);
        for name in HOOKS {
            let stub = released_v2(name, &fs::read_to_string(checkout.hook(name)).unwrap());
            // Installed stubs from before the ancestor snapshots.
            let cut = stub.find("# Capture ancestors").unwrap();
            let launch = stub.find("setsid timeout ").unwrap();
            let prior = format!("{}{}", &stub[..cut], &stub[launch..])
                .replace(" \"$@\" </dev/null", " </dev/null");
            let foreground = prior
                .replace("command -v setsid >/dev/null 2>&1 || exit 0\n", "")
                .replacen("setsid timeout ", "timeout ", 1)
                .replace(" &\nexit 0\n", " || true\nexit 0\n");
            let unbounded = foreground
                .replace("command -v timeout >/dev/null 2>&1 || exit 0\n", "")
                .replacen("timeout -s KILL 1 ", "", 1);
            let old = match form {
                "snapshots" => stub,
                "detached" => prior,
                "bounded" => foreground,
                _ => unbounded,
            };
            fs::write(checkout.hook(name), old).unwrap();
        }
        checkout.install();
        checkout.install();
        for name in HOOKS {
            let hook = fs::read_to_string(checkout.hook(name)).unwrap();
            assert!(hook.contains("HEAD audit v3:"), "{form}");
            assert!(hook.contains("setsid timeout -s KILL 1 "), "{form}");
            assert!(hook.contains("2>&1 &\nexit 0\n"), "{form}");
        }
    }
}

#[test]
fn quick_detached_moves_keep_the_previous_commit() {
    let checkout = Checkout::new(2);
    let second = checkout.run(&["rev-parse", "HEAD"]);
    let first = checkout.run(&["rev-parse", "HEAD~1"]);
    checkout.logged(1);
    fs::remove_file(checkout.state.join("head-moves.jsonl")).unwrap();
    // Every runtime sees the final reflog line if it reads the reflog after the detach.
    checkout.replace_interpreter(|real| {
        format!("#!/bin/sh\n[ $# -gt 0 ] || exit 0\nsleep 0.25\nexec {real} \"$@\"\n")
    });
    for sha in [&first, &second, &first] {
        checkout.run(&["checkout", "--detach", sha]);
    }
    let mut moves: Vec<_> = checkout
        .logged(3)
        .iter()
        .map(|row| {
            (
                row["old_sha"].as_str().unwrap().to_owned(),
                row["new_sha"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    moves.sort();
    let mut expected = vec![
        (second.clone(), first.clone()),
        (first.clone(), second.clone()),
        (second, first),
    ];
    expected.sort();
    assert_eq!(moves, expected);
}

#[test]
fn the_count_of_runtimes_stalled_on_log_io_is_capped() {
    let checkout = Checkout::new(2);
    let second = checkout.run(&["rev-parse", "HEAD"]);
    let first = checkout.run(&["rev-parse", "HEAD~1"]);
    checkout.logged(1);
    // Nobody reads the FIFO, so the installed writer stays in its log I/O.
    let log = checkout.state.join("head-moves.jsonl");
    fs::remove_file(&log).unwrap();
    assert!(Command::new("mkfifo").arg(&log).status().unwrap().success());
    let starts = checkout.file("starts");
    let _reap = checkout.reap(starts.clone());
    // A stuck supervisor: no external deadline, and the alarm of the writer stays pending.
    let path = checkout.path_with(
        "timeout",
        &format!(
            "#!/bin/sh\n[ $# -gt 0 ] || exit 0\nshift 3\necho $$ >> {}\n\
             exec env --block-signal=ALRM \"$@\"\n",
            starts.display()
        ),
    );
    let shas = [first, second];
    let move_head = |moves: usize| {
        for sha in shas.iter().cycle().take(moves) {
            let start = Instant::now();
            let mut git = checkout.command("git");
            git.args(["checkout", "--detach", sha]).env("PATH", &path);
            let out = bounded(git);
            assert!(out.status.success(), "{out:?}");
            assert!(start.elapsed() < GIT_LIMIT);
        }
    };
    move_head(4);
    let lock = checkout.state.join("head-audit.lock");
    let stalled = until("four writers to reach the log", || {
        Some(pids(&starts))
            .filter(|pids| pids.len() == 4 && pids.iter().all(|pid| has_open(*pid, &lock)))
    });
    // The holder of the log lock goes on to open the FIFO.
    thread::sleep(Duration::from_millis(200));
    move_head(12);
    thread::sleep(Duration::from_millis(200));
    assert_eq!(pids(&starts), stalled, "all later moves skip the launch");
    let mut slots: Vec<_> = stalled
        .iter()
        .map(|pid| {
            assert!(
                running(*pid) && checkout.holds(*pid),
                "a stalled writer ended"
            );
            let slot = fs::read_link(format!("/proc/{pid}/fd/9")).expect("the slot is closed");
            slot.file_name().unwrap().to_string_lossy().into_owned()
        })
        .collect();
    slots.sort();
    assert_eq!(
        slots,
        [0, 1, 2, 3].map(|slot| format!("head-audit-slot-{slot}"))
    );
    // Once somebody reads the log, every stalled writer delivers its row.
    let reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&log)
        .unwrap();
    let (sent, received) = mpsc::channel();
    thread::spawn(move || {
        for line in io::BufReader::new(reader).lines().take(4) {
            let _ = sent.send(line.unwrap());
        }
    });
    let mut moved: Vec<_> = (0..4)
        .map(|_| {
            let line = received.recv_timeout(GIT_LIMIT).expect("a row is missing");
            let row: serde_json::Value = serde_json::from_str(&line).unwrap();
            row["new_sha"].as_str().unwrap().to_owned()
        })
        .collect();
    moved.sort();
    let mut expected = [&shas[..], &shas[..]].concat();
    expected.sort();
    assert_eq!(moved, expected);
}

#[test]
fn a_malformed_snapshot_drops_only_that_ancestor() {
    let checkout = Checkout::new(1);
    let (old, new) = ("a".repeat(40), "b".repeat(40));
    let out = test_python::command()
        .args(["-I", "-S"])
        .arg(checkout.state.join("head-audit.py"))
        .arg(&checkout.state)
        .args(["/fixture", &old, &new, "main", "/unused"])
        .args(["123 (truncated", "456 (git) S 789 0 0"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let rows = checkout.rows();
    assert_eq!(
        rows.last().unwrap()["process_chain"],
        json!([{"pid": 456, "ppid": 789, "comm": "git"}])
    );
}

#[test]
fn a_reader_that_gives_no_such_process_counts_as_an_ended_process() {
    for error in [
        io::Error::from_raw_os_error(ESRCH),
        io::Error::from(io::ErrorKind::NotFound),
    ] {
        assert_eq!(running_state(Err(error)), None);
    }
    assert_eq!(
        running_state(Ok("Name:\tx\nState:\tS (sleeping)\n".into())),
        Some('S')
    );
    assert_eq!(running_state(Ok("State:\tZ (zombie)\n".into())), None);
}

#[test]
fn two_hundred_processes_that_end_under_load_all_read_as_ended() {
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let load = thread::available_parallelism().map_or(4, |cores| cores.get().min(8));
        for _ in 0..load {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let repeats = std::panic::catch_unwind(|| {
            for _ in 0..200 {
                // The observer opens the status file, then the process ends and is reaped.
                let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
                let mut opened = fs::File::open(format!("/proc/{}/status", child.id())).unwrap();
                let mut before = String::new();
                opened.read_to_string(&mut before).unwrap();
                assert!(running_state(Ok(before)).is_some());
                drop(child.stdin.take());
                child.wait().unwrap();
                opened.rewind().ok();
                let mut after = String::new();
                let read = opened.read_to_string(&mut after).map(|_| after);
                assert_eq!(
                    read.as_ref().err().and_then(io::Error::raw_os_error),
                    Some(ESRCH)
                );
                assert_eq!(running_state(read), None);
                // And the observer that races the end.
                let mut child = Command::new("true").spawn().unwrap();
                let pid = child.id();
                let reaper = thread::spawn(move || child.wait());
                until("a short process to end", || (!running(pid)).then_some(()));
                reaper.join().unwrap().unwrap();
            }
        });
        stop.store(true, Ordering::Relaxed);
        repeats.unwrap();
    });
}
