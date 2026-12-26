//! `handoff-check CARD [--log]`: the fixed status card of `skills/fleet-handoff/SKILL.md`, its
//! In flight list against the live children, and the worklog of its Done lines. Exit 0 is fine,
//! exit 1 prints one reason per line (never card contents), exit 2 is usage.

use crate::{handoff_form::sections, site::predecessor::card_header};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime};
use regex::Regex;
use std::{
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[path = "handoff_check/children.rs"]
mod children;
#[path = "handoff_check/gates.rs"]
mod gates;
#[path = "handoff_check/worklog.rs"]
mod worklog;

/// The card headings in order; a test reads the card block of the skill and compares.
pub const HEADINGS: [&str; 8] = [
    "Goal",
    "Keeper",
    "Done",
    "In flight",
    "Planned",
    "Open",
    "Traps",
    "Drill-down",
];
/// The longest card, in lines.
pub const MAX_LINES: usize = 40;
const MAX_BYTES: u64 = 64 * 1024;
/// How long before the card a Done line may lie, and how far a clock may put it after.
const DONE_WINDOW_DAYS: i64 = 180;
const DONE_AHEAD_HOURS: i64 = 1;
const USAGE: &str =
    "usage: handoff-check CARD [--log | --check-card-json] | handoff-check --version";

/// One finished item of the card.
pub(crate) struct Done {
    pub time: NaiveDateTime,
    pub item: String,
    pub reference: String,
    pub evidence: String,
}

/// What a well-formed card says.
pub(crate) struct Card {
    pub role: String,
    pub session: String,
    pub done: Vec<Done>,
    /// The run or session ids of the In flight lines.
    pub in_flight: Vec<String>,
}

static DONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^- (?P<day>\d{2}-\d{2})T(?P<hm>\d{2}:\d{2})Z (?P<item>(?:[a-z0-9_.-]+:)?[A-Z][A-Za-z0-9_.-]*) (?P<reference>[0-9a-f]{7,40}|PR#\d+|-) (?P<evidence>.*\S.*)$",
    )
    .expect("static pattern")
});
static IN_FLIGHT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^- \S+ (?P<id>\S+)(?: .*?)? since (?P<since>\d{2}:\d{2})Z next check (?P<next>\d{2}:\d{2})Z(?: .*)?$",
    )
    .expect("static pattern")
});

fn clock_time(text: &str) -> Option<chrono::NaiveTime> {
    chrono::NaiveTime::parse_from_str(text, "%H:%M").ok()
}

/// The full time of a `MM-DDTHH:MM` stamp: the card's year, or the year before it.
fn done_time(card: NaiveDateTime, day: &str, hm: &str) -> Option<NaiveDateTime> {
    let (month, day) = day.split_once('-')?;
    let (month, day) = (month.parse().ok()?, day.parse().ok()?);
    let time = clock_time(hm)?;
    [card.year(), card.year() - 1]
        .into_iter()
        .filter_map(|year| Some(NaiveDate::from_ymd_opt(year, month, day)?.and_time(time)))
        .find(|done| {
            *done <= card + Duration::hours(DONE_AHEAD_HOURS)
                && *done >= card - Duration::days(DONE_WINDOW_DAYS)
        })
}

/// Every reason the text is not a card; the parsed card when it has a readable header.
pub(crate) fn check_card(text: &str) -> (Vec<String>, Option<Card>) {
    let lines: Vec<&str> = text.lines().collect();
    let mut reasons = Vec::new();
    if lines.len() > MAX_LINES {
        reasons.push(format!(
            "{} lines; at most {MAX_LINES} are allowed",
            lines.len()
        ));
    }
    let header = card_header(text);
    if header.is_none() {
        reasons.push("line 1 must be `# <role> card · <session> · <YYYY-MM-DDTHH:MMZ>`".into());
    }
    let sections = sections(&lines);
    let found: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
    if found != HEADINGS {
        reasons.push(format!(
            "the `## ` headings must be exactly, in order: {}",
            HEADINGS.join(" | ")
        ));
    }
    let (mut done, mut in_flight) = (Vec::new(), Vec::new());
    for (name, body) in &sections {
        let rows: Vec<&str> = body
            .iter()
            .copied()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .collect();
        if !HEADINGS.contains(&name.as_str()) {
            continue;
        }
        if rows.is_empty() {
            reasons.push(format!("section `{name}` is empty; write `- none`"));
        } else if rows.len() > 1 && rows.contains(&"- none") {
            reasons.push(format!("section `{name}`: `- none` stands alone"));
        }
        if rows == ["- none"] {
            continue;
        }
        for (index, row) in rows.iter().enumerate() {
            if row.starts_with(char::is_whitespace) {
                continue;
            }
            let at = format!("`{name}` line {}", index + 1);
            if name == "Done" {
                let parsed = DONE.captures(row).and_then(|found| {
                    let (_, _, card) = header?;
                    Some(Done {
                        time: done_time(card, &found["day"], &found["hm"])?,
                        item: found["item"].to_owned(),
                        reference: found["reference"].to_owned(),
                        evidence: found["evidence"].trim().to_owned(),
                    })
                });
                match parsed {
                    Some(line) => done.push(line),
                    None if DONE.is_match(row) && header.is_some() => reasons.push(format!(
                        "{at}: the stamp is no date within {DONE_WINDOW_DAYS} days before the card or \
                         {DONE_AHEAD_HOURS} hour after it"
                    )),
                    None if DONE.is_match(row) => {}
                    None => reasons.push(format!(
                        "{at}: must be `- MM-DDTHH:MMZ <KEY|D-nnnn> <sha|PR#n|-> <evidence>`"
                    )),
                }
            } else if name == "In flight" {
                let parsed = IN_FLIGHT.captures(row).filter(|found| {
                    clock_time(&found["since"]).is_some() && clock_time(&found["next"]).is_some()
                });
                match parsed {
                    Some(found) => in_flight.push(found["id"].trim_matches('`').to_owned()),
                    None => reasons.push(format!(
                        "{at}: must be `- <KEY> <run or session id> since HH:MMZ next check HH:MMZ`"
                    )),
                }
            }
        }
    }
    let card = header.map(|(role, session, _)| Card {
        role: role.to_owned(),
        session: session.to_owned(),
        done,
        in_flight,
    });
    reasons.extend(gates::refusals(text, header.map(|(_, session, _)| session)));
    (reasons, card)
}

/// Read at most `MAX_BYTES` of a regular file.
fn read_card(path: &Path) -> Result<String, String> {
    let failed = |why: &str| format!("cannot read card {}: {why}", path.display());
    let meta = fs::metadata(path).map_err(|e| failed(&e.kind().to_string()))?;
    if !meta.is_file() {
        return Err(failed("not a file"));
    }
    if meta.len() > MAX_BYTES {
        return Err(failed("over 64 KiB"));
    }
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES).read_to_string(&mut text))
        .map_err(|e| failed(&e.kind().to_string()))?;
    Ok(text)
}

/// The exit code for the arguments after the program name.
pub fn run(args: &[OsString]) -> i32 {
    if matches!(args, [flag] if flag == "--version") {
        println!("handoff-check {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let (mut card, mut log, mut json) = (None, false, false);
    for arg in args {
        match arg.to_str() {
            Some("--log") if !log => log = true,
            Some("--check-card-json") if !json => json = true,
            Some(flag) if flag.starts_with('-') => return usage(),
            _ if card.is_none() && !arg.is_empty() => card = Some(PathBuf::from(arg)),
            _ => return usage(),
        }
    }
    let Some(path) = card.filter(|_| !(log && json)) else {
        return usage();
    };
    let (mut reasons, card) = match read_card(&path) {
        Ok(text) => check_card(&text),
        Err(reason) => (vec![reason], None),
    };
    if json {
        println!("{}", serde_json::json!(reasons));
        return i32::from(!reasons.is_empty());
    }
    if let Some(card) = &card {
        let coverage = children::check(card);
        reasons.extend(coverage.refusals);
        for note in coverage.unknown {
            eprintln!("handoff-check: coverage unknown: {note}");
        }
    }
    for reason in &reasons {
        println!("{reason}");
    }
    if !reasons.is_empty() {
        return 1;
    }
    if let (true, Some(card)) = (log, card) {
        match worklog::append(&card, &path) {
            Ok(added) => println!("handoff-check: {added} new worklog line(s)"),
            Err(error) => {
                println!("worklog not written: {error}");
                return 1;
            }
        }
    }
    0
}

fn usage() -> i32 {
    eprintln!("{USAGE}");
    2
}

/// The `handoff-check` program.
pub fn cli_main() -> i32 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    run(&args)
}
