//! The fixed status card: its header, its eight headings and the shape of every Done line.
//! `skills/fleet-handoff/SKILL.md` prescribes the form; the full handoff file has its own
//! checker (`crate::handoff_form`).

use super::evidence::scrub;
use chrono::{Duration, NaiveDateTime};
use pg_worker_core::run::record::valid_item_key;
use regex::Regex;
use std::sync::LazyLock;

/// The longest card, in lines.
const MAX_LINES: usize = 40;
/// The card's `## ` headings in order.
pub(super) const SECTIONS: [&str; 8] = [
    "Goal",
    "Keeper",
    "Done",
    "In flight",
    "Planned",
    "Open",
    "Traps",
    "Drill-down",
];
const HEADER_FORM: &str = "# <role> card · <session-name> · <YYYY-MM-DDTHH:MMZ>";
const DONE_FORM: &str = "- MM-DDTHH:MMZ KEY|D-nnnn sha|PR#n evidence";
const STAMP: &str = "%Y-%m-%dT%H:%MZ";

/// A pattern that is part of the program; it cannot fail to compile.
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("static pattern")
}

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^# (?P<role>[^<>·]+?) card · (?P<session>[^<>·]+?) · (?P<ts>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}Z)$",
    )
});
static DONE_STAMP: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}Z$"));
/// A keeper key (with an optional project prefix) or a decision id.
static ITEM: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^(?:[a-z][a-z0-9-]*:)?[A-Z0-9][A-Z0-9._-]*$"));
static REF: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:[0-9a-f]{7,40}|PR#[0-9]+|-)$"));
const NO_EVIDENCE: [&str; 7] = ["-", "none", "n/a", "na", "tbd", "todo", "?"];

/// The first line of a card that has the fixed form.
pub(super) struct Header {
    pub role: String,
    pub session: String,
    /// None when the date does not exist.
    pub stamp: Option<NaiveDateTime>,
    ts: String,
}

/// One well-formed `## Done` line.
pub(super) struct Done {
    pub ts: NaiveDateTime,
    pub item: String,
    pub reference: Option<String>,
    pub evidence: String,
}

pub(super) struct Card {
    lines: Vec<String>,
    pub header: Option<Header>,
    headings: Vec<(usize, String)>,
    /// The non-blank lines of each known section (its first occurrence), with line numbers.
    body: Vec<(&'static str, Vec<(usize, String)>)>,
}

impl Card {
    /// Read the header, the headings and the section lines; nothing is judged here.
    pub fn parse(text: &str) -> Self {
        let lines: Vec<String> = text.lines().map(|l| l.trim_end().to_owned()).collect();
        let header = lines.first().and_then(|first| {
            let found = HEADER
                .captures(first)
                .filter(|found| !found["role"].trim().is_empty())
                .filter(|found| !found["session"].trim().is_empty())?;
            Some(Header {
                role: found["role"].to_owned(),
                session: found["session"].trim().to_owned(),
                stamp: NaiveDateTime::parse_from_str(&found["ts"], STAMP).ok(),
                ts: found["ts"].to_owned(),
            })
        });
        let mut headings = Vec::new();
        let mut body: Vec<(&'static str, Vec<(usize, String)>)> = Vec::new();
        let mut current = None;
        // The mark of an open code fence: what it holds is text, not a heading.
        let mut fence = None;
        for (index, line) in lines.iter().enumerate() {
            let mark = ["```", "~~~"]
                .into_iter()
                .find(|mark| line.trim_start().starts_with(mark));
            fence = match (fence, mark) {
                (None, mark) => mark,
                (Some(open), Some(mark)) if open == mark => None,
                (open, _) => open,
            };
            let heading = line.strip_prefix("## ").filter(|_| fence.is_none());
            if let Some(name) = heading {
                headings.push((index + 1, name.to_owned()));
                current = SECTIONS
                    .iter()
                    .find(|known| **known == name && body.iter().all(|(seen, _)| seen != *known))
                    .map(|known| {
                        body.push((known, Vec::new()));
                        body.len() - 1
                    });
            } else if let Some(at) = current.filter(|_| !line.is_empty()) {
                body[at].1.push((index + 1, line.clone()));
            }
        }
        Self {
            lines,
            header,
            headings,
            body,
        }
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The non-blank lines of one section.
    pub fn section(&self, name: &str) -> &[(usize, String)] {
        self.body
            .iter()
            .find(|(known, _)| *known == name)
            .map_or(&[], |(_, rows)| rows)
    }

    /// Every reason the card is not in the fixed form; empty when it is.
    pub fn reasons(&self) -> Vec<String> {
        if self.lines.iter().all(|line| line.is_empty()) {
            return vec!["card is empty".into()];
        }
        let mut out = Vec::new();
        if self.lines.len() > MAX_LINES {
            out.push(format!(
                "card has {} lines, max {MAX_LINES}",
                self.lines.len()
            ));
        }
        match &self.header {
            None => out.push(format!(
                "line 1: header must be \"{HEADER_FORM}\", got {}",
                clip(&self.lines[0], 60)
            )),
            Some(header) if header.stamp.is_none() => out.push(format!(
                "line 1: header stamp {} is not a valid UTC date",
                header.ts
            )),
            Some(_) => {}
        }
        self.heading_reasons(&mut out);
        for (name, rows) in &self.body {
            if rows.is_empty() {
                out.push(format!("section \"## {name}\" is empty: write \"- none\""));
            } else if rows.len() > 1 && rows.iter().any(|(_, line)| line.trim() == "- none") {
                out.push(format!(
                    "section \"## {name}\": \"- none\" must be the only line"
                ));
            }
        }
        for (number, line) in self.section("Done") {
            if let Err(mut bad) = self.done_line(*number, line) {
                out.append(&mut bad);
            }
        }
        out
    }

    fn heading_reasons(&self, out: &mut Vec<String>) {
        let mut seen: Vec<&str> = Vec::new();
        for (number, name) in &self.headings {
            if !SECTIONS.contains(&name.as_str()) {
                out.push(format!(
                    "line {number}: unexpected heading \"## {}\"",
                    scrub(name)
                ));
            } else if seen.contains(&name.as_str()) {
                out.push(format!("line {number}: duplicate heading \"## {name}\""));
            } else {
                seen.push(name);
            }
        }
        for section in SECTIONS {
            if !seen.contains(&section) {
                out.push(format!("missing heading \"## {section}\""));
            }
        }
        let expected: Vec<&str> = SECTIONS
            .into_iter()
            .filter(|section| seen.contains(section))
            .collect();
        if seen != expected {
            out.push(format!(
                "heading order: got {}; expected {}",
                seen.join(", "),
                SECTIONS.join(", ")
            ));
        }
    }

    /// The well-formed Done lines; `- none` and refused lines are left out.
    pub fn done(&self) -> Vec<Done> {
        self.section("Done")
            .iter()
            .filter_map(|(number, line)| self.done_line(*number, line).ok().flatten())
            .collect()
    }

    /// One Done line: the entry, nothing for `- none` (or a card without a date), or the reasons.
    fn done_line(&self, number: usize, line: &str) -> Result<Option<Done>, Vec<String>> {
        if line.trim() == "- none" {
            return Ok(None);
        }
        let mut rest = line.strip_prefix("- ").unwrap_or("");
        let mut word = || {
            let text = rest.trim_start();
            let end = text.find(char::is_whitespace).unwrap_or(text.len());
            rest = &text[end..];
            &text[..end]
        };
        let (stamp, item, reference) = (word(), word(), word());
        let evidence = rest.trim();
        if evidence.is_empty() {
            return Err(vec![format!(
                "line {number}: Done line must be \"{DONE_FORM}\", got {}",
                clip(line, 60)
            )]);
        }
        let base = self.header.as_ref().and_then(|header| header.stamp);
        let mut bad = Vec::new();
        let mut ts = None;
        if !valid_stamp(stamp) {
            bad.push(format!(
                "line {number}: Done stamp {} must be a UTC MM-DDTHH:MMZ",
                clip(stamp, 24)
            ));
        } else if let Some(base) = base {
            ts = full_stamp(stamp, base);
            if ts.is_none() {
                bad.push(format!(
                    "line {number}: Done stamp {stamp} is not a date in the card's year"
                ));
            }
        }
        if !ITEM.is_match(item) && !valid_item_key(item) {
            bad.push(format!(
                "line {number}: Done id {} must be a keeper KEY or D-nnnn",
                clip(item, 40)
            ));
        }
        if !REF.is_match(reference) {
            bad.push(format!(
                "line {number}: Done ref {} must be a sha (7-40 hex) or PR#n (- when nothing was committed)",
                clip(reference, 40)
            ));
        }
        if NO_EVIDENCE.contains(&evidence.to_lowercase().as_str())
            || (evidence.starts_with('<') && evidence.ends_with('>'))
        {
            bad.push(format!(
                "line {number}: Done evidence missing (CI run id / test / verdict)"
            ));
        }
        if !bad.is_empty() {
            return Err(bad);
        }
        Ok(ts.map(|ts| Done {
            ts,
            item: item.to_owned(),
            reference: (reference != "-").then(|| reference.to_owned()),
            evidence: evidence.to_owned(),
        }))
    }
}

/// A quoted, redacted, length-limited copy of card text for a reason.
pub(super) fn clip(text: &str, limit: usize) -> String {
    let text = scrub(text);
    let text = if text.chars().count() <= limit {
        text
    } else {
        text.chars().take(limit - 1).collect::<String>() + "…"
    };
    serde_json::Value::String(text).to_string()
}

fn stamp_in(year: i32, stamp: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(&format!("{year:04}-{stamp}"), STAMP).ok()
}

/// Whether `stamp` is `MM-DDTHH:MMZ` of some year (2000 is a leap year).
fn valid_stamp(stamp: &str) -> bool {
    DONE_STAMP.is_match(stamp) && stamp_in(2000, stamp).is_some()
}

/// A Done line carries no year: it takes the card's, or the year before when that would put it
/// more than a day after the card and the earlier date is less than half a year back.
fn full_stamp(stamp: &str, base: NaiveDateTime) -> Option<NaiveDateTime> {
    use chrono::Datelike;
    [base.year(), base.year() - 1]
        .into_iter()
        .filter_map(|year| stamp_in(year, stamp))
        .find(|at| *at <= base + Duration::days(1) && *at >= base - Duration::days(183))
        .or_else(|| stamp_in(base.year(), stamp).filter(|at| *at <= base))
}
