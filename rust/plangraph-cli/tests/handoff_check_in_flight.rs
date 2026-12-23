//! `handoff-check` judges every `## In flight` line by the pid, run id and log path it names.

#[path = "support/handoff_card.rs"]
mod handoff_card;

use handoff_card::{card, Home};
use serde_json::json;

/// Check a card whose In flight section holds `lines`.
fn flight(home: &Home, lines: &str) -> (i32, String) {
    home.check_card(&card(&[("In flight", lines)]))
}

/// The pid of a process that has ended.
fn ended_pid() -> u32 {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_handoff-check"))
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

/// The record fields that say this test process runs the run.
#[cfg(target_os = "linux")]
fn this_process() -> serde_json::Value {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let start: u64 = stat.split_whitespace().nth(21).unwrap().parse().unwrap();
    json!({"supervisor_pid": std::process::id(), "supervisor_pid_start": start})
}

fn run_record(home: &Home, id: &str, status: &str, extra: serde_json::Value) {
    let mut record = json!({"run_id": id, "status": status});
    record
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    home.write(&format!("spawn/runs/{id}/record.json"), &record.to_string());
}

#[test]
fn a_dead_pid_is_refused_with_its_line_named_and_a_live_one_passes() {
    let home = Home::new();
    let dead = ended_pid();
    let (code, out) = flight(&home, &format!("- FIXTURE-ITEM pid {dead} since 03:10Z"));
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains(&format!("pid {dead} is not running")) && out.contains("FIXTURE-ITEM pid"),
        "{out}"
    );
    let live = std::process::id();
    let (code, out) = flight(&home, &format!("- FIXTURE-ITEM pid {live} since 03:10Z"));
    assert_eq!(code, 0, "{out}");
    // Of two lines the refusal names the one that fails.
    let lines = format!("- PASSING-ITEM pid {live}\n- LATER-ITEM pid {dead}");
    let (code, out) = flight(&home, &lines);
    assert!(
        code == 1 && out.contains("LATER-ITEM") && !out.contains("PASSING-ITEM"),
        "{out}"
    );
}

#[test]
fn a_run_that_is_not_running_is_refused_and_a_running_one_passes() {
    let home = Home::new();
    run_record(&home, "run-aaaaaaaa1111", "running", json!({}));
    run_record(&home, "run-bbbbbbbb2222", "failed", json!({}));
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-aaaaaaaa since 03:10Z");
    assert_eq!(code, 0, "{out}");
    for run in [
        "run-bbbbbbbb2222",
        "run-cccccccc3333",
        "run-aaaaaaaa11119999",
    ] {
        let (code, out) = flight(&home, &format!("- FIXTURE-ITEM {run} since 03:10Z"));
        assert_eq!(code, 1, "{run}: {out}");
        assert!(out.contains("is not live"), "{out}");
    }
    // A live run does not excuse a dead one on the same line.
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-aaaaaaaa1111 run-bbbbbbbb2222");
    assert_eq!(code, 1, "{out}");
    // Nor a log that ends in an error.
    let log = home.write("run.log", "the build failed\n");
    let line = format!("- FIXTURE-ITEM run-aaaaaaaa1111 log {}", log.display());
    let (code, out) = flight(&home, &line);
    assert!(code == 1 && out.contains("the build failed"), "{out}");
    // A prefix that two records share names no run.
    run_record(&home, "run-aaaaaaaa9999", "running", json!({}));
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-aaaaaaaa");
    assert!(code == 1 && out.contains("names 2 runs"), "{out}");
}

/// A run whose processes are seen to run passes with nothing left unverified.
#[cfg(target_os = "linux")]
#[test]
fn a_run_with_a_live_process_is_verified() {
    let home = Home::new();
    run_record(&home, "run-ffffffff6666", "running", this_process());
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-ffffffff6666");
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("not verified"), "{out}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_record_that_says_running_for_a_gone_process_is_not_running() {
    let home = Home::new();
    let gone = json!({"supervisor_pid": ended_pid(), "supervisor_pid_start": 1});
    run_record(&home, "run-dddddddd4444", "running", gone.clone());
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-dddddddd4444");
    assert_eq!(code, 1, "{out}");
    // A copy of another computer's record proves neither: its processes are not here.
    let mut copy = gone;
    copy["origin_receipt"] = json!(true);
    run_record(&home, "run-eeeeeeee5555", "running", copy);
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-eeeeeeee5555");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("not verified"), "{out}");
}

#[test]
fn without_run_records_a_run_is_unknown_not_dead() {
    let home = Home::new();
    let (code, out) = flight(&home, "- FIXTURE-ITEM run-aaaaaaaa1111 since 03:10Z");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("not verified"), "{out}");
}

#[test]
fn a_log_that_is_missing_or_ends_in_an_error_is_refused() {
    let home = Home::new();
    let log = home.write(
        "check.log",
        "start\nssh: syntax error near unexpected token\n",
    );
    let line = format!("- FIXTURE-ITEM log {} since 03:10Z", log.display());
    let (code, out) = flight(&home, &line);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("ends in an error") && out.contains("syntax error"),
        "{out}"
    );
    // Of two lines the refusal names the one whose log fails.
    let good = home.write("good.log", "test result: ok. 0 failed\n");
    let both = format!("- PASSING-ITEM log {}\n{line}", good.display());
    let (code, out) = flight(&home, &both);
    assert!(
        code == 1 && out.contains("FIXTURE-ITEM log") && !out.contains("PASSING-ITEM"),
        "{out}"
    );
    // A live process does not excuse the error its log ends in.
    let live = std::process::id();
    let (code, out) = flight(&home, &format!("{line} pid {live}"));
    assert!(code == 1 && out.contains("syntax error"), "{out}");
    // A count of no errors takes no other marker of its line with it.
    home.write("check.log", "1 test failed, 0 errors\n");
    assert_eq!(flight(&home, &line).0, 1);
    // A later line decides although an earlier one passed.
    home.write(
        "check.log",
        "test result: ok. 0 failed\nfatal: lost the host\n",
    );
    let (code, out) = flight(&home, &line);
    assert!(
        code == 1 && out.contains("fatal: lost the host") && out.contains("FIXTURE-ITEM log"),
        "{out}"
    );
    // A last record longer than the window is judged and not quoted.
    home.write("check.log", &format!("start\n{} error\n", "x".repeat(5000)));
    let (code, out) = flight(&home, &line);
    assert!(code == 1 && out.contains("too long to quote"), "{out}");
    // A value wrapped over two lines is withheld before a line is picked.
    home.write("check.log", "password=first\\\nsecondhalf error\n");
    let (code, out) = flight(&home, &line);
    assert!(code == 1 && !out.contains("secondhalf"), "{out}");
    // A quoted path may hold spaces.
    let spaced = home.write("my logs/build.log", "permission denied\n");
    let quoted = format!("- FIXTURE-ITEM log \"{}\"", spaced.display());
    let (code, out) = flight(&home, &quoted);
    assert!(code == 1 && out.contains("permission denied"), "{out}");
    // A file the checker never reads is not taken for a good one.
    home.write("home/.config/plangraph/own.log", "failed\n");
    let (code, out) = flight(&home, "- FIXTURE-ITEM log ~/.config/plangraph/own.log");
    assert!(code == 0 && out.contains("not verified"), "{out}");
    // Only the end of the log decides, and a count of no errors is no error.
    for text in [
        "error: early\nrunning\nrunning\nstill running\n",
        "building\n0 errors, 0 failed\n",
    ] {
        home.write("check.log", text);
        let (code, out) = flight(&home, &line);
        assert_eq!(code, 0, "{text}: {out}");
    }
    let (code, out) = flight(&home, "- FIXTURE-ITEM ~/no-such.log");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("log ~/no-such.log does not exist"), "{out}");
}

#[cfg(unix)]
mod other_computer {
    use super::*;

    /// A registry with this computer and `farbox`, and an `ssh` that runs the script it is
    /// given in `farbox`'s home, or fails as an unreachable computer does.
    fn fleet(home: &Home, reachable: bool) {
        let entry = |id: &str, transport: &str| {
            json!({"id": id, "aliases": [], "os": "linux", "transport": transport,
                "state_dir": home.path("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1,
                         "max_sessions": 1, "mem_floor_mb": 1},
                "warmup": {"warmup_s": 1, "ramp_mb": {}},
                "session_mb": 1, "roles": ["implement"],
                "repos": {"plangraph": {"root": home.path("repo"),
                    "worktrees_root": home.path("lanes"), "remote": "origin",
                    "import_roots": [], "cache_env": {}}}})
        };
        home.write(
            "home/.config/plangraph/hosts.json",
            &json!({"version": 1, "self": "herebox",
                "hosts": [entry("herebox", "local"), entry("farbox", "ssh")]})
            .to_string(),
        );
        std::fs::create_dir_all(home.path("far")).unwrap();
        let script = if reachable {
            format!(
                "#!/bin/sh\nunset PLANGRAPH_SPAWN_STATE XDG_STATE_HOME CLAUDE_CONFIG_DIR\nHOME='{}' PATH=\"$PATH:/usr/bin:/bin\" exec /bin/sh -s\n",
                home.path("far").display()
            )
        } else {
            "#!/bin/sh\nexit 255\n".to_owned()
        };
        home.program("bin/ssh", &script);
    }

    #[test]
    fn a_line_that_names_another_computer_is_checked_there() {
        let home = Home::new();
        fleet(&home, true);
        home.write("far/check.log", "start\nbash: command not found\n");
        let (code, out) = flight(&home, "- FIXTURE-ITEM on farbox log ~/check.log");
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("command not found"), "{out}");
        home.write("far/check.log", "start\nstill running\n");
        let (code, out) = flight(&home, "- FIXTURE-ITEM on farbox log ~/check.log");
        assert_eq!(code, 0, "{out}");
        let dead = ended_pid();
        let (code, out) = flight(&home, &format!("- FIXTURE-ITEM farbox pid {dead}"));
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("is not running"), "{out}");
    }

    /// The computer that owns a run says whether it runs, not the copy of its record here.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_run_is_asked_for_on_the_computer_that_owns_it() {
        let home = Home::new();
        fleet(&home, true);
        let id = "run-abababab7777";
        run_record(&home, id, "running", json!({"host": "farbox"}));
        let remote = format!("far/.local/state/plangraph/runs/{id}/record.json");
        let record = |status: &str, extra: serde_json::Value| {
            let mut record = json!({"run_id": id, "status": status});
            record
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            home.write(&remote, &record.to_string());
        };
        let line = format!("- FIXTURE-ITEM on farbox {id}");
        record("failed", json!({}));
        let (code, out) = flight(&home, &line);
        assert!(code == 1 && out.contains("is not live"), "{out}");
        record("running", this_process());
        let (code, out) = flight(&home, &line);
        assert!(code == 0 && !out.contains("not verified"), "{out}");
        let gone = json!({"supervisor_pid": ended_pid(), "supervisor_pid_start": 1});
        record("running", gone);
        assert_eq!(flight(&home, &line).0, 1);
    }

    /// A zombie is not running there either, and one question that fails there does not stop
    /// the next one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_question_leaves_the_next_and_a_zombie_is_not_running() {
        let home = Home::new();
        fleet(&home, true);
        home.write(
            "routing/launch/sessions/writer-0004.json",
            &json!({"session_name": "writer-0004", "parent": "build-L1", "host": "farbox"})
                .to_string(),
        );
        home.program("far/.local/bin/claude", "#!/bin/sh\nexit 1\n");
        let mut child = std::process::Command::new("/bin/true").spawn().unwrap();
        let pid = child.id();
        let stat = format!("/proc/{pid}/stat");
        while !std::fs::read_to_string(&stat).unwrap().contains(") Z") {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // The children check asks first and fails; the pid is still asked for.
        let (code, out) = flight(&home, &format!("- writer-0004 on farbox pid {pid}"));
        child.wait().unwrap();
        assert_eq!(code, 1, "{out}");
        assert!(out.contains(&format!("pid {pid} is not running")), "{out}");
    }

    #[test]
    fn a_computer_that_does_not_answer_is_unknown_not_dead() {
        let home = Home::new();
        fleet(&home, false);
        std::fs::create_dir_all(home.path("spawn/runs")).unwrap();
        let (code, out) = flight(
            &home,
            "- FIXTURE-ITEM farbox pid 1234 run-aaaaaaaa1111 log ~/check.log",
        );
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("not verified"), "{out}");
    }
}
