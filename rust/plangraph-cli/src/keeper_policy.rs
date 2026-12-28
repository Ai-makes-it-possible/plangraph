//! Policy for verified evidence assembled by Keeper.

#[cfg(unix)]
mod claim_activity;
#[cfg(unix)]
mod claim_watchdog;
pub(crate) mod decision_parts;
pub mod deploy_hold;
mod deploy_pending;
mod deploy_snapshot;
mod lane_ancestry;
mod local;
mod merge_refresh;
mod merge_scope;
pub(crate) mod merged_pr_batch;
pub(crate) mod question_rules;
mod refresh_observations;
#[cfg(unix)]
pub(crate) mod refresh_preview;
pub(crate) mod review_vote;
#[cfg(unix)]
mod spec_gate;
mod watch_report;
#[cfg(unix)]
#[doc(hidden)]
pub use refresh_preview::deployment::selected_snapshot;
#[cfg(unix)]
pub(crate) mod signal_sender;

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

#[cfg(unix)]
pub use refresh_preview::{bind_embedded_snapshot_cache, run_keeper_daemon};

pub(crate) const NATIVE_REFRESH_READY: &str = "keeper: native merge refresh installed";

type Release = (String, BTreeSet<String>, BTreeSet<String>);

/// Keeper's full commit ID: 40 or 64 lowercase hex digits.
pub(crate) fn is_commit_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The newest commit that the evidence of the item's epoch records, read as Keeper verifies it.
pub(crate) fn evidence_head<'a>(evidence: &'a Value, epoch: &Value) -> Option<&'a str> {
    evidence
        .as_array()?
        .iter()
        .rev()
        .filter(|row| &row["epoch"] == epoch)
        .find_map(|row| {
            let reference = &row["ref"];
            let commit = reference["commit"].as_str();
            match row["kind"].as_str()? {
                "commit" => reference["sha"].as_str().or(commit),
                "commit+ci" => commit,
                _ => None,
            }
            .filter(|sha| is_commit_id(sha))
        })
}

#[derive(Deserialize)]
struct HostScope {
    named: BTreeSet<String>,
    reporting: BTreeSet<String>,
}

impl HostScope {
    /// Resolve the item's names against the roster, which also contains hosts with no receipt.
    fn required(self) -> BTreeSet<String> {
        let named: BTreeSet<_> = self.named.intersection(&self.reporting).cloned().collect();
        if named.is_empty() {
            return self.reporting;
        }
        named
    }
}

#[derive(Deserialize)]
struct Deployment {
    named: BTreeSet<String>,
    coverage: BTreeMap<String, Option<Release>>,
    landings: BTreeSet<String>,
    targets: BTreeSet<String>,
}

impl Deployment {
    /// Assemble the host-sync proof only after every required release covers all landings.
    fn proof(self) -> Option<Value> {
        let required = HostScope {
            named: self.named,
            reporting: self.coverage.keys().cloned().collect(),
        }
        .required();
        let first = required.first()?;
        if self.landings.is_empty() {
            return None;
        }
        let mut hosts = BTreeMap::new();
        let mut binaries = BTreeMap::new();
        for host in &required {
            let (revision, ancestors, installed) = self.coverage.get(host)?.as_ref()?;
            if !self.landings.is_subset(ancestors) {
                return None;
            }
            hosts.insert(host, revision);
            let units: Vec<_> = self
                .targets
                .iter()
                .filter(|unit| {
                    unit.strip_prefix("bin:")
                        .is_some_and(|name| installed.contains(name))
                })
                .collect();
            binaries.insert(host, units);
        }
        Some(json!({
            "source": "host-sync",
            "id": format!("host-sync:{}", hosts[first]),
            "landings": self.landings,
            "hosts": hosts,
            "binaries": binaries,
        }))
    }
}

/// Print the open questions and operator tasks that lack a part, oldest first.
fn question_report() -> i32 {
    let env = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let read = crate::ci_watch::keeper::http(&env).and_then(|keeper| keeper.question_items());
    match read {
        Ok((items, aliases)) => {
            println!("{}", question_rules::report(&items, &aliases));
            0
        }
        Err(error) => {
            eprintln!("keeper-policy question-report: {error}");
            1
        }
    }
}

/// Read internal Keeper facts on stdin and return the JSON policy result.
pub fn run(args: &[String]) -> i32 {
    #[cfg(unix)]
    if args
        .first()
        .is_some_and(|action| action == "claim-watchdog")
    {
        return claim_watchdog::run(&args[1..]);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|action| action == "client") {
        return refresh_preview::client(&args[1..]).unwrap_or_else(|error| {
            eprintln!("keeper client: {error}");
            1
        });
    }
    #[cfg(unix)]
    if args
        .first()
        .is_some_and(|action| action == "serve-merge-refresh")
    {
        return refresh_preview::serve(&args[1..]);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|action| action == "merge-refresh") {
        return refresh_preview::run(&args[1..]);
    }
    if args.len() == 1 && args[0] == "question-report" {
        return question_report();
    }
    let input = io::stdin().lock();
    let result = match args.first().map(String::as_str).filter(|_| args.len() == 1) {
        Some("review-vote") => serde_json::from_reader::<_, review_vote::Request>(input)
            .and_then(|request| request.read().map_err(serde_json::Error::io)),
        Some("deploy-pending") => {
            return match serde_json::from_reader::<_, deploy_pending::Request>(input)
                .map_err(io::Error::other)
                .and_then(deploy_pending::Request::missing)
            {
                Ok(missing) => {
                    println!("{}", json!(missing));
                    0
                }
                Err(error) => {
                    eprintln!("keeper-policy deploy-pending: {error}");
                    1
                }
            };
        }
        Some("host-sync-proof") => serde_json::from_reader::<_, Deployment>(input)
            .map(|deployment| json!(deployment.proof())),
        Some("local-ref") => serde_json::from_reader(input).map(|input| local::reference(&input)),
        Some("local-check") => serde_json::from_reader(input).map(|input| local::verify(&input)),
        Some("refresh-merged-default-ref") => {
            return match serde_json::from_reader::<_, merge_refresh::Refresh>(input) {
                Ok(request) => request.run(),
                Err(error) => {
                    eprintln!("keeper-policy: invalid refresh facts ({error})");
                    2
                }
            };
        }
        Some("order-merge-refresh-projects") => serde_json::from_reader(input)
            .map(|projects| json!(merge_refresh::order_projects(projects))),
        Some("merge-scope") => {
            return match serde_json::from_reader::<_, merge_scope::Request>(input)
                .map_err(|error| format!("invalid merge scope request: {error}"))
                .and_then(|request| {
                    request.plan(std::time::Instant::now() + std::time::Duration::from_secs(30))
                }) {
                Ok(scope) => {
                    println!("{}", json!(scope));
                    0
                }
                Err(error) => {
                    eprintln!("keeper-policy merge-scope: {error}");
                    1
                }
            };
        }
        Some("close-scan-projects") => {
            serde_json::from_reader::<_, merge_refresh::CloseScan>(input)
                .map(|scan| json!(scan.projects()))
        }
        Some("batch-lane-ancestry") => serde_json::from_reader::<_, lane_ancestry::Request>(input)
            .map(lane_ancestry::Request::read),
        Some("batch-refresh-observations") => {
            serde_json::from_reader::<_, refresh_observations::Request>(input)
                .map(refresh_observations::Request::read)
        }
        Some("batch-merged-prs") => serde_json::from_reader::<_, merged_pr_batch::Request>(input)
            .map(merged_pr_batch::Request::read),
        Some("deploy-part-hosts") => serde_json::from_reader(input)
            .map(|parts| json!(deploy_snapshot::part_host_scopes(parts))),
        Some("batch-deploy-snapshot") => {
            return match serde_json::from_reader::<_, deploy_snapshot::Request>(input) {
                Ok(request) => match request.read() {
                    Ok(report) => {
                        println!("{report}");
                        0
                    }
                    Err(reason) => {
                        eprintln!("keeper-policy: {reason}");
                        1
                    }
                },
                Err(error) => {
                    eprintln!("keeper-policy: invalid deploy snapshot facts ({error})");
                    2
                }
            };
        }
        _ => {
            eprintln!("usage: plangraph keeper-policy deploy-pending|host-sync-proof|local-ref|local-check|refresh-merged-default-ref|order-merge-refresh-projects|close-scan-projects|batch-deploy-snapshot|deploy-part-hosts|batch-lane-ancestry|batch-refresh-observations|batch-merged-prs|merge-refresh|merge-scope|question-report|review-vote");
            return 2;
        }
    };
    match result {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(error) => {
            eprintln!("keeper-policy: invalid evidence facts ({error})");
            2
        }
    }
}
