//! The one door that deletes a remote branch: pinned object, synced restore row, exact-SHA
//! lease, and a push that runs the installed pre-push hook (never `hooksPath=/dev/null`).
//! The hook asks `plangraph lane-cleanup delete-gate`, which accepts only the remote marked
//! `plangraph-lane-delete=app` and a record in `PLANGRAPH_LANE_DELETE_RECORD` with this ref and SHA.
use crate::{
    host_command, merged_sweep,
    remote_auth::{git_command, RemoteAuth},
};
use pg_reap::Worktree;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::Command,
    time::Duration,
};

pub const LANE_PREFIX: &str = "refs/heads/lane/";
pub const BRANCH_PREFIX: &str = "refs/heads/";
pub const RECORD_ENV: &str = "PLANGRAPH_LANE_DELETE_RECORD";
/// Where a pinned object stays reachable for a restore push after its branch is gone.
pub const PIN_PREFIX: &str = "refs/plangraph/restore/";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Deleted,
    /// The remote has no such ref any more: nothing to do, nothing to retry.
    Absent,
    /// The remote ref points at another SHA: kept, the next run re-evaluates it.
    Moved(String),
}

pub fn is_lane_ref(reference: &str) -> bool {
    reference.strip_prefix(LANE_PREFIX).is_some_and(|rest| {
        !rest.is_empty()
            && !rest
                .split('/')
                .any(|c| c == "plangraph-md-sync" || c.starts_with("live-"))
    })
}

/// Branch names no cleanup ever deletes, whatever a record or a pull request says.
pub fn never_deleted(name: &str) -> bool {
    matches!(name, "main" | "alpha" | "beta")
        || name.starts_with("gh-readonly-queue/")
        || name
            .split('/')
            .any(|c| c == "plangraph-md-sync" || c.starts_with("live-"))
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

/// One open pull request as the sweeps read it.
#[derive(serde::Deserialize)]
pub struct OpenPull {
    #[serde(rename = "headRefName")]
    pub head: String,
    #[serde(rename = "baseRefName")]
    pub base: String,
    #[serde(rename = "headRefOid")]
    pub sha: String,
}

/// Open pull requests of `gh_target` (`[HOST/]OWNER/NAME`, the checkout's repository when `None`),
/// optionally only those with `--head`/`--base` equal to a name. A truncated or unreadable
/// answer is an error: unresolved evidence never authorizes a delete.
pub fn open_pulls(
    repo: &Path,
    gh_target: Option<&str>,
    filter: Option<(&str, &str)>,
) -> io::Result<Vec<OpenPull>> {
    let mut command = Command::new("gh");
    command
        .current_dir(repo)
        .args(["pr", "list", "--state", "open", "--limit", "1000"]);
    if let Some(target) = gh_target {
        command.args(["--repo", target]);
    }
    if let Some((flag, name)) = filter {
        command.args([flag, name]);
    }
    command.args(["--json", "number,headRefName,baseRefName,headRefOid"]);
    let text = host_command::output(&mut command, Duration::from_secs(120))?;
    let rows: Vec<OpenPull> = serde_json::from_slice(&text).map_err(io::Error::other)?;
    if rows.len() >= 1000 {
        return Err(io::Error::other("open PR inventory truncated"));
    }
    Ok(rows)
}

/// The open pull request that uses `reference` as head or as base, if any (fresh, per ref).
pub fn open_pr_use(
    repo: &Path,
    gh_target: Option<&str>,
    reference: &str,
) -> io::Result<Option<&'static str>> {
    let short = reference.strip_prefix("refs/heads/").unwrap_or(reference);
    for (flag, why) in [("--head", "open-pr-head"), ("--base", "open-pr-base")] {
        if !open_pulls(repo, gh_target, Some((flag, short)))?.is_empty() {
            return Ok(Some(why));
        }
    }
    Ok(None)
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
    let lease = format!("--force-with-lease={reference}:{sha}");
    let mut refused = None;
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
                "--quiet",
                &lease,
                remote,
                &format!(":{reference}"),
            ]);
            if let Some(path) = gate_path() {
                push.env("PATH", path);
            }
            let out = host_command::capture(&mut push, Duration::from_secs(120))?;
            if out.status.success() {
                return Ok(());
            }
            let text = String::from_utf8_lossy(&out.stderr)
                .trim()
                .replace('\n', " ");
            refused = Some(auth.map_or(text.clone(), |auth| auth.redact(&text)));
            Err(io::Error::other("Git refused lane deletion"))
        });
    if removal.is_ok() {
        return Ok(Outcome::Deleted);
    }
    let Some(refused) = refused else {
        return removal.map(|()| Outcome::Deleted);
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
        Outcome::Deleted | Outcome::Absent => Ok(()),
    }
}
