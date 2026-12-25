//! Classify one revision-pinned ledger per expected host.
use super::ledger::{Ledger, Pins};
use pg_worker_core::hosts::{HostEntry, HostRegistry};
use pg_worker_core::redact;
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, io, path::Path};

pub const LEDGER_MAX_AGE_SECONDS: i64 = 3600;

/// A deployment host of `repo_id`: it holds the checkout and is not an inventory-only entry.
pub(crate) fn deploy_host(host: &HostEntry, repo_id: &str) -> bool {
    !host.inventory_only() && host.repo(repo_id).is_some()
}

/// A ledger written at `written_at` is fresh at `now` when it is at most one hour old.
pub(crate) fn fresh(written_at: i64, now: i64) -> bool {
    written_at > 0
        && now
            .checked_sub(written_at)
            .is_some_and(|age| (0..=LEDGER_MAX_AGE_SECONDS).contains(&age))
}

#[derive(Clone, Copy)]
pub struct Candidate<'a> {
    pub name: &'a str,
    pub ledger: &'a Ledger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Classification {
    Counted,
    Missing,
    Stale,
    Outdated,
}

pub struct HostView<'a> {
    pub host: String,
    pub class: Classification,
    pub candidate: Option<&'a str>,
    pub ledger: Option<&'a Ledger>,
}

pub struct FleetView<'a> {
    pub hosts: Vec<HostView<'a>>,
}

impl HostView<'_> {
    /// Entries this host has pending, or why it cannot be counted.
    pub(crate) fn not_live(&self) -> Result<usize, String> {
        if let Some(reason) = self.ledger.and_then(|ledger| ledger.reason.as_deref()) {
            let cause = reason.lines().next().unwrap_or("no cause given");
            return Err(format!("sample failed: {}", redact::redact(cause)));
        }
        match (self.class, self.ledger) {
            (Classification::Counted, Some(ledger)) => Ok(ledger
                .rows
                .iter()
                .filter(|row| row.entry.state.pending())
                .count()),
            (Classification::Stale, _) => Err("observation stale".into()),
            (Classification::Outdated, _) => Err("observation outdated".into()),
            (Classification::Counted | Classification::Missing, _) => {
                Err("observation missing".into())
            }
        }
    }
}

/// Select by canonical ID, newest timestamp and then ascending candidate name.
pub fn fleet_view<'a>(
    registry: &HostRegistry,
    repo_id: &str,
    pins: &Pins,
    now: i64,
    candidates: &[Candidate<'a>],
) -> Result<FleetView<'a>, String> {
    registry.validate().map_err(|error| error.to_string())?;
    let expected: BTreeMap<_, _> = registry
        .hosts
        .iter()
        .filter(|host| deploy_host(host, repo_id))
        .map(|host| (host.id.as_str(), host))
        .collect();
    if expected.is_empty() {
        return Err(format!("no registry hosts for {repo_id}"));
    }
    let mut selected: BTreeMap<&str, Candidate<'a>> = BTreeMap::new();
    for candidate in candidates {
        let Some(host) = registry
            .resolve(&candidate.ledger.host)
            .filter(|host| expected.contains_key(host.id.as_str()))
        else {
            continue;
        };
        let rank = |record: &Candidate<'a>| {
            (
                record.ledger.host == host.id,
                record.ledger.written_at.max(0),
                std::cmp::Reverse(record.name),
            )
        };
        let current = selected.entry(&host.id).or_insert(*candidate);
        if rank(candidate) > rank(current) {
            *current = *candidate;
        }
    }
    let hosts = expected
        .into_keys()
        .map(|id| {
            let candidate = selected.get(id);
            let ledger = candidate.map(|candidate| candidate.ledger);
            let class = match ledger {
                None => Classification::Missing,
                Some(ledger) if ledger.pins.as_ref() != Some(pins) || !ledger.complete() => {
                    Classification::Outdated
                }
                Some(ledger) if !fresh(ledger.written_at, now) => Classification::Stale,
                Some(_) => Classification::Counted,
            };
            HostView {
                host: id.into(),
                class,
                candidate: candidate.map(|row| row.name),
                ledger,
            }
        })
        .collect();
    Ok(FleetView { hosts })
}

/// Each expected host's debt; a host whose ledger cannot be read is named, the others counted.
pub(crate) fn directory_debt(
    directory: &Path,
    registry: &HostRegistry,
    repo_id: &str,
    pins: &Pins,
    now: i64,
) -> Option<super::report::Debt> {
    let (records, unreadable) = match read_directory(directory, registry, repo_id) {
        Ok(read) => read,
        // Nothing has been sampled yet.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(_) => return None,
    };
    let candidates: Vec<_> = records
        .iter()
        .map(|(name, ledger)| Candidate { name, ledger })
        .collect();
    let view = fleet_view(registry, repo_id, pins, now, &candidates).ok()?;
    Some(
        view.hosts
            .iter()
            .map(|host| {
                let debt = if unreadable.contains(&host.host) {
                    Err("ledger unreadable".into())
                } else {
                    host.not_live()
                };
                (host.host.clone(), debt)
            })
            .collect(),
    )
}

/// Read ledger candidates for the deterministic fleet view; `None` when an expected host's
/// ledger cannot be read.
pub(crate) fn directory_records(
    directory: &Path,
    registry: &HostRegistry,
    repo_id: &str,
) -> Option<Vec<(String, Ledger)>> {
    read_directory(directory, registry, repo_id)
        .ok()
        .filter(|(_, unreadable)| unreadable.is_empty())
        .map(|(records, _)| records)
}

/// The readable ledgers, and the expected hosts whose own ledger file cannot be read.
type Directory = (Vec<(String, Ledger)>, BTreeSet<String>);

fn read_directory(
    directory: &Path,
    registry: &HostRegistry,
    repo_id: &str,
) -> io::Result<Directory> {
    let mut records = Vec::new();
    let mut unreadable = BTreeSet::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str());
        match (name, Ledger::read(&path)) {
            (Some(name), Ok(ledger)) => records.push((name.to_owned(), ledger)),
            _ => unreadable.extend(
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|id| registry.resolve(id))
                    .filter(|host| deploy_host(host, repo_id))
                    .map(|host| host.id.clone()),
            ),
        }
    }
    Ok((records, unreadable))
}
