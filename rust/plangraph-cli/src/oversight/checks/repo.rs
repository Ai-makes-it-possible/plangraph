use super::{Context, Observation};
use crate::ci_watch::github::{self, Gh, Github};
use crate::land::main_gh::{self, GhSource, MATRIX};
use crate::land::main_state::{Matrix, Run, Source};
use crate::oversight::finding::{Severity, Signal};
use crate::oversight::inbox::read_json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct FullStamp {
    pub version: u32,
    pub kind: String,
    pub head: String,
    pub tree: String,
    pub host: String,
    pub run_id: String,
    pub job_id: String,
    pub result: String,
    pub suites: BTreeMap<String, Suite>,
    pub finished_at: i64,
    pub expires_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Suite {
    pub cases: u64,
    pub exit: i32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Candidate {
    pub branch: String,
    pub head: String,
    pub tree: String,
    pub seen: i64,
    pub urgent: bool,
}

/// Collect current GitHub evidence and evaluate the requested repository check.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let repo = ctx
        .probe
        .setting("PG_REPO")
        .map(PathBuf::from)
        .map_or_else(std::env::current_dir, Ok)
        .map_err(|e| e.to_string())?;
    let mut source = source(&repo, "main")?;
    let (signals, data) = if ctx.check.id == "ci.main-red" {
        let initial = source.tip()?;
        let runs = source.runs(&initial)?;
        if initial != source.tip()? {
            return Err("main moved during required job collection".into());
        }
        let matrix = main_gh::matrix_from_toml(MATRIX)?;
        let prior = load_prior(&ctx.prior)?;
        let (signals, since) = red_signals(&runs, &matrix, &prior, ctx.now, ctx.check.limit);
        (signals, json!(since))
    } else {
        let latest = source.gh.pages("pulls?state=open&per_page=100", None)?;
        let prior = load_prior::<BTreeMap<String, Candidate>>(&ctx.prior)?;
        let mut current = BTreeMap::new();
        for row in latest {
            let Some(branch) = row["head"]["ref"].as_str() else {
                continue;
            };
            if !branch.starts_with("batch/") && !branch.starts_with("land/train-") {
                continue;
            }
            let head = row["head"]["sha"]
                .as_str()
                .filter(|head| full_sha(head))
                .ok_or("candidate has no full head SHA")?;
            let old = prior.get(branch).filter(|old| old.head == head);
            let tree = if let Some(old) = old {
                old.tree.clone()
            } else {
                source.gh.value(&format!("git/commits/{head}"))?["tree"]["sha"]
                    .as_str()
                    .filter(|tree| full_sha(tree))
                    .ok_or("candidate head has no tree SHA")?
                    .to_owned()
            };
            let urgent = branch.starts_with("batch/")
                || row["labels"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label["name"] == "ci-full"));
            current.insert(
                branch.to_owned(),
                Candidate {
                    branch: branch.into(),
                    head: head.into(),
                    tree,
                    seen: old.map_or(ctx.now, |old| old.seen),
                    urgent,
                },
            );
        }
        let rows: Vec<_> = current.values().cloned().collect();
        let list = |name| -> BTreeSet<String> {
            ctx.probe
                .setting(name)
                .unwrap_or_default()
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let hosts = list("PLANGRAPH_BUILD_HOSTS");
        let suites = list("PLANGRAPH_FULL_REQUIRED_SUITES");
        let signals = candidates(&rows, ctx.now, ctx.check.limit, &hosts, &suites, |head| {
            read_json(&stamp_path(&repo, head)?)
        })?;
        (signals, json!(current))
    };
    Ok(Observation {
        blind: None,
        signals,
        data,
        complete: true,
    })
}

fn load_prior<T: serde::de::DeserializeOwned + Default>(value: &Value) -> Result<T, String> {
    if value.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(value.clone()).map_err(|_| "invalid repo check checkpoint".into())
}

/// Report required jobs that have stayed red past the threshold.
pub(super) fn red_signals(
    runs: &[Run],
    matrix: &Matrix,
    prior: &BTreeMap<String, i64>,
    now: i64,
    limit: i64,
) -> (Vec<Signal>, BTreeMap<String, i64>) {
    let mut latest: BTreeMap<&str, (&str, i64, u64)> = BTreeMap::new();
    for run in runs {
        for attempt in run
            .attempts
            .iter()
            .filter(|attempt| attempt.status == "completed")
        {
            let Some(required) = matrix.tiers.get(&attempt.tier) else {
                continue;
            };
            for job in &attempt.jobs {
                let Some(conclusion) = job.conclusion.as_deref() else {
                    continue;
                };
                if !required.contains_key(&job.name) || attempt.concluded <= 0 {
                    continue;
                }
                let done =
                    latest
                        .entry(&job.name)
                        .or_insert((conclusion, attempt.concluded, run.id));
                if (attempt.concluded, run.id) >= (done.1, done.2) {
                    *done = (conclusion, attempt.concluded, run.id);
                }
            }
        }
    }
    let mut signals = vec![];
    let mut since = BTreeMap::new();
    for (job, (conclusion, finished, run)) in latest {
        if matches!(conclusion, "success" | "neutral" | "skipped") {
            continue;
        }
        let red_since = prior.get(job).copied().unwrap_or(finished).min(finished);
        since.insert(job.to_owned(), red_since);
        if now.saturating_sub(red_since) < limit {
            continue;
        }
        let mut signal = Signal::new(
            job,
            Severity::Urgent,
            &format!("required main check {job} remains red"),
        );
        signal.key = Some(format!("ci.main-red:tests:{job}"));
        signal.evidence =
            json!({"run":run,"job":job,"red_since":red_since,"conclusion":conclusion});
        signals.push(signal);
    }
    (signals, since)
}

/// Report aged integration heads without matching full-suite evidence.
pub(super) fn candidates(
    rows: &[Candidate],
    now: i64,
    limit: i64,
    hosts: &BTreeSet<String>,
    suites: &BTreeSet<String>,
    mut stamp: impl FnMut(&str) -> Result<Option<FullStamp>, String>,
) -> Result<Vec<Signal>, String> {
    let mut signals = Vec::new();
    for row in rows {
        if now.saturating_sub(row.seen) < limit {
            continue;
        }
        if stamp(&row.head)?.is_some_and(|stamp| {
            stamp.version == 1
                && stamp.kind == "full"
                && stamp.head == row.head
                && stamp.tree == row.tree
                && stamp.result == "pass"
                && hosts.contains(&stamp.host)
                && !stamp.run_id.trim().is_empty()
                && !stamp.job_id.trim().is_empty()
                && !suites.is_empty()
                && suites.iter().all(|name| {
                    stamp
                        .suites
                        .get(name)
                        .is_some_and(|suite| suite.cases > 0 && suite.exit == 0)
                })
                && (1..=now).contains(&stamp.finished_at)
                && stamp.expires_at.is_none_or(|expires| now <= expires)
        }) {
            continue;
        }
        let prefix: String = row.head.chars().take(8).collect();
        let severity = if row.urgent {
            Severity::Urgent
        } else {
            Severity::Warn
        };
        let mut signal = Signal::new(
            &row.branch,
            severity,
            &format!("{} has no green full CI stamp at {prefix}", row.branch),
        );
        signal.key = Some(format!("integration.unproven:{}:{prefix}", row.branch));
        signal.evidence = json!({"branch":row.branch,"head":row.head,"seen_at":row.seen});
        signals.push(signal);
    }
    Ok(signals)
}

/// Build a GitHub source for the checkout's origin and branch.
pub(super) fn source(repo: &Path, branch: &str) -> Result<GhSource<Gh>, String> {
    let origin = pg_worker_core::git::git(repo, &["remote", "get-url", "origin"])
        .map_err(|e| e.to_string())?;
    let repo = github::repository(&origin)?;
    Ok(GhSource {
        gh: Gh { repo },
        branch: branch.into(),
        now: || chrono::Utc::now().timestamp(),
        land_app: main_gh::land_app_from_env(),
    })
}

/// Require a full hexadecimal Git object ID.
fn full_sha(head: &str) -> bool {
    head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Resolve the full-suite receipt for a specific head.
fn stamp_path(repo: &Path, head: &str) -> Result<PathBuf, String> {
    if !full_sha(head) {
        return Err("a full candidate SHA is required".into());
    }
    pg_worker_core::worktree::fast_check_stamp(repo, head)
        .map(|path| path.with_extension("full.json"))
        .map_err(|error| error.to_string())
}
