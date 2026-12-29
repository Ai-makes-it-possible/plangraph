//! Read deployment holds from one pinned snapshot of the operator's decisions.
//!
//! A hold is a named field in the decision cell of an active decision row, ended by `;` or by the
//! end of the cell: `Deploy-Hold: host=<id or alias> unit=<unit file> [until=YYYY-MM-DD]`.
//! Prose gives no hold, and a hold is not a deployment proof. The caller supplies the snapshot;
//! this reader fetches and writes nothing and has no effect on merge-to-done.
use crate::deploy_manifest::retired_unit;
use chrono::NaiveDate;
use pg_worker_core::{hosts::HostRegistry, review_split::unquoted_lines_including_unclosed_fence};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::OnceLock,
};

/// The decisions document at one revision of its origin's main branch.
pub struct Snapshot {
    pub revision: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedHold {
    pub host: String,
    pub unit: String,
    pub decision: String,
    pub revision: String,
    /// The last day, in UTC, the hold applies.
    pub until: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disposition {
    Held(VerifiedHold),
    /// The snapshot is complete and holds nothing for this pair today.
    NotHeld,
    /// No decision snapshot could be read, so nothing is known.
    Unavailable,
}

struct Field {
    host: String,
    unit: String,
    until: Option<NaiveDate>,
}

fn regex(cell: &'static OnceLock<Regex>, form: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(form).expect("a fixed expression"))
}

#[derive(Clone, Copy)]
struct Row<'a> {
    id: u64,
    spelling: &'a str,
    cell: &'a str,
    /// Whether the row's own table has a decision header with this many columns.
    tabled: bool,
}

/// Decision rows for holds and retirements, including rows in an unclosed fence.
/// A table ends at the first line that is not a row of it, and its header ends with it.
fn rows(text: &str) -> Vec<Row<'_>> {
    let mut prose = unquoted_lines_including_unclosed_fence(text).peekable();
    let mut columns = None;
    let mut rows = Vec::new();
    for line in text.lines() {
        let body = line.trim_start_matches(' ');
        // Each skipped physical line ends the table, even if its bytes match a later prose line.
        if prose
            .next_if(|next| next.as_ptr() == line.as_ptr())
            .is_none()
            || line.len() - body.len() >= 4
            || !body.starts_with('|')
        {
            columns = None;
            continue;
        }
        let cells: Vec<_> = line.trim().trim_matches('|').split('|').collect();
        let names: Vec<_> = cells.iter().map(|c| c.trim().to_lowercase()).collect();
        if names.len() >= 3 && names[2] == "decision" {
            let unique = names.iter().collect::<BTreeSet<_>>().len() == names.len();
            columns = unique.then_some(names.len());
        }
        let Some((spelling, _)) = line
            .strip_prefix("| D-")
            .and_then(|rest| rest.split_once(" |"))
        else {
            continue;
        };
        if let Ok(id) = spelling.parse() {
            rows.push(Row {
                id,
                spelling,
                cell: line.split('|').nth(3).map_or("", str::trim),
                tabled: columns == Some(cells.len()),
            });
        }
    }
    rows
}

/// Each target named by a retirement verb, including the rest of a coordinated list.
pub(crate) fn retirement_targets(cell: &str) -> impl Iterator<Item = &str> {
    static LATER: OnceLock<Regex> = OnceLock::new();
    static ID: OnceLock<Regex> = OnceLock::new();
    let later = regex(
        &LATER,
        r"(?i)\b(?:supersedes|corrects|withdraws|replaces)\s+(D-[0-9]+\b(?:(?:\s*(?:,\s*and|,|and|&|/|\+))\s*D-[0-9]+\b)*)",
    );
    let number = regex(&ID, r"[0-9]+");
    later
        .captures_iter(cell)
        .filter_map(|found| found.get(1))
        .flat_map(move |ids| number.find_iter(ids.as_str()).map(|id| id.as_str()))
}

/// Resolve retirement against decision cells, including those in an unclosed fence.
pub(crate) fn retired_ids(text: &str) -> BTreeSet<u64> {
    retirements(text).map(|(target, _)| target).collect()
}

/// Yield each retired number with the later decision ID that retired it.
pub(crate) fn retirements(text: &str) -> impl Iterator<Item = (u64, &str)> {
    retirement_pairs(rows(text).into_iter())
}

/// Read retirement markers once for both list and self-retirement forms.
fn retirement_pairs<'a>(
    rows: impl Iterator<Item = Row<'a>>,
) -> impl Iterator<Item = (u64, &'a str)> {
    static OWN: OnceLock<Regex> = OnceLock::new();
    let own = regex(
        &OWN,
        r"(?i)^\W{0,3}(?:superseded|withdrawn|replaced|corrected)\s+by\s+D-([0-9]+)\b",
    );
    rows.flat_map(
        move |Row {
                  id, spelling, cell, ..
              }| {
            let named_by_target = own
                .captures(cell)
                .and_then(|found| found.get(1))
                .map(|newer| newer.as_str())
                .filter(|newer| newer.parse().is_ok_and(|number: u64| number > id))
                .map(|newer| (id, newer));
            let named_by_later = retirement_targets(cell)
                .filter_map(|older| older.parse::<u64>().ok())
                .filter(move |older| *older < id)
                .map(move |older| (older, spelling));
            named_by_target.into_iter().chain(named_by_later)
        },
    )
}

/// Code spans of one cell: a run of backticks ends at the next run of the same length, and a
/// run without a partner quotes the rest of the cell. Outside a span a backslash makes the
/// backtick after it plain text; inside a span it does not.
fn code_spans(cell: &str) -> Vec<Range<usize>> {
    static RUN: OnceLock<Regex> = OnceLock::new();
    let runs: Vec<_> = regex(&RUN, "`+").find_iter(cell).collect();
    let mut spans = Vec::new();
    let mut at = 0;
    while let Some(open) = runs.get(at) {
        let before = &cell[..open.start()];
        let start = open.start() + (before.len() - before.trim_end_matches('\\').len()) % 2;
        let length = open.end() - start;
        if length == 0 {
            at += 1;
            continue;
        }
        let Some(skip) = runs[at + 1..].iter().position(|run| run.len() == length) else {
            spans.push(start..cell.len());
            break;
        };
        spans.push(start..runs[at + 1 + skip].end());
        at += skip + 2;
    }
    spans
}

/// The readable `Deploy-Hold:` fields of one cell; a quoted or malformed one holds nothing.
fn fields(cell: &str) -> Vec<Field> {
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    static NAME: OnceLock<Regex> = OnceLock::new();
    static END: OnceLock<Regex> = OnceLock::new();
    let mut quoted = code_spans(cell);
    // A quote mark inside a code span is code: it opens and closes nothing outside.
    let mut prose = cell.to_owned();
    for span in &quoted {
        prose.replace_range(span.clone(), &" ".repeat(span.len()));
    }
    quoted.extend(
        regex(&QUOTED, r#""[^"]*"|(?:\A|\W)('[^']*')"#)
            .captures_iter(&prose)
            .filter_map(|found| found.get(1).or_else(|| found.get(0)))
            .map(|found| found.range()),
    );
    let end = regex(&END, r";|·|(?:\A|[\s(])[A-Za-z-]+:(?:\s|\z)");
    regex(&NAME, r"(?i)(?:\A|[^\w-])(deploy-hold\s*:)")
        .captures_iter(cell)
        .filter_map(|found| found.get(1))
        .filter(|name| !quoted.iter().any(|span| span.contains(&name.start())))
        .filter_map(|name| {
            let rest = &cell[name.end()..];
            field(rest[..end.find(rest).map_or(rest.len(), |next| next.start())].trim())
        })
        .collect()
}

/// Exactly one `host=` and `unit=`, at most one `until=`, and nothing else.
fn field(value: &str) -> Option<Field> {
    let mut named = BTreeMap::new();
    for token in value.strip_suffix('.').unwrap_or(value).split_whitespace() {
        let (key, text) = token.split_once('=')?;
        if !matches!(key, "host" | "unit" | "until") || named.insert(key, text).is_some() {
            return None;
        }
    }
    let until = match named.get("until") {
        Some(day) => Some(NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?),
        None => None,
    };
    Some(Field {
        host: (*named.get("host")?).to_owned(),
        unit: (*named.get("unit")?).to_owned(),
        until,
    })
}

/// What the snapshot says about holding `unit` off on `host` on the day `today`.
pub fn lookup(
    snapshot: Option<&Snapshot>,
    registry: &HostRegistry,
    host: &str,
    unit: &str,
    today: NaiveDate,
) -> Disposition {
    let Some(snapshot) = snapshot else {
        return Disposition::Unavailable;
    };
    let Some(host) = registry.resolve(host).filter(|_| !retired_unit(unit)) else {
        return Disposition::NotHeld;
    };
    let rows = rows(&snapshot.text);
    let retired: BTreeSet<_> = retirement_pairs(rows.iter().copied())
        .map(|(target, _)| target)
        .collect();
    let mut count = BTreeMap::<u64, usize>::new();
    for row in &rows {
        *count.entry(row.id).or_default() += 1;
    }
    rows.iter()
        // A number that two rows carry is not one decision.
        .filter(|row| row.tabled && !retired.contains(&row.id) && count[&row.id] == 1)
        .flat_map(|row| {
            fields(row.cell)
                .into_iter()
                .map(move |field| (row.id, field))
        })
        .filter(|(_, field)| {
            field.unit == unit
                && field.until.is_none_or(|last| today <= last)
                && registry
                    .resolve(&field.host)
                    .is_some_and(|named| named.id == host.id)
        })
        .max_by_key(|(id, _)| *id)
        .map_or(Disposition::NotHeld, |(id, field)| {
            Disposition::Held(VerifiedHold {
                host: host.id.clone(),
                unit: field.unit,
                decision: format!("D-{id}"),
                revision: snapshot.revision.clone(),
                until: field.until,
            })
        })
}
