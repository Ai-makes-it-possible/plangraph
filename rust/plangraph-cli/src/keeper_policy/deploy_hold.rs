//! Read deployment holds from one pinned snapshot of the operator's decisions.
//!
//! A hold is a named field in the decision cell of an active decision row, ended by `;` or by the
//! end of the cell: `Deploy-Hold: host=<id or alias> unit=<unit file> [until=YYYY-MM-DD]`.
//! Prose gives no hold, and a hold is not a deployment proof.
use crate::deploy_manifest::retired_unit;
use chrono::NaiveDate;
use pg_worker_core::{host_command, hosts::HostRegistry};
use regex::Regex;
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

/// Keeper gives the whole gate fifteen seconds.
const FETCH_LIMIT: Duration = Duration::from_secs(8);
const READ_LIMIT: Duration = Duration::from_secs(3);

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

/// Decision rows outside fenced code, as their number and decision cell.
fn rows(text: &str) -> Vec<(u64, &str)> {
    let mut fenced = false;
    text.lines()
        .filter_map(|line| {
            let body = line.trim_start_matches(' ');
            if line.len() - body.len() <= 3 && (body.starts_with("```") || body.starts_with("~~~"))
            {
                fenced = !fenced;
            }
            if fenced {
                return None;
            }
            let (id, _) = line.strip_prefix("| D-")?.split_once(" |")?;
            Some((id.parse().ok()?, line.split('|').nth(3)?.trim()))
        })
        .collect()
}

/// The decisions a later row supersedes, corrects, withdraws or replaces.
fn retired(rows: &[(u64, &str)]) -> BTreeSet<u64> {
    static OWN: OnceLock<Regex> = OnceLock::new();
    static LATER: OnceLock<Regex> = OnceLock::new();
    static ID: OnceLock<Regex> = OnceLock::new();
    let own = regex(
        &OWN,
        r"(?i)^\W{0,3}(?:superseded|withdrawn|replaced|corrected)\s+by\s+D-([0-9]+)\b",
    );
    let later = regex(
        &LATER,
        r"(?i)\b(?:supersedes|corrects|withdraws|replaces)\s+(D-[0-9]+(?:(?:\s*(?:,\s*and|,|and|&|/|\+))\s*D-[0-9]+)*)",
    );
    let number = regex(&ID, r"[0-9]+");
    let mut retired = BTreeSet::new();
    for &(id, cell) in rows {
        if let Some(found) = own.captures(cell) {
            if found[1].parse().is_ok_and(|newer: u64| newer > id) {
                retired.insert(id);
            }
        }
        for found in later.captures_iter(cell) {
            retired.extend(
                number
                    .find_iter(&found[1])
                    .filter_map(|older| older.as_str().parse::<u64>().ok())
                    .filter(|older| *older < id),
            );
        }
    }
    retired
}

/// The readable `Deploy-Hold:` fields of one cell; a quoted or malformed one holds nothing.
fn fields(cell: &str) -> Vec<Field> {
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    static NAME: OnceLock<Regex> = OnceLock::new();
    static END: OnceLock<Regex> = OnceLock::new();
    let quoted: Vec<_> = regex(&QUOTED, r#"`[^`]*`|"[^"]*"|(?:\A|\W)('[^']*')"#)
        .captures_iter(cell)
        .filter_map(|found| found.get(1).or_else(|| found.get(0)))
        .map(|found| found.range())
        .collect();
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
    let retired = retired(&rows);
    let mut count = BTreeMap::<u64, usize>::new();
    for (id, _) in &rows {
        *count.entry(*id).or_default() += 1;
    }
    rows.iter()
        // A number that two rows carry is not one decision.
        .filter(|(id, _)| !retired.contains(id) && count[id] == 1)
        .flat_map(|&(id, cell)| fields(cell).into_iter().map(move |field| (id, field)))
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

fn git(directory: &Path, args: &[&str], limit: Duration) -> io::Result<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(directory).args(args);
    let mut text = String::new();
    host_command::output_file(&mut command, limit, |mut file| {
        file.read_to_string(&mut text).map(drop)
    })?;
    Ok(text)
}

impl Snapshot {
    /// Read `file` as origin's main holds it, never the checkout; `fetch` asks origin first.
    pub fn read(file: &Path, fetch: bool) -> io::Result<Self> {
        let file = file.canonicalize()?;
        let parent = file
            .parent()
            .ok_or_else(|| io::Error::other("the decisions file has no directory"))?;
        let root = git(parent, &["rev-parse", "--show-toplevel"], READ_LIMIT)?;
        let root = Path::new(root.trim_end());
        let relative = file
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| io::Error::other("the decisions file is outside its repository"))?;
        if fetch {
            git(
                root,
                &[
                    "fetch",
                    "--quiet",
                    "origin",
                    "+refs/heads/main:refs/remotes/origin/main",
                ],
                FETCH_LIMIT,
            )?;
        }
        let revision = git(
            root,
            &["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"],
            READ_LIMIT,
        )?
        .trim_end()
        .to_owned();
        let text = git(
            root,
            &["cat-file", "blob", &format!("{revision}:{relative}")],
            READ_LIMIT,
        )?;
        Ok(Self { revision, text })
    }
}

/// `decisions_file` of the Keeper config, the document Keeper verifies decisions against.
fn decisions_file() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = set("PG_CONFIG").map(PathBuf::from).or_else(|| {
        set("HOME").map(|home| PathBuf::from(home).join(".local/share/plangraph/keeper.json"))
    })?;
    let config: Value = serde_json::from_slice(&std::fs::read(config).ok()?).ok()?;
    config["decisions_file"].as_str().map(PathBuf::from)
}

/// The holds one close check consults. Origin is asked only when the last fetched snapshot
/// already holds a missing pair, so that a withdrawal counts and other checks use no network.
#[derive(Default)]
pub(super) struct CloseHolds {
    file: OnceCell<Option<PathBuf>>,
    fetched: OnceCell<Option<Snapshot>>,
    asked: OnceCell<Option<Snapshot>>,
}

impl CloseHolds {
    /// Whether a verified hold covers the pair; the decision that does is named on stderr.
    pub(super) fn covers(&self, registry: &HostRegistry, host: &str, unit: &str) -> bool {
        if unit.starts_with("bin:") {
            return false;
        }
        let Some(file) = self.file.get_or_init(decisions_file) else {
            return false;
        };
        let today = chrono::Utc::now().date_naive();
        let held = |cell: &OnceCell<Option<Snapshot>>, fetch| {
            let snapshot = cell.get_or_init(|| {
                Snapshot::read(file, fetch)
                    .map_err(|error| {
                        eprintln!("keeper-policy deploy-pending: no hold applies, the decisions cannot be read: {error}");
                    })
                    .ok()
            });
            match lookup(snapshot.as_ref(), registry, host, unit, today) {
                Disposition::Held(hold) => Some(hold),
                Disposition::NotHeld | Disposition::Unavailable => None,
            }
        };
        let Some(hold) = held(&self.fetched, false).and_then(|_| held(&self.asked, true)) else {
            return false;
        };
        let until = hold
            .until
            .map_or_else(String::new, |day| format!(" until {day}"));
        eprintln!(
            "keeper-policy deploy-pending: {host}:{unit} is held off by {}{until} (decisions at {})",
            hold.decision, hold.revision
        );
        true
    }
}
