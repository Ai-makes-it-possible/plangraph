//! Every `## In flight` line is judged by the evidence it names: a pid, a run id or a log
//! path. A pid with no process, a run that is not running and a log that is missing or ends
//! in an error refuse the card. A line that names another computer is checked there.

use super::{
    card::{clip, Card},
    evidence::{self, Tail},
    hosts::{self, File, Hosts},
    runs::{self, Runs},
    Places,
};
use pg_worker_core::session_live::Life;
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
/// An absolute path in quotes may hold spaces.
static QUOTED_LOG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?:"((?:~/|/|[A-Za-z]:[\\/])[^"]*\.(?:log|out|err|status|jsonl|txt))")|(?:'((?:~/|/|[A-Za-z]:[\\/])[^']*\.(?:log|out|err|status|jsonl|txt))')|(?:`((?:~/|/|[A-Za-z]:[\\/])[^`]*\.(?:log|out|err|status|jsonl|txt))`)"#,
    )
});
static ERROR: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)traceback \(most recent|\berror\b|\b[a-z]\w*(?:error|exception)\b|\bfailed\b|\bfatal\b|permission denied|no such file|command not found|syntax error|exit(?:ed)? (?:status|code) [1-9]|\brc[= ]?[1-9]|segmentation fault|\bkilled\b",
    )
});
static CLEAN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\b(?:0|no|zero|without)\s+(?:errors?|failures?|failed)\b|\b(?:errors?|failures?|failed)[=:]\s*0\b",
    )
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
                Ok(found) if found.is_file() && !evidence::secret_path(&path, places) => {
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
            "for p in {}; do\n  if [ -d /proc/self ]; then s=dead; if [ -d /proc/$p ]; then case $(sed 's/.*) //' /proc/$p/stat 2>/dev/null) in Z*|X*) ;; *) s=alive;; esac; fi\n  elif kill -0 $p 2>/dev/null; then s=alive; else s=dead; fi\n  echo \"P $p $s\"\ndone\n",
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
fn failure(tail: &Tail) -> Option<String> {
    // A clean count is no error, and it takes none of the others on its line with it.
    let bad = |line: &str| ERROR.is_match(&CLEAN.replace_all(line, " "));
    // Judged as written: withholding a secret may take the marker beside it away. Quoted
    // only redacted.
    let lines = tail.lines();
    if lines[lines.len().saturating_sub(LOG_LINES)..]
        .iter()
        .any(|line| bad(line))
    {
        let shown = tail.redacted();
        let shown = &shown[shown.len().saturating_sub(LOG_LINES)..];
        return Some(shown.iter().rev().find(|line| bad(line)).map_or_else(
            || "(the line is withheld)".into(),
            |line| line.chars().take(160).collect(),
        ));
    }
    (lines.len() < LOG_LINES && tail.cut.as_deref().is_some_and(bad))
        .then(|| "(in a line too long to quote)".into())
}

/// The log paths a line names.
fn log_paths(line: &str) -> Vec<String> {
    let quoted = QUOTED_LOG
        .captures_iter(line)
        .filter_map(|c| c.iter().skip(1).flatten().next())
        .map(|path| path.as_str().to_owned());
    let mut paths: Vec<String> = quoted.collect();
    let rest = QUOTED_LOG.replace_all(line, " ");
    paths.extend(
        LOG.captures_iter(&rest)
            .map(|c| c[1].to_owned())
            .filter(|path| !path.starts_with("//")),
    );
    paths
}

/// What a run id of a line turned out to be: a reason to refuse, or whether it is unknown.
/// The computer that owns the run is asked; a local record only speaks for a local run.
fn run_state(
    reference: &str,
    remote: Option<&str>,
    hosts: &Hosts,
    known: &Runs,
) -> Result<bool, String> {
    let wanted = reference.to_lowercase();
    let local: Vec<_> = known
        .rows
        .iter()
        .filter(|row| runs::short(row).starts_with(&wanted))
        .collect();
    let recorded = local
        .iter()
        .filter_map(|row| row["host"].as_str())
        .find(|host| !hosts.is_local(host));
    // With no record here, or a copy of one that names no computer, the line's computer.
    let owner = recorded.or(remote.filter(|_| local.is_empty()));
    let found: Vec<Life> = match owner {
        Some(host) => match runs::on_host(hosts, host, &format!("run-{wanted}")) {
            Some(found) => found.into_iter().map(|(_, life)| life).collect(),
            None => return Ok(true),
        },
        None if local.is_empty() && (known.absent || !known.unreadable.is_empty()) => {
            return Ok(true)
        }
        None => local.iter().map(|row| runs::state_of(row, hosts)).collect(),
    };
    match found.as_slice() {
        [Life::Alive] => Ok(false),
        [Life::Unknown] => Ok(true),
        [] | [Life::Dead] => Err(format!("run {reference} is not live")),
        many => Err(format!(
            "run {reference} names {} runs: write the full id",
            many.len()
        )),
    }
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
        let logs = log_paths(line);
        let mut bad = Vec::new();
        let mut unknown = false;
        for reference in RUN.captures_iter(line).map(|c| c[1].to_owned()) {
            match run_state(&reference, remote.as_deref(), hosts, known) {
                Ok(unseen) => unknown |= unseen,
                Err(reason) => bad.push(reason),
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
                            Some(true) => {}
                            Some(false) => bad.push(format!("pid {pid} is not running")),
                            None => unknown = true,
                        }
                    }
                    for (log, file) in logs.iter().zip(&seen.logs) {
                        let log = evidence::scrub(log);
                        match file {
                            File::Missing => bad.push(format!("log {log} does not exist")),
                            File::Unread => unknown = true,
                            File::Tail(tail) => {
                                if let Some(error) = failure(tail) {
                                    bad.push(format!("log {log} ends in an error: {error}"));
                                }
                            }
                        }
                    }
                }
                None => unknown = true,
            }
        }
        // Everything the line names must hold: a live pid or run does not excuse its log.
        if !bad.is_empty() {
            found.refused.push(format!(
                "\"## In flight\" line is not running ({}): {}",
                bad.join("; "),
                clip(line, 200)
            ));
        } else if unknown {
            found.unverified.push(clip(line, 200));
        }
    }
    found
}
