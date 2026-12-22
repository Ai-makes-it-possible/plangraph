use super::{Context, Observation};
use crate::ci_watch::github::{self, Gh, Github};
use crate::land::main_gh::{self, GhSource, MATRIX};
use crate::land::main_state::{Matrix, Run, Source};
use crate::oversight::finding::{Severity, Signal};
use pg_worker_core::fast_check_stamp::full;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    let repo = checkout(ctx);
    let mut source = source(&repo, "main", ctx.env)?;
    let (signals, data) = if ctx.check.id == "ci.main-red" {
        let initial = source.tip()?;
        let runs = source.runs(&initial)?;
        let matrix = source.inventory(&initial, &main_gh::matrix_from_toml(MATRIX)?)?;
        if initial != source.tip()? {
            return Err("main moved during required job collection".into());
        }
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
        let signals = candidates(&repo, &rows, ctx.now, ctx.check.limit, |repo, head, now| {
            verify_full(ctx.env, repo, head, now)
        });
        (signals, json!(current))
    };
    Ok(Observation {
        blind: None,
        signals,
        data,
        complete: true,
    })
}

/// Use the service's merged settings for the landing-host receipt registry.
pub(super) fn verify_full(
    env: &BTreeMap<String, String>,
    repo: &Path,
    head: &str,
    now: i64,
) -> Result<full::FullStamp, String> {
    let registry = env
        .get(full::REGISTRY_ENV)
        .filter(|v| !v.is_empty())
        .ok_or("PG_LANDING_HOSTS is required for full host-suite proof")?;
    full::verify_recorded_with_registry(repo, head, now, Path::new(registry))
}

/// Resolve the same checkout for forge and local evidence reads from any service cwd.
pub(super) fn checkout(ctx: &Context<'_>) -> PathBuf {
    ctx.probe
        .setting("PG_REPO")
        .map_or_else(|| ctx.home.join("code/plangraph"), PathBuf::from)
}

fn load_prior<T: serde::de::DeserializeOwned + Default>(value: &Value) -> Result<T, String> {
    if value.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(value.clone()).map_err(|_| "invalid repo check checkpoint".into())
}

struct JobEvidence<'a> {
    conclusion: &'a str,
    finished: i64,
    run: u64,
    attempt: u32,
    ok: bool,
}

impl JobEvidence<'_> {
    /// Order completed evidence by its forge completion and attempt identity.
    fn order(&self) -> (i64, u64, u32) {
        (self.finished, self.run, self.attempt)
    }
}

/// Report required jobs that have stayed red past the threshold.
pub(super) fn red_signals(
    runs: &[Run],
    matrix: &Matrix,
    prior: &BTreeMap<String, i64>,
    now: i64,
    limit: i64,
) -> (Vec<Signal>, BTreeMap<String, i64>) {
    let fast_tip = runs
        .iter()
        .any(|run| run.on_ref("main") && run.event == "push" && run.fast);
    let mut latest: BTreeMap<(bool, &str), JobEvidence<'_>> = BTreeMap::new();
    for run in runs
        .iter()
        .filter(|run| run.on_ref("main") || fast_tip && !run.fast)
    {
        for attempt in run
            .attempts
            .iter()
            .filter(|attempt| attempt.status == "completed")
        {
            let Some(required) = crate::land::main_state::expected_jobs(matrix, attempt) else {
                continue;
            };
            if attempt.concluded <= 0 {
                continue;
            }
            for (name, ok, conclusion) in required {
                let evidence = JobEvidence {
                    conclusion,
                    finished: attempt.concluded,
                    run: run.id,
                    attempt: attempt.number,
                    ok,
                };
                let key = (run.fast, name);
                if latest
                    .get(&key)
                    .is_none_or(|prior| prior.order() <= evidence.order())
                {
                    latest.insert(key, evidence);
                }
            }
        }
    }
    let mut red: BTreeMap<&str, JobEvidence<'_>> = BTreeMap::new();
    for ((_, job), evidence) in latest {
        // Tested fast-forwards need both generations. Report the older failure for a shared name.
        if !evidence.ok
            && red
                .get(job)
                .is_none_or(|prior| evidence.order() < prior.order())
        {
            red.insert(job, evidence);
        }
    }
    let mut signals = vec![];
    let mut since = BTreeMap::new();
    for (
        job,
        JobEvidence {
            conclusion,
            finished,
            run,
            ..
        },
    ) in red
    {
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
    repo: &Path,
    rows: &[Candidate],
    now: i64,
    limit: i64,
    verify_full: impl Fn(&Path, &str, i64) -> Result<full::FullStamp, String>,
) -> Vec<Signal> {
    let mut signals = Vec::new();
    for row in rows {
        if now.saturating_sub(row.seen) < limit {
            continue;
        }
        let Err(reason) = verify_candidate(row, verify_full(repo, &row.head, now)) else {
            continue;
        };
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
        signal.evidence =
            json!({"branch":row.branch,"head":row.head,"seen_at":row.seen,"reason":reason});
        signals.push(signal);
    }
    signals
}

/// Match the published receipt to the tree observed for the candidate at the forge.
fn verify_candidate(row: &Candidate, stamp: Result<full::FullStamp, String>) -> Result<(), String> {
    if stamp?.tree != row.tree {
        return Err("full host-suite receipt tree differs from the observed candidate".into());
    }
    Ok(())
}

/// Build a GitHub source for the checkout's origin and branch.
pub(super) fn source(
    repo: &Path,
    branch: &str,
    env: &BTreeMap<String, String>,
) -> Result<GhSource<Gh>, String> {
    let origin = pg_worker_core::git::git(repo, &["remote", "get-url", "origin"])
        .map_err(|e| e.to_string())?;
    let repo = github::repository(&origin)?;
    Ok(GhSource {
        gh: Gh { repo },
        branch: branch.into(),
        now: || chrono::Utc::now().timestamp(),
        land_app: env
            .get("PLANGRAPH_LAND_APP_ID")
            .and_then(|value| main_gh::land_app_id(value)),
    })
}

/// Require a full hexadecimal Git object ID.
fn full_sha(head: &str) -> bool {
    head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit())
}
