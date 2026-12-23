//! Refuse landing when the current deployed base has overdue or unverifiable fleet evidence.
use crate::deploy_manifest::{
    fleet::{self, HostOutcome, Remote},
    fleet_view::{self, Candidate},
    guard::{self, Exception},
    ledger::Pins,
    report, stamp,
};
use pg_worker_core::hosts::HostRegistry;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What the guard judges against, all of it pinned at the revision main would replace.
struct Inputs {
    pins: Pins,
    exceptions: Vec<Exception>,
    registry: HostRegistry,
    directory: PathBuf,
}

impl Inputs {
    fn load(
        home: &Path,
        repo: &Path,
        revision: &str,
        flags: &BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let release =
            stamp::ReleaseStamp::from_revision(repo, revision).map_err(|e| e.to_string())?;
        let exceptions = stamp::committed_blob(repo, &release.head, stamp::EXCEPTIONS_PATH)
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        let exceptions =
            guard::parse_exceptions(std::str::from_utf8(&exceptions).map_err(|e| e.to_string())?)?;
        let registry = flags
            .get("hosts")
            .map_or_else(|| report::config(home).join("hosts.json"), PathBuf::from);
        Ok(Self {
            pins: Pins::from(&release),
            exceptions,
            registry: HostRegistry::load(&registry).map_err(|e| e.to_string())?,
            directory: flags
                .get("deploy-ledgers")
                .map_or_else(|| report::ledger_dir(home), PathBuf::from),
        })
    }
}

/// Ask the fleet now for queue admission. With `record` each host writes its sample and the
/// returned ledgers are kept for cache readers; without it nothing is written.
pub(super) fn admit(
    home: &Path,
    repo: &Path,
    revision: &str,
    flags: &BTreeMap<String, String>,
    record: bool,
) -> Result<Vec<String>, String> {
    let inputs = Inputs::load(home, repo, revision, flags)?;
    let now = || chrono::Utc::now().timestamp();
    let remote: &dyn Remote = if record {
        &fleet::Processes
    } else {
        &fleet::Preview
    };
    let (result, outcomes) = ask(
        &inputs.registry,
        &inputs.pins,
        &inputs.exceptions,
        &now,
        remote,
    )?;
    if record {
        cache(&inputs.directory, &outcomes);
    }
    result
}

/// Check the revision being replaced against the fleet before advancing main.
pub(super) fn run_cli(
    home: &Path,
    flags: &BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let repo = Path::new(flags.get("repo").ok_or("deploy-guard requires --repo")?);
    let revision = flags.get("base").map_or("HEAD", String::as_str);
    let Inputs {
        pins,
        exceptions,
        registry,
        directory,
    } = Inputs::load(home, repo, revision, flags)?;
    let now = || chrono::Utc::now().timestamp();
    match flags.get("refresh").map(String::as_str) {
        Some("yes") => run_with(
            &registry,
            &pins,
            &exceptions,
            &directory,
            &now,
            &fleet::Processes,
        ),
        Some("no") | None => {
            let records = fleet_view::directory_records(&directory, &registry, report::REPO)
                .ok_or("deploy_ledger_missing: cannot read deploy ledgers")?;
            let candidates = records
                .iter()
                .map(|(name, ledger)| Candidate { name, ledger })
                .collect::<Vec<_>>();
            judge(&registry, &pins, &exceptions, now(), &candidates, None)
        }
        Some(_) => Err("deploy-guard --refresh must be yes or no".into()),
    }
}

/// Judge only this call's returned ledgers before making them available to cache readers.
pub(super) fn run_with(
    registry: &HostRegistry,
    pins: &Pins,
    exceptions: &[Exception],
    directory: &Path,
    now: &dyn Fn() -> i64,
    remote: &dyn Remote,
) -> Result<Vec<String>, String> {
    let (result, outcomes) = ask(registry, pins, exceptions, now, remote)?;
    cache(directory, &outcomes);
    result
}

type Judged = (Result<Vec<String>, String>, Vec<HostOutcome>);

fn ask(
    registry: &HostRegistry,
    pins: &Pins,
    exceptions: &[Exception],
    now: &dyn Fn() -> i64,
    remote: &dyn Remote,
) -> Result<Judged, String> {
    let outcomes = fleet::run_fleet_results(registry, report::REPO, pins, now, remote)
        .map_err(|error| format!("deploy_refresh_failed: {error}"))?;
    let candidates: Vec<_> = outcomes
        .iter()
        .filter_map(|outcome| {
            outcome.ledger.as_ref().ok().map(|ledger| Candidate {
                name: &outcome.host,
                ledger,
            })
        })
        .collect();
    let result = judge(
        registry,
        pins,
        exceptions,
        now(),
        &candidates,
        Some(&outcomes),
    );
    Ok((result, outcomes))
}

fn cache(directory: &Path, outcomes: &[HostOutcome]) {
    match std::fs::create_dir_all(directory) {
        Ok(()) => {
            for (host, error) in fleet::cache_ledgers(directory, outcomes) {
                eprintln!("deploy_guard_cache_failed: {host}: {error}");
            }
        }
        Err(error) => eprintln!("deploy_guard_cache_failed: {error}"),
    }
}

/// Apply the shared deployment guard and distinguish hosts missing from a refresh.
fn judge(
    registry: &HostRegistry,
    pins: &Pins,
    exceptions: &[Exception],
    now: i64,
    candidates: &[Candidate<'_>],
    refresh: Option<&[HostOutcome]>,
) -> Result<Vec<String>, String> {
    let view = fleet_view::fleet_view(registry, report::REPO, pins, now, candidates)?;
    let refusals: Vec<_> = guard::check(Some(&view), exceptions, now)
        .into_iter()
        .map(|finding| {
            if let Some(outcomes) = refresh.filter(|_| finding.code == "deploy_ledger_missing") {
                let reason = outcomes
                    .iter()
                    .find(|outcome| outcome.host == finding.detail)
                    .and_then(|outcome| outcome.ledger.as_ref().err())
                    .map_or("no ledger returned", String::as_str);
                format!("deploy_refresh_failed: {}: {reason}", finding.detail)
            } else {
                format!("{}: {}", finding.code, finding.detail)
            }
        })
        .collect();
    if !refusals.is_empty() {
        return Err(refusals.join("\n"));
    }
    Ok(vec![
        "DEPLOY-LIVE all expected hosts reported within policy".into(),
    ])
}
