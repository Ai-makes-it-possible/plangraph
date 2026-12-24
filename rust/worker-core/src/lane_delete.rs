//! The one door that deletes a remote branch: pinned object, synced restore row, the checks of
//! [`authorize`], exact-SHA lease, and a push that runs the installed pre-push hook (never
//! `hooksPath=/dev/null`). The hook asks `plangraph lane-cleanup delete-gate`, which runs the
//! same checks as a second door.
use crate::{
    host_command, merged_sweep,
    remote_auth::{git_command, RemoteAuth},
};
use pg_reap::Worktree;
#[path = "lane_delete_pulls.rs"]
mod pulls;
pub use pulls::{open_pr_use, open_pulls, OpenPull, OPEN_READ_INCOMPLETE};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::Duration,
};

pub const LANE_PREFIX: &str = "refs/heads/lane/";
pub const BRANCH_PREFIX: &str = "refs/heads/";
pub const RECORD_ENV: &str = "PLANGRAPH_LANE_DELETE_RECORD";
const SITE_CONFIG_ENV: &str = "PLANGRAPH_SITE_CONFIG";
/// Where a pinned object stays reachable for a restore push after its branch is gone.
pub const PIN_PREFIX: &str = "refs/plangraph/restore/";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Deleted,
    /// The remote deleted the ref and the cleanup journal could not record it.
    Unjournaled(String),
    /// The remote has no such ref any more: nothing to do, nothing to retry.
    Absent,
    /// The remote ref points at another SHA: kept, the next run re-evaluates it.
    Moved(String),
}

/// A path component that marks a ref of a running mechanism.
fn reserved(name: &str) -> bool {
    name.split('/')
        .any(|c| c == "plangraph-md-sync" || c.starts_with("live-"))
}

pub fn is_lane_ref(reference: &str) -> bool {
    reference
        .strip_prefix(LANE_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && !reserved(rest))
}

/// A branch whose life ends with its merged pull request: never a lane (that has its own rules),
/// a line of development or a name the merge queue, pages or cleanup reserve.
pub fn is_work_branch(reference: &str) -> bool {
    reference.strip_prefix(BRANCH_PREFIX).is_some_and(|name| {
        !matches!(
            name,
            "" | "main" | "master" | "alpha" | "beta" | "gh-pages" | "HEAD"
        ) && !name.starts_with("lane/")
            && !name
                .split('/')
                .any(|part| matches!(part, "release" | "releases" | "gh-readonly-queue"))
            && !crate::disk_hygiene::Guards::protected_name(Path::new(name))
    })
}

/// Branch names no cleanup ever deletes, whatever a record or a pull request says.
pub fn never_deleted(name: &str) -> bool {
    matches!(name, "main" | "alpha" | "beta")
        || name.starts_with("gh-readonly-queue/")
        || reserved(name)
}

/// Evidence branches are kept: nothing in Git shows when their evidence is no longer needed.
pub fn is_evidence(name: &str) -> bool {
    name.starts_with("ci-evidence/") || name.starts_with("land-proof/")
}

/// A full branch ref the delete door may act on.
pub fn is_deletable_branch(reference: &str) -> bool {
    reference
        .strip_prefix(BRANCH_PREFIX)
        .is_some_and(|name| !name.is_empty() && !never_deleted(name) && !is_evidence(name))
}

pub fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The remote that carries the land App identity; `origin` when unset.
pub fn remote_name() -> String {
    std::env::var("PG_LANE_DELETE_REMOTE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "origin".into())
}

pub fn run_git(repo: &Path, args: &[&str], secs: u64) -> io::Result<std::process::Output> {
    run_git_as(repo, None, args, secs)
}

/// [`run_git`] for a command that talks to the delete remote under `auth`.
pub fn run_git_as(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    args: &[&str],
    secs: u64,
) -> io::Result<std::process::Output> {
    host_command::capture(
        git_command(repo, auth).args(args),
        Duration::from_secs(secs),
    )
}

/// The SHA of one remote ref, `None` when the remote does not have it.
pub fn remote_sha(repo: &Path, remote: &str, reference: &str) -> io::Result<Option<String>> {
    remote_sha_as(repo, None, remote, reference)
}

/// [`remote_sha`] under `auth`.
pub fn remote_sha_as(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    remote: &str,
    reference: &str,
) -> io::Result<Option<String>> {
    let out = run_git_as(repo, auth, &["ls-remote", remote, reference], 120)?;
    if !out.status.success() {
        return Err(io::Error::other("ls-remote failed"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.lines().find_map(|line| {
        let (sha, name) = line.split_once('\t')?;
        (name == reference).then(|| sha.to_string())
    }))
}

fn pin(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    remote: &str,
    reference: &str,
    sha: &str,
) -> io::Result<()> {
    let pin = format!("{PIN_PREFIX}{sha}");
    let commit = format!("{sha}^{{commit}}");
    if run_git(repo, &["cat-file", "-e", &commit], 30)?
        .status
        .success()
    {
        run_git(repo, &["update-ref", &pin, sha], 30)?;
    } else {
        run_git_as(
            repo,
            auth,
            &[
                "fetch",
                "--no-recurse-submodules",
                "--no-tags",
                "--quiet",
                remote,
                &format!("+{reference}:{pin}"),
            ],
            600,
        )?;
    }
    let got = run_git(
        repo,
        &["rev-parse", "--verify", "-q", &format!("{pin}^{{commit}}")],
        30,
    )?;
    if String::from_utf8_lossy(&got.stdout).trim() != sha {
        let _ = run_git(repo, &["update-ref", "-d", &pin], 30);
        return Err(io::Error::other(
            "cannot pin the exact commit before deletion",
        ));
    }
    Ok(())
}

/// Append and sync one restore row (the same tsv the worktree sweep writes).
fn record(repo: &Path, file: &Path, reference: &str, sha: &str) -> io::Result<()> {
    let tree = Worktree {
        path: "-".into(),
        branch: Some(reference.into()),
        head: sha.into(),
        ..Worktree::default()
    };
    let mut handle = fs::OpenOptions::new().append(true).open(file)?;
    handle.write_all(merged_sweep::restore_row(repo, &tree, None).as_bytes())?;
    handle.sync_all()
}

/// The delete checks, run by the door before its push and again by the pre-push hook: a
/// deletable branch, the remote marked as the App's, a restore row with this ref and SHA, and the
/// commit pinned.
pub fn authorize(
    repo: &Path,
    remote: &str,
    reference: &str,
    sha: &str,
    record_file: &Path,
) -> Result<(), &'static str> {
    if !is_deletable_branch(reference) {
        return Err("not a deletable branch");
    }
    if !valid_sha(sha) || sha.bytes().all(|b| b == b'0') {
        return Err("no exact commit named");
    }
    let read = |args: &[&str]| -> Option<String> {
        let out = run_git(repo, args, 30).ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let mark = format!("remote.{remote}.plangraph-lane-delete");
    if read(&["config", "--get", &mark]).as_deref() != Some("app") {
        return Err("the remote is not marked plangraph-lane-delete=app");
    }
    let rows = fs::read_to_string(record_file).map_err(|_| "restore record unreadable")?;
    let recorded = rows.lines().any(|row| {
        let fields: Vec<&str> = row.split('\t').collect();
        fields.len() == 5 && fields[2] == reference && fields[3] == sha
    });
    if !recorded {
        return Err("the restore record does not hold this ref and SHA");
    }
    let pin = format!("{PIN_PREFIX}{sha}^{{commit}}");
    let pinned = read(&["--no-replace-objects", "rev-parse", "--verify", "-q", &pin]);
    if pinned.as_deref() != Some(sha) {
        return Err("the commit is not pinned for a restore");
    }
    Ok(())
}

/// Delete `reference` with the remote's own credentials; see [`delete_as`].
pub fn delete(
    repo: &Path,
    remote: &str,
    reference: &str,
    sha: &str,
    record_file: &Path,
) -> io::Result<Outcome> {
    delete_as(repo, None, remote, reference, sha, record_file)
}

/// The hook calls `plangraph` by name: put the one installed beside this binary first, so a
/// unit with a short PATH finds the version that shipped with the door.
fn gate_path() -> Option<std::ffi::OsString> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let gate = format!("plangraph{}", std::env::consts::EXE_SUFFIX);
    if !dir.join(gate).is_file() {
        return None;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::join_paths(
        [dir.to_path_buf()]
            .into_iter()
            .chain(std::env::split_paths(&path)),
    )
    .ok()
}

/// Delete `reference` on `remote` only while it still points at `sha` and no open pull request
/// uses it as head or base (read right before the push). `record_file` is the restore tsv
/// (header already written); the row is synced before the push.
pub fn delete_as(
    repo: &Path,
    auth: Option<&RemoteAuth>,
    remote: &str,
    reference: &str,
    sha: &str,
    record_file: &Path,
) -> io::Result<Outcome> {
    if !is_deletable_branch(reference) || !valid_sha(sha) {
        return Err(io::Error::other("not a deletable branch ref or exact SHA"));
    }
    let policy = crate::cleanup_policy::Policy::load()?;
    policy.check(Path::new(reference), Some(repo))?;
    if !run_git(repo, &["check-ref-format", reference], 30)?
        .status
        .success()
    {
        return Err(io::Error::other("invalid ref name"));
    }
    match remote_sha_as(repo, auth, remote, reference)? {
        None => return Ok(Outcome::Absent),
        Some(current) if current != sha => return Ok(Outcome::Moved(current)),
        Some(_) => {}
    }
    // Every caller: fetch URLs, push URLs and the PR reads name one verified repository.
    let destination = crate::lane_repo::destination(repo, remote).map_err(io::Error::other)?;
    if policy.protects_remote(&destination) {
        return Err(crate::cleanup_policy::protected());
    }
    let target = destination.gh_target();
    if let Some(why) = open_pr_use(repo, Some(&target), reference)? {
        return Err(io::Error::other(format!("protected: {why}")));
    }
    pin(repo, auth, remote, reference, sha)?;
    record(repo, record_file, reference, sha)?;
    let record_file = record_file.canonicalize()?;
    // The hook may be missing or old in this checkout: the checks hold without it.
    authorize(repo, remote, reference, sha, &record_file)
        .map_err(|why| io::Error::other(format!("delete refused: {why}")))?;
    let lease = format!("--force-with-lease={reference}:{sha}");
    let (mut refused, mut confirmed) = (None, false);
    let rule = if is_lane_ref(reference) {
        "remote-lane-ref"
    } else {
        "remote-branch-ref"
    };
    let removal =
        crate::cleanup_policy::remove(Path::new(reference), Some(repo), None, rule, || {
            if crate::cleanup_policy::Policy::load()?.protects_remote(&destination) {
                return Err(crate::cleanup_policy::protected());
            }
            let mut push = git_command(repo, auth);
            push.env(RECORD_ENV, &record_file).args([
                "push",
                "--recurse-submodules=no",
                "--quiet",
                &lease,
                remote,
                &format!(":{reference}"),
            ]);
            if let Some(path) = gate_path() {
                push.env("PATH", path);
            }
            // The hook runs in the checkout: a relative site config must still name one file.
            if let Some(site) = std::env::var_os(SITE_CONFIG_ENV).filter(|v| !v.is_empty()) {
                push.env(SITE_CONFIG_ENV, std::path::absolute(site)?);
            }
            let out = host_command::capture(&mut push, Duration::from_secs(120))?;
            if out.status.success() {
                confirmed = true;
                return Ok(());
            }
            let text = String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace('\n', " ");
            refused = Some(auth.map_or(text.clone(), |auth| auth.redact(&text)));
            Err(io::Error::other("Git refused lane deletion"))
        });
    let error = match removal {
        Ok(()) => return Ok(Outcome::Deleted),
        Err(error) if confirmed => return Ok(Outcome::Unjournaled(error.to_string())),
        Err(error) => error,
    };
    // A journal line that could not be written is no refusal of the remote.
    let journal = error
        .to_string()
        .starts_with(crate::cleanup_policy::JOURNAL_FAILED);
    let Some(refused) = refused.filter(|_| !journal) else {
        return Err(error);
    };
    match remote_sha_as(repo, auth, remote, reference)? {
        None => Ok(Outcome::Absent),
        Some(current) if current != sha => Ok(Outcome::Moved(current)),
        Some(_) => Err(io::Error::other(format!("delete refused: {}", refused))),
    }
}

/// Sweep callers: a moved remote ref is a refusal there, an absent one is done.
pub fn delete_or_err(
    repo: &Path,
    reference: &str,
    sha: &str,
    record_file: &Path,
) -> io::Result<()> {
    let remote = remote_name();
    // The sweeps judge containment by origin/main: the push destination must be that repository.
    if remote != "origin" {
        let same = crate::lane_repo::destination(repo, "origin").map_err(io::Error::other)?
            == crate::lane_repo::destination(repo, &remote).map_err(io::Error::other)?;
        if !same {
            return Err(io::Error::other(
                "delete remote is not the repository of origin/main",
            ));
        }
    }
    match delete(repo, &remote, reference, sha, record_file)? {
        Outcome::Moved(_) => Err(io::Error::other("remote branch moved: lease refused")),
        Outcome::Unjournaled(error) => Err(io::Error::other(error)),
        Outcome::Deleted | Outcome::Absent => Ok(()),
    }
}
