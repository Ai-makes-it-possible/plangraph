//! `plangraph lane-cleanup`: judge every remote branch and delete the provably finished ones.
//!
//! The classes are in `lane_scope` and `lane_proof`; `--merged-branches` holds the branches outside
//! `lane/*` to the stricter rule of `merged_branches`. Dry run is the default. Any unresolved
//! protection (claims, open PRs as head or base, checkout, hold, repository binding) keeps the head.
use super::lane_guard::load_protection;
use super::lane_order::Attempts;
use super::lane_proof::{classify, out, record_replacement, replacements, Class};
use super::lane_remote::{land_app, refresh, remote_heads, require_sha1, token};
use super::lane_report::Report;
use super::lane_scope::{Judgement, Scope};
use super::{lane_gate, lane_probe};
use crate::site::config::SiteConfig;
use pg_worker_core::{
    cleanup_policy::JOURNAL_FAILED,
    lane_delete::{self, Outcome},
    lane_repo, lockfile,
    run::record_io,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "merged_branches.rs"]
mod merged_branches;
use merged_branches::Merged;

pub(super) const USAGE: &str = "usage:\n  plangraph lane-cleanup delete-gate REMOTE REF SHA\n  plangraph lane-cleanup --repo DIR --state DIR --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME] [--claims-reader CMD] [--run-state DIR] [--refs REF:SHA,... | --close-probes] [--merged-branches] [--stale-days N] [--apply]\n  plangraph lane-cleanup record-replacement --repo DIR --state DIR --batch-key KEY --old REF:SHA --new REF:SHA --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME]\n  plangraph lane-cleanup record-probe --state DIR --gh-repo OWNER/NAME --pr N --head SHA --run-id ID\n  plangraph lane-cleanup close-probes --state DIR --gh-repo OWNER/NAME [--apply]\nHOST defaults to github.com; `local` names a local-path remote (offline fixtures only).\n--apply on a hosted remote needs the land App: site config land_app.issuer and its key file.\nexit: 0 done or kept, 3 a delete was refused (retry), 2 usage or evidence error";

/// Protection data older than this is read again before the next delete.
const FRESH: Duration = Duration::from_secs(120);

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

/// Sweep exact lane refs or perform repository-wide scheduled maintenance.
fn sweep(args: &[String], report: &mut Report) -> Result<i32, String> {
    let cfg = config(args)?;
    let probes = args.iter().any(|arg| arg == "--close-probes");
    if probes && cfg.refs.is_some() {
        return Err("--close-probes requires a repository-wide sweep".into());
    }
    let _lock = lockfile::try_lock(&cfg.state.join("lane-cleanup.lock"))
        .map_err(|e| e.to_string())?
        .ok_or("another lane cleanup is running")?;
    let policy = pg_worker_core::cleanup_policy::Policy::load().map_err(|e| e.to_string())?;
    // Main, the open-PR evidence and the push destination must be one verified repository.
    lane_repo::verify(&cfg.repo, &cfg.remote, &cfg.gh_host, &cfg.gh_repo)?;
    require_sha1(&cfg.repo)?;
    let destination = lane_repo::destination(&cfg.repo, &cfg.remote)?;
    if policy.protects_repo(&cfg.repo).map_err(|e| e.to_string())?
        || policy.protects_remote(&destination)
    {
        println!("protected project {}", cfg.repo.display());
        return Ok(0);
    }
    let home = home_dir();
    let site = SiteConfig::load(&home)?;
    // A local-path remote has nothing to authenticate to; every hosted delete is the App's.
    let mut app = (cfg.apply && !destination.host.is_empty())
        .then(|| land_app(&cfg.repo, &cfg.remote, &home, &site.land_app))
        .transpose()?;
    let probe_status = if probes {
        match lane_probe::close_in(&cfg.state, &cfg.gh_repo, &cfg.gh_target(), cfg.apply) {
            Ok(status) => status,
            Err(error) => {
                report.probe_failed(error);
                2
            }
        }
    } else {
        0
    };
    let auth = token(&mut app)?;
    refresh(&cfg.repo, auth.as_ref(), &cfg.remote)?;
    let main_ref = format!("refs/remotes/{}/main", cfg.remote);
    let main = out(&cfg.repo, &["rev-parse", "--verify", &main_ref])?
        .trim()
        .to_string();
    let all = remote_heads(&cfg.repo, auth.as_ref(), &cfg.remote)?;
    // A train scope is the exact frozen refs and SHAs; nothing else enters the deletion set.
    let mut heads: Vec<(String, String)> = match &cfg.refs {
        None => all.clone(),
        Some(scope) => {
            for (r, s) in scope.iter().filter(|p| !all.contains(p)) {
                println!("branch {r} {s} absent-or-moved kept");
            }
            scope.iter().filter(|p| all.contains(p)).cloned().collect()
        }
    };
    let load = || {
        load_protection(
            cfg.claims_reader.as_deref(),
            &cfg.state,
            &cfg.run_state,
            &cfg.repo,
        )
    };
    let mut protection = load();
    let records = replacements(&cfg.state)?;
    let merged = cfg
        .merged_branches
        .then(|| Merged::read(&cfg.repo, &cfg.gh_target()))
        .transpose()?;
    let scope = Scope {
        repo: &cfg.repo,
        gh_target: cfg.gh_target(),
        main,
        stale_days: cfg.stale_days,
        heads: &all,
        records: &records,
        site: &site.lane_cleanup,
        history: Default::default(),
    };
    // Read once to report; the delete door reads again for its ref right before the push.
    let open = lane_delete::open_pulls(&cfg.repo, Some(&scope.gh_target), None)
        .map_err(|e| e.to_string())?;
    let mut attempts = Attempts::load(&cfg.state);
    attempts.order(&mut heads);
    let (mut tally, mut made) = (Tally::default(), None);
    for (reference, sha) in &heads {
        let mut judged = scope.judge(reference, sha);
        // The protected and evidence names stay kept under the flag too.
        if let Some(merged) = merged.as_ref().filter(|_| {
            !lane_delete::is_lane_ref(reference)
                && !matches!(judged.class, Class::Protected | Class::Evidence)
        }) {
            judged = merged_work(&scope, merged, reference, sha);
        }
        let (label, class) = (judged.class.label(), judged.class);
        *tally.classes.entry(class.kind()).or_default() += 1;
        if class == Class::Stale {
            tally.stale += 1;
        }
        let line = |outcome: &str, why: &str| {
            println!("branch {reference} {sha} {label} {outcome} ({why})");
        };
        let why = match judged.verdict {
            Ok(why) => why,
            Err(why) => {
                line("kept", &why);
                continue;
            }
        };
        tally.eligible += 1;
        if protection
            .as_ref()
            .map_or(true, |p| p.loaded.elapsed() > FRESH)
        {
            protection = load();
        }
        let blocked = match &protection {
            Err(why) => Some(format!("protection unresolved: {why}")),
            Ok(p) if p.unbound_runs > 0 && class != Class::Merged => Some(format!(
                "{} active runs have no bound publish ref",
                p.unbound_runs
            )),
            Ok(p) => p.reason(&cfg.remote, reference).map(str::to_string),
        };
        let name = reference
            .strip_prefix(lane_delete::BRANCH_PREFIX)
            .unwrap_or(reference);
        let blocked = blocked.or_else(|| {
            let head = open.iter().any(|p| p.head == name);
            let base = open.iter().any(|p| p.base == name);
            let used = head.then_some("open-pr-head");
            used.or(base.then_some("open-pr-base")).map(String::from)
        });
        if let Some(why) = blocked {
            line("kept", &why);
            tally.protected += 1;
            continue;
        }
        if tally.attempted >= site.lane_cleanup.max_deletes {
            line(
                "kept",
                "over the per-run delete limit; a later run takes it",
            );
            tally.deferred += 1;
            continue;
        }
        tally.attempted += 1;
        if !cfg.apply {
            line("would-delete", &why);
            continue;
        }
        let file = restore_file(&cfg, &mut made)?;
        attempts.began(reference)?;
        let result = match token(&mut app) {
            Ok(auth) => {
                lane_delete::delete_as(&cfg.repo, auth.as_ref(), &cfg.remote, reference, sha, &file)
                    .map_err(|e| e.to_string())
            }
            Err(why) => Err(why),
        };
        match result {
            Ok(Outcome::Deleted) => {
                tally.deleted += 1;
                line(&format!("deleted restore={}", file.display()), &why);
                report.deleted(&file, reference, sha);
                attempts.gone(reference)?;
            }
            Ok(Outcome::Unjournaled(error)) => {
                line(&format!("deleted restore={}", file.display()), &why);
                report.deleted(&file, reference, sha);
                return Err(error);
            }
            Ok(Outcome::Absent) => {
                tally.absent += 1;
                line("absent", &why);
                attempts.gone(reference)?;
            }
            Ok(Outcome::Moved(now)) => {
                tally.moved += 1;
                line("kept", &format!("moved-to {now}"));
            }
            Err(error)
                if error.starts_with(lane_delete::OPEN_READ_INCOMPLETE)
                    || error.starts_with(JOURNAL_FAILED) =>
            {
                return Err(error);
            }
            Err(error) if error.starts_with("protected") => {
                tally.protected += 1;
                line("kept", &error);
            }
            Err(error) => {
                tally.refused += 1;
                line("refused", &error);
            }
        }
    }
    let classes: Vec<String> = tally
        .classes
        .iter()
        .map(|(class, count)| format!("{class}={count}"))
        .collect();
    println!("classes {}", classes.join(" "));
    println!(
        "reconcile heads={} eligible={} protected={} deleted={} absent={} moved={} refused={} stale_report_only={} deferred={} remaining={}",
        heads.len(),
        tally.eligible,
        tally.protected,
        tally.deleted,
        tally.absent,
        tally.moved,
        tally.refused,
        tally.stale,
        tally.deferred,
        all.len() - tally.deleted - tally.absent
    );
    Ok(if tally.refused > 0 { 3 } else { probe_status })
}
