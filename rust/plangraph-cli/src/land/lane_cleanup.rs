//! `plangraph lane-cleanup`: judge every remote branch and delete the provably finished ones.
//!
//! The classes are in `lane_scope` and `lane_proof`; `--merged-branches` holds the branches outside
//! `lane/*` to the stricter rule of `merged_branches`. Dry run is the default. Any unresolved
//! protection (claims, open PRs as head or base, checkout, hold, repository binding) keeps the head.
use super::lane_proof::{classify, out, record_replacement, replacements, Class};
use super::lane_report::Report;
use super::lane_scope::{Judgement, Scope};
use super::{lane_gate, lane_probe};
use pg_worker_core::{lane_delete, lane_repo, run::record_io};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "merged_branches.rs"]
mod merged_branches;
use merged_branches::Merged;

pub(super) const USAGE: &str = "usage:\n  plangraph lane-cleanup delete-gate REMOTE REF SHA\n  plangraph lane-cleanup --repo DIR --state DIR --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME] [--claims-reader CMD] [--run-state DIR] [--refs REF:SHA,... | --close-probes] [--merged-branches] [--stale-days N] [--apply]\n  plangraph lane-cleanup record-replacement --repo DIR --state DIR --batch-key KEY --old REF:SHA --new REF:SHA --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME]\n  plangraph lane-cleanup record-probe --state DIR --gh-repo OWNER/NAME --pr N --head SHA --run-id ID\n  plangraph lane-cleanup close-probes --state DIR --gh-repo OWNER/NAME [--apply]\nHOST defaults to github.com; `local` names a local-path remote (offline fixtures only).\n--apply on a hosted remote needs the land App: site config land_app.issuer and its key file.\nexit: 0 done or kept, 3 a delete was refused (retry), 2 usage or evidence error";

struct Cfg {
    repo: PathBuf,
    state: PathBuf,
    /// The spawner's state directory (run records) the claims reader binds writers from.
    run_state: PathBuf,
    remote: String,
    gh_repo: String,
    gh_host: String,
    claims_reader: Option<String>,
    refs: Option<Vec<(String, String)>>,
    stale_days: u64,
    apply: bool,
    /// Only merged work goes outside `lane/*`.
    merged_branches: bool,
}

impl Cfg {
    fn gh_target(&self) -> String {
        lane_repo::target(&self.gh_host, &self.gh_repo)
    }
}

pub fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

pub(super) fn pair(text: &str) -> Result<(String, String), String> {
    let (reference, sha) = text.rsplit_once(':').ok_or("expected REF:SHA")?;
    if !lane_delete::is_lane_ref(reference) || !lane_delete::valid_sha(sha) {
        return Err(format!("not a lane ref and exact SHA: {text}"));
    }
    Ok((reference.into(), sha.into()))
}

pub fn run(args: &[String]) -> i32 {
    let result = match args.first().map(String::as_str) {
        Some("record-replacement") => record_replacement(&args[1..]).map(|_| 0),
        Some("record-probe") => lane_probe::record(&args[1..]).map(|_| 0),
        Some("close-probes") => lane_probe::close(&args[1..]),
        Some("delete-gate") => Ok(lane_gate::run(&args[1..])),
        Some(first) if first.starts_with("--") => {
            let mut report = Report::default();
            let result = sweep(args, &mut report);
            return report.finish(result);
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("lane-cleanup: {error}");
            2
        }
    }
}

pub(super) fn state_dir(args: &[String]) -> Result<PathBuf, String> {
    let state = PathBuf::from(flag(args, "--state").ok_or(USAGE)?);
    record_io::ensure_private_dir(&state).map_err(|e| e.to_string())?;
    Ok(state)
}

pub(super) fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// `--run-state`, else `PG_SWEEP_STATE`, else the reader's own default: never the cleanup state.
fn run_state(args: &[String]) -> PathBuf {
    flag(args, "--run-state")
        .or_else(|| std::env::var("PG_SWEEP_STATE").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/state/plangraph"))
}

pub(super) fn gh_host(args: &[String]) -> String {
    flag(args, "--gh-host").unwrap_or_else(|| "github.com".into())
}

pub(super) fn append(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

fn config(args: &[String]) -> Result<Cfg, String> {
    let refs = match flag(args, "--refs") {
        Some(list) => Some(
            list.split(',')
                .filter(|s| !s.is_empty())
                .map(pair)
                .collect::<Result<_, _>>()?,
        ),
        None => None,
    };
    Ok(Cfg {
        repo: PathBuf::from(flag(args, "--repo").ok_or(USAGE)?),
        state: state_dir(args)?,
        run_state: run_state(args),
        remote: flag(args, "--remote").unwrap_or_else(lane_delete::remote_name),
        gh_repo: flag(args, "--gh-repo").ok_or(USAGE)?,
        gh_host: gh_host(args),
        claims_reader: flag(args, "--claims-reader"),
        refs,
        stale_days: flag(args, "--stale-days")
            .and_then(|d| d.parse().ok())
            .unwrap_or(3),
        apply: args.iter().any(|a| a == "--apply"),
        merged_branches: args.iter().any(|a| a == "--merged-branches"),
    })
}

#[derive(Default)]
struct Tally {
    eligible: usize,
    protected: usize,
    attempted: usize,
    deleted: usize,
    absent: usize,
    moved: usize,
    refused: usize,
    deferred: usize,
    stale: usize,
    classes: BTreeMap<String, usize>,
}

fn restore_file(cfg: &Cfg, made: &mut Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(file) = made {
        return Ok(file.clone());
    }
    let dir = cfg.state.join("sweep");
    record_io::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = dir.join(format!("{ts}.tsv"));
    record_io::atomic_write_private(&path, b"repo\tpath\tbranch\tsha\tPR\n")
        .map_err(|e| e.to_string())?;
    *made = Some(path.clone());
    Ok(path)
}

/// The `--merged-branches` rule for a branch outside `lane/*`: a merged pull request at exactly
/// this head, and the head's work on main.
fn merged_work(scope: &Scope, merged: &Merged, reference: &str, sha: &str) -> Judgement {
    let keep = |class, why: String| Judgement {
        class,
        verdict: Err(why),
    };
    if let Some(why) = merged.keeps(reference, sha) {
        return keep(Class::Unmerged, why.into());
    }
    let proof = classify(
        scope.repo,
        &scope.main,
        scope.stale_days,
        scope.heads,
        reference,
        sha,
        scope.records,
    );
    match proof {
        Ok(class @ (Class::Merged | Class::InMain)) => Judgement {
            class,
            verdict: Ok("merged pull request at this tip".into()),
        },
        Ok(_) => keep(Class::Unmerged, "its work is not on main".into()),
        Err(why) => keep(Class::Unproven, why),
    }
}

mod sweep;
use sweep::sweep;
