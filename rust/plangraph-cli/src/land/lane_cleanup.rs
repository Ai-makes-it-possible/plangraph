//! `plangraph lane-cleanup`: judge every remote branch and delete the provably finished ones.
//!
//! The classes are in `lane_scope` and `lane_proof`. Dry run is the default. Any unresolved
//! protection (claims, open PRs as head or base, checkout, hold, repository binding) keeps the head.
use super::app_token::AppAuth;
use super::lane_guard::load_protection;
use super::lane_proof::{out, record_replacement, replacements, Class};
use super::lane_scope::Scope;
use super::{lane_gate, lane_probe};
use crate::site::config::SiteConfig;
use pg_worker_core::{
    lane_delete::{self, run_git_as, Outcome},
    lane_repo, lockfile,
    remote_auth::RemoteAuth,
    run::record_io,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const USAGE: &str = "usage:\n  plangraph lane-cleanup delete-gate REMOTE REF SHA\n  plangraph lane-cleanup --repo DIR --state DIR --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME] [--claims-reader CMD] [--run-state DIR] [--refs REF:SHA,... | --close-probes] [--stale-days N] [--apply]\n  plangraph lane-cleanup record-replacement --repo DIR --state DIR --batch-key KEY --old REF:SHA --new REF:SHA --gh-repo OWNER/NAME [--gh-host HOST] [--remote NAME]\n  plangraph lane-cleanup record-probe --state DIR --gh-repo OWNER/NAME --pr N --head SHA --run-id ID\n  plangraph lane-cleanup close-probes --state DIR --gh-repo OWNER/NAME [--apply]\nHOST defaults to github.com; `local` names a local-path remote (offline fixtures only).\n--apply on a hosted remote needs the land App: PLANGRAPH_LAND_APP_ID and its key file.\nexit: 0 done or kept, 3 a delete was refused (retry), 2 usage or evidence error";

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
        Some(first) if first.starts_with("--") => sweep(args),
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

fn home_dir() -> PathBuf {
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

/// Fetch every branch, so that each head of this run is judged against objects held here.
pub(super) fn refresh(repo: &Path, auth: Option<&RemoteAuth>, remote: &str) -> Result<(), String> {
    let heads = format!("+refs/heads/*:refs/remotes/{remote}/*");
    let args = ["fetch", "--prune", "--no-tags", "--quiet", remote, &heads];
    let o = run_git_as(repo, auth, &args, 900).map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err("fetch of fresh main and branch heads failed".into());
    }
    Ok(())
}

fn remote_heads(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    remote: &str,
) -> Result<Vec<(String, String)>, String> {
    let o = run_git_as(repo, auth, &["ls-remote", remote, "refs/heads/*"], 300)
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err("reading the remote branches failed".into());
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(sha, name)| (name.to_string(), sha.to_string()))
        .collect())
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

/// The land App of a real run against a hosted remote, proven by a first token.
fn land_app(cfg: &Cfg, home: &Path, site: &SiteConfig) -> Result<AppAuth, String> {
    let id = std::env::var("PLANGRAPH_LAND_APP_ID").ok();
    let mut app = AppAuth::load(home, id.as_deref(), &site.land_app, &cfg.gh_repo)?;
    lane_repo::token_capable(&cfg.repo, &cfg.remote)?;
    app.token()?;
    Ok(app)
}

fn token(app: &mut Option<AppAuth>) -> Result<Option<RemoteAuth>, String> {
    app.as_mut().map(AppAuth::token).transpose()
}

/// Sweep exact lane refs or perform repository-wide scheduled maintenance.
fn sweep(args: &[String]) -> Result<i32, String> {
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
        .then(|| land_app(&cfg, &home, &site))
        .transpose()?;
    let probe_status = if probes {
        match lane_probe::close_in(&cfg.state, &cfg.gh_repo, &cfg.gh_target(), cfg.apply) {
            Ok(status) => status,
            Err(error) => {
                eprintln!("lane-cleanup: probe reconciliation failed: {error}");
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
    let heads: Vec<(String, String)> = match &cfg.refs {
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
    let open = lane_delete::open_pulls(&cfg.repo, Some(&scope.gh_target), None);
    let (mut tally, mut made) = (Tally::default(), None);
    for (reference, sha) in &heads {
        let judged = scope.judge(reference, sha);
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
        let blocked = blocked.or_else(|| match &open {
            Err(error) => Some(format!("open PR evidence unavailable: {error}")),
            Ok(pulls) if pulls.iter().any(|p| p.head == name) => Some("open-pr-head".into()),
            Ok(pulls) if pulls.iter().any(|p| p.base == name) => Some("open-pr-base".into()),
            Ok(_) => None,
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
            }
            Ok(Outcome::Absent) => {
                tally.absent += 1;
                line("absent", &why);
            }
            Ok(Outcome::Moved(now)) => {
                tally.moved += 1;
                line("kept", &format!("moved-to {now}"));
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
