//! Every `## In flight` line is judged by the evidence it names: a pid, a run id or a log
//! path. A pid with no process, a run that is not running and a log that is missing or ends
//! in an error refuse the card. A line that names another computer is checked there.

use super::{
    card::{clip, Card},
    evidence,
    hosts::{self, File, Hosts},
    runs::{self, Runs},
    Places,
};
use regex::Regex;
use std::sync::LazyLock;

/// The final lines of a log that decide.
const LOG_LINES: usize = 3;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("static pattern")
}

static PID: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\bpid[ =:#]*([0-9]+)\b"));
static RUN: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\brun[-_ =:]*([0-9a-f]{8,})\b"));
static LOG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?:^|[^\w./-])((?:~/|/|[A-Za-z]:[\\/])[\w./\\~+@%-]*\.(?:log|out|err|status|jsonl|txt))\b",
    )
});
static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)traceback \(most recent|\berror\b|\b[a-z]\w*(?:error|exception)\b|\bfailed\b|\bfatal\b|permission denied|no such file|command not found|syntax error|exit(?:ed)? (?:status|code) [1-9]|\brc[= ]?[1-9]|segmentation fault|\bkilled\b",
    )
});
static CLEAN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\b(?:0|no|zero|without)\s+(?:errors?|failures?|failed)\b|\berrors?[=:]\s*0\b")
});

#[derive(Default)]
pub(super) struct Findings {
    pub refused: Vec<String>,
    /// Lines whose computer did not answer: unknown, never dead.
    pub unverified: Vec<String>,
}

/// What one line's pids and logs turned out to be.
struct Seen {
    pids: Vec<(String, Option<bool>)>,
    logs: Vec<File>,
}

/// The pids and logs on this computer.
fn here(pids: &[String], logs: &[String], places: &Places) -> Seen {
    let pids = pids
        .iter()
        .map(|pid| {
            let alive = match pid.parse::<u32>() {
                Ok(number) => crate::wait_pid::is_pid_alive(number, None).ok(),
                Err(_) => Some(false),
            };
            (pid.clone(), alive)
        })
        .collect();
    let logs = logs
        .iter()
        .map(|log| {
            let path = evidence::expand(log, &places.home);
            match std::fs::metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => File::Missing,
                // A pipe or a device would block the read: it exists and has no end to judge.
                Ok(found) if found.is_file() && !evidence::secret_path(&path, &places.home) => {
                    evidence::read_tail(&path).map_or(File::Unread, File::Tail)
                }
                _ => File::Unread,
            }
        })
        .collect();
    Seen { pids, logs }
}

/// The pids and logs on another computer; None when it does not answer.
fn there(host: &str, pids: &[String], logs: &[String], hosts: &Hosts) -> Option<Seen> {
    let mut script = String::new();
    if !pids.is_empty() {
        script.push_str(&format!(
            "for p in {}; do\n  if [ -d /proc/self ]; then if [ -d /proc/$p ]; then s=alive; else s=dead; fi\n  elif kill -0 $p 2>/dev/null; then s=alive; else s=dead; fi\n  echo \"P $p $s\"\ndone\n",
            pids.join(" ")
        ));
    }
    script.push_str(&hosts::tail_script(logs));
    script.push_str("echo end\n");
    let answer = hosts.ask(host, &script)?;
    answer.lines().any(|line| line == "end").then_some(())?;
    let pids = pids
        .iter()
        .map(|pid| {
            let alive = answer.lines().any(|line| *line == format!("P {pid} alive"));
            (pid.clone(), Some(alive))
        })
        .collect();
    let logs = hosts::files(&answer, logs.len())?;
    Some(Seen { pids, logs })
}

/// The last line of a log end that reads as an error.
fn failure(lines: &[String]) -> Option<String> {
    lines[lines.len().saturating_sub(LOG_LINES)..]
        .iter()
        .rev()
        .find(|line| ERROR.is_match(line) && !CLEAN.is_match(line))
        .map(|line| evidence::scrub(line).chars().take(160).collect())
}

pub(super) fn check(card: &Card, places: &Places, hosts: &Hosts, known: &Runs) -> Findings {
    let mut found = Findings::default();
    for (_, line) in card.section("In flight") {
        let bare = line.trim().trim_start_matches(['-', ' ']).to_lowercase();
        if bare.is_empty() || bare == "none" {
            continue;
        }
        let remote = hosts.named_in(line);
        let pids: Vec<String> = PID.captures_iter(line).map(|c| c[1].to_owned()).collect();
        let logs: Vec<String> = LOG
            .captures_iter(line)
            .map(|c| c[1].to_owned())
            .filter(|path| !path.starts_with("//"))
            .collect();
        let (mut dead, mut bad_logs) = (Vec::new(), Vec::new());
        let mut alive = false;
        let mut unknown = false;
        for reference in RUN.captures_iter(line).map(|c| c[1].to_owned()) {
            let wanted = reference.to_lowercase();
            let mut matches = known
                .rows
                .iter()
                .filter(|row| runs::short(row).starts_with(&wanted))
                .peekable();
            if matches.peek().is_some() {
                if matches.any(|row| runs::is_live(row, hosts)) {
                    alive = true;
                } else {
                    dead.push(format!("run {reference} is not live"));
                }
            } else if known.complete && remote.is_none() {
                dead.push(format!("run {reference} is not live"));
            } else {
                unknown = true;
            }
        }
        if !pids.is_empty() || !logs.is_empty() {
            let seen = match &remote {
                Some(host) => there(host, &pids, &logs, hosts),
                None => Some(here(&pids, &logs, places)),
            };
            match seen {
                Some(seen) => {
                    for (pid, running) in &seen.pids {
                        match running {
                            Some(true) => alive = true,
                            Some(false) => dead.push(format!("pid {pid} is not running")),
                            None => unknown = true,
                        }
                    }
                    for (log, file) in logs.iter().zip(&seen.logs) {
                        let log = evidence::scrub(log);
                        match file {
                            File::Missing => bad_logs.push(format!("log {log} does not exist")),
                            File::Unread => {}
                            File::Tail(lines) => {
                                if let Some(error) = failure(lines) {
                                    bad_logs.push(format!("log {log} ends in an error: {error}"));
                                }
                            }
                        }
                    }
                }
                None => unknown = true,
            }
        }
        // Every pid and run the line names must run; a live one excuses only the line's logs.
        if !alive {
            dead.append(&mut bad_logs);
        }
        if !dead.is_empty() {
            found.refused.push(format!(
                "\"## In flight\" line is not running ({}): {}",
                dead.join("; "),
                clip(line, 200)
            ));
        } else if unknown {
            found.unverified.push(clip(line, 200));
        }
    }
    found
}
