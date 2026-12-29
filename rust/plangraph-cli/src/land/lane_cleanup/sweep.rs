//! Evaluate the configured branch sweep and apply the delete budget.
use super::*;
use crate::land::{
    lane_guard::load_protection,
    lane_order::Attempts,
    lane_remote::{land_app, refresh, remote_heads, require_sha1, token},
};
use crate::site::config::SiteConfig;
use pg_worker_core::{
    cleanup_policy::JOURNAL_FAILED,
    lane_delete::{self, Outcome},
    lockfile,
};
use std::time::Duration;

/// Protection data older than this is read again before the next delete.
const FRESH: Duration = Duration::from_secs(120);

/// Sweep exact lane refs or perform repository-wide scheduled maintenance.
pub(super) fn sweep(args: &[String], report: &mut Report) -> Result<i32, String> {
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
    if cfg.apply {
        record_settings(&home, scope.site);
    }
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

fn record_settings(home: &Path, settings: &crate::site::config::LaneCleanup) {
    use pg_worker_core::settings_receipt::{Reading, Receipt, CLEANUP_RECEIPT, SITE};
    let Some(host) = crate::settings_page::receipt_host(&std::env::vars().collect()) else {
        return;
    };
    let receipt = Receipt::new(
        SITE,
        &host,
        chrono::Utc::now().timestamp(),
        vec![
            Reading::new(["lane_cleanup", "max_deletes"], settings.max_deletes),
            Reading::new(
                ["lane_cleanup", "protected_branches"],
                settings.protected_branches.join(", "),
            ),
        ],
    );
    let path = home.join(CLEANUP_RECEIPT);
    let result = record_io::ensure_private_dir(path.parent().expect("receipt has a parent"))
        .and_then(|()| serde_json::to_vec(&receipt).map_err(io::Error::other))
        .and_then(|bytes| record_io::atomic_write_private(&path, &bytes));
    if let Err(error) = result {
        eprintln!(
            "lane cleanup: settings receipt could not be recorded ({})",
            error.kind()
        );
    }
}
