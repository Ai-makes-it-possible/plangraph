//! Retire merged local names after their worktrees are gone.
use crate::{
    cleanup_policy::Policy,
    disk_hygiene::{Guards, GIT_LIMIT},
    host_command, host_link,
    run::record_io::atomic_write_private,
    workspace_resolver::git_command,
};
use chrono::{DateTime, Utc};
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs, io,
    os::unix::fs::MetadataExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
const HEADS: &str = "refs/heads/";
const MAIN: &str = "refs/remotes/origin/main";
const LIST: &[&str] = &["for-each-ref", "--format=%(refname)", HEADS];
const FIELDS: &str = "--format=%(refname)%09%(objectname)%09%(committerdate:unix)%09%(if)%(symref)%(then)symbolic%(end)%(if)%(worktreepath)%(then)checked%(end)";

/// Refuse incomplete Git output, including warnings with a successful exit.
fn git(repo: &Path, args: &[&str]) -> io::Result<String> {
    let mut cmd = git_command(repo);
    let out = host_command::capture(cmd.arg("--no-replace-objects").args(args), GIT_LIMIT)?;
    if !out.status.success() || (args[0] != "update-ref" && !out.stderr.is_empty()) {
        let error = String::from_utf8_lossy(&out.stderr);
        let verb = args[0];
        let reason = error.trim();
        return Err(io::Error::other(format!("git {verb}: {reason}")));
    }
    String::from_utf8(out.stdout).map_err(io::Error::other)
}

/// Fall back to the commit date when there is no reflog entry.
fn last_change(log: &Path, sha: &str, committed: &str) -> Option<i64> {
    let data = match log.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Ok(meta) if meta.is_file() => fs::read(log).ok()?,
        _ => return None,
    };
    if data.is_empty() {
        return committed.parse().ok();
    }
    let row = data.strip_suffix(b"\n")?.rsplit(|&b| b == b'\n').next()?;
    let header = std::str::from_utf8(row.split(|&b| b == b'\t').next()?).ok()?;
    let (_, rest) = header.split_once(' ')?;
    let (tip, identity) = rest.split_once(' ')?;
    let (_, date) = identity.rsplit_once("> ")?;
    let (seconds, zone) = date.split_once(' ')?;
    (tip == sha && zone.len() == 5).then_some(seconds.parse().ok())?
}
/// Read branch pins and the branches of every registered worktree in one snapshot.
fn protected(repo: &Path, state: &Path) -> io::Result<BTreeSet<String>> {
    let path = state.join("local-branch-pins.txt");
    let pins = match path.symlink_metadata() {
        Ok(_) => fs::read_to_string(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let listing = git(repo, &["worktree", "list", "--porcelain"])?;
    let trees = pg_reap::parse_porcelain(&listing).map_err(io::Error::other)?;
    Ok(pins
        .lines()
        .map(str::trim)
        .map(str::to_owned)
        .chain(trees.into_iter().filter_map(|tree| tree.branch))
        .collect())
}
/// Remove one exact local tip without following symbolic refs.
fn delete(repo: &Path, name: &str, sha: &str) -> io::Result<()> {
    git(repo, &["update-ref", "--no-deref", "-d", name, sha]).map(drop)
}

/// Save one complete, dated restore list before touching any ref.
fn remove(repo: &Path, state: &Path, now: DateTime<Utc>, removed: &mut usize) -> io::Result<()> {
    let _lock = crate::worktree::mutation_lock(repo).map_err(io::Error::other)?;
    let common = git(repo, &["rev-parse", "--git-common-dir"])?;
    let common = repo.join(common.strip_suffix('\n').unwrap_or(&common));
    if common.join("reftable").try_exists()? {
        return Err(io::Error::other("reftable reflogs are unsupported"));
    }
    let main = git(repo, &["rev-parse", "--verify", MAIN])?;
    let refs = ["for-each-ref", "--merged", main.trim(), FIELDS, HEADS];
    let refs = git(repo, &refs)?;
    let cutoff = now.timestamp() - 3 * 86_400;
    let old = |name: &str, sha: &str, committed: &str| {
        last_change(&common.join("logs").join(name), sha, committed).is_some_and(|at| at < cutoff)
    };
    let pinned = protected(repo, state)?;
    let mut candidates = Vec::new();
    let mut restore = String::new();
    for row in refs.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let [name, sha, committed, ""] = fields.as_slice() else {
            continue;
        };
        let Some(short) = name.strip_prefix(HEADS) else {
            continue;
        };
        if matches!(short, "main" | "alpha" | "beta")
            || Guards::protected_name(Path::new(short))
            || pinned.contains(*name)
            || pinned.contains(short)
            || !old(name, sha, committed)
        {
            continue;
        }
        writeln!(restore, "{name}\t{sha}").unwrap();
        candidates.push((*name, short, *sha, *committed));
    }
    if candidates.is_empty() {
        return Ok(());
    }
    let date = now.format("%Y%m%dT%H%M%SZ");
    let nonce: u64 = rand::random();
    let path = state.join(format!("local-branches-{date}-{nonce:016x}.tsv"));
    atomic_write_private(&path, restore.as_bytes())?;
    fs::File::open(state)?.sync_all()?;
    let pinned = protected(repo, state)?;
    if git(repo, &["rev-parse", "--verify", MAIN])? != main {
        return Err(io::Error::other("origin/main moved during sweep"));
    }
    for (name, short, sha, committed) in candidates {
        if pinned.contains(name) || pinned.contains(short) || !old(name, sha, committed) {
            continue;
        }
        match delete(repo, name, sha) {
            Ok(()) => *removed += 1,
            Err(error) => eprintln!("local-branch-sweep kept {name}: {error}"),
        }
    }
    Ok(())
}

/// Run the scheduled pass and send branch pressure through the cleaner's outbox.
pub fn run(options: &super::Options<'_>) -> io::Result<()> {
    let repo = options.repo.canonicalize()?;
    let state = options.state;
    let count = || git(&repo, LIST).map(|refs| refs.lines().count());
    let total = count()?;
    let now = Utc::now();
    let mut removed = 0;
    let result = (|| {
        let pinned = Guards::load(options.pins, state)?.pin_protects(&repo);
        if pinned || Policy::load()?.protects_repo(&repo)? {
            return Ok(());
        }
        remove(&repo, state, now, &mut removed)
    })();
    let stay = count()?;
    println!("local-branch-sweep total={total} removed={removed} stay={stay}");
    if stay >= 4_500 {
        let started = SystemTime::from(now)
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        let host = host_link::disk_hygiene_alert_host()?;
        let event = serde_json::json!({
            "rule": host_link::LOCAL_BRANCH_PRESSURE, "device": repo.metadata()?.dev(),
            "item_key": "plangraph:MERGED-WORKTREE-BRANCH-SWEEP", "stay": stay,
        });
        host_link::enqueue_disk_hygiene(state, started, &host, event)?;
    }
    result
}
#[cfg(test)]
#[test]
/// A ref updated after planning retains its new tip.
fn moved_ref_survives_compare_and_delete() {
    let (tmp, old) = crate::testutil::repo();
    let repo = tmp.path();
    crate::testutil::write(repo, "new", "updated");
    let new = crate::testutil::commit_all(repo, "update");
    git(repo, &["update-ref", "refs/heads/topic", &new]).unwrap();
    assert!(delete(repo, "refs/heads/topic", &old).is_err());
    let tip = git(repo, &["rev-parse", "refs/heads/topic"]).unwrap();
    assert_eq!(tip.trim(), new);
}
