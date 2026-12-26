//! Simulated Codex failures that drive the native writer retry and quota paths.
use super::{commit, emit, git, session};
use chrono::{DateTime, Datelike, Utc};
use serde_json::json;
use std::{fs, path::Path, process, time::SystemTime};

/// Simulate missing output, a failed process or a killed session with a saved commit.
pub(super) fn interrupted_turn(prompt: &str, assigned: bool, output: &mut fs::File) {
    let attempts = Path::new("attempts");
    let attempt = if attempts.exists() {
        fs::read_to_string(attempts)
            .unwrap()
            .parse::<u32>()
            .unwrap()
            + 1
    } else {
        1
    };
    fs::write(attempts, attempt.to_string()).unwrap();
    if prompt.contains("fail marker") {
        process::exit(127);
    }
    if attempt == 1 {
        if prompt.contains("missing marker") {
            session(output, "incomplete-session");
            process::exit(0);
        }
        fs::write("partial.txt", "preserved writer work").unwrap();
        commit("partial writer work", &["partial.txt"], assigned);
        let common_dir = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        let checkout = Path::new(&common_dir).parent().unwrap();
        fs::write(checkout.join("fresh.txt"), "new main base").unwrap();
        let checkout = checkout.to_str().unwrap();
        git(&["-C", checkout, "add", "fresh.txt"]);
        git(&[
            "-C",
            checkout,
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "fresh main",
        ]);
        git(&["-C", checkout, "push", "origin", "main"]);
        session(output, "killed-session");
        // Kill this fixture process after delivering the session identifier.
        unsafe { libc::raise(libc::SIGKILL) };
        unreachable!();
    }
    if prompt.contains("kill marker") {
        assert_eq!(fs::read_to_string("fresh.txt").unwrap(), "new main base");
        assert_eq!(
            fs::read_to_string("partial.txt").unwrap(),
            "preserved writer work"
        );
    }
}

/// Report a quota reset three days in the future in the provider's expected format.
pub(super) fn quota_stop(output: &mut fs::File) -> ! {
    let at = DateTime::<Utc>::from(SystemTime::now()) + chrono::Days::new(3);
    let day = at.day();
    let ordinal = match (day % 100, day % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    let limit = format!(
        "You've hit your usage limit. Upgrade to Pro, or try again at {} {day}{ordinal}, {}.",
        at.format("%b"),
        at.format("%Y %-I:%M %p")
    );
    emit(output, json!({"type":"error","message":limit}));
    emit(
        output,
        json!({"type":"turn.failed","error":{"message":limit}}),
    );
    process::exit(1);
}
