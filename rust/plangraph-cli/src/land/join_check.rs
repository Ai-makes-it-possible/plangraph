//! Replay a linear batch onto the train head and check the joined tree in a private checkout.
use super::cut_gate::resolve;
use super::git;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const CMD: &str = "join-check";

mod entry_set;
pub(super) use entry_set::EntrySet;

pub(super) const JOINED_DEADLINE: Duration = Duration::from_secs(600);

/// Dispatch an exact joined tree to the strongest available registered build host.
pub(super) fn dispatch(
    home: &Path,
    repo_id: &str,
    source: &str,
    base: &str,
    head: &str,
    budget: Duration,
    recurring: &BTreeSet<String>,
) -> Result<(), String> {
    if budget.is_zero() {
        return Err("joined check deadline exhausted".into());
    }
    let bytes = serde_json::to_vec(recurring).map_err(|error| error.to_string())?;
    // Registry transports share a restrictive argv alphabet, including on WSL.
    let tests: String = bytes.iter().map(|value| format!("{value:02x}")).collect();
    let mut cmd = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    cmd.args(["fast-checks", "--dispatch", "--registry"])
        .arg(home.join(".config/plangraph/hosts.json"))
        .args([
            "--repo",
            repo_id.rsplit('/').next().unwrap_or(repo_id),
            "--",
            "plangraph",
            "land-train",
            "joined-tree",
            "--repo",
            ".",
            "--source",
            source,
            "--base",
            base,
            "--head",
            head,
            "--tests",
            &tests,
        ]);
    let output = pg_worker_core::host_command::capture(&mut cmd, budget)
        .map_err(|error| error.to_string())?;
    check_output(output)
}

/// Preserve diagnostics from both output streams for attribution in the calling train or intake.
pub(super) fn check_output(output: Output) -> Result<(), String> {
    if output.status.success() {
        return Ok(());
    }
    let state = if output.status.code() == Some(pg_worker_core::fast_check_stamp::PENDING_EXIT) {
        "PENDING: "
    } else {
        ""
    };
    Err(crate::ci_watch::logs::scrub(&format!(
        "{state}{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )))
}

/// Verify an exact candidate tree before opening its CI pull request.
pub(super) fn train_candidate(
    home: &Path,
    repo: &Path,
    repo_id: &str,
    manifest: &super::train::Manifest,
) -> Result<(), String> {
    let source = format!("refs/heads/land/train-{}", manifest.build);
    let recurring = crate::ci_watch::train_regressions(home, repo_id)?;
    dispatch(
        home,
        repo_id,
        &source,
        &manifest.base,
        &manifest.train_sha,
        JOINED_DEADLINE,
        &recurring,
    )
    .map_err(|failure| {
        if failure.starts_with("PENDING:") {
            return format!(
                "PENDING: joined pre-CI proof for {}\n{failure}",
                manifest.train_sha
            );
        }
        let parts = manifest
            .parts
            .iter()
            .map(|part| format!("#{} at {}", part.pr, part.head))
            .collect::<Vec<_>>()
            .join(", ");
        let origins: Vec<_> = manifest
            .parts
            .iter()
            .filter(|part| {
                let base = part.own_base.as_deref().unwrap_or(&manifest.base);
                super::build::part_paths(repo, base, &part.head, part.parent.as_ref()).is_ok_and(
                    |paths| {
                        paths
                            .iter()
                            .any(|path| failure.contains(String::from_utf8_lossy(path).as_ref()))
                    },
                )
            })
            .collect();
        let attribution = match origins.as_slice() {
            [part] => format!("part #{} at {}", part.pr, part.head),
            _ => format!("including parts {parts}"),
        };
        format!(
            "joined pre-CI check failed on {} ({attribution}):\n{failure}",
            manifest.train_sha
        )
    })
}

/// Fetch the advertised candidate and run the fixed and affected checks in private scratch space.
pub(super) fn tree_cli(
    flags: &BTreeMap<String, String>,
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let need = |key| {
        flags
            .get(key)
            .ok_or_else(|| format!("joined-tree: missing --{key}"))
    };
    let repo = Path::new(need("repo")?);
    let source = need("source")?;
    let base = need("base")?;
    let head = need("head")?;
    if !super::chain::full_sha(base)
        || !super::chain::full_sha(head)
        || !(source == "refs/heads/alpha" || source.starts_with("refs/heads/land/train-"))
        || git::out(repo, &["check-ref-format", source]).is_err()
    {
        return Err("joined-tree: expected exact commits and an alpha or train source".into());
    }
    let encoded = need("tests")?;
    if encoded.len() > 100_000
        || encoded.len() % 2 != 0
        || !encoded.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("joined-tree: invalid test inventory encoding".into());
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    let recurring: BTreeSet<String> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if !recurring
        .iter()
        .all(|test| crate::ci_watch::train_reds::replayable(test))
    {
        return Err("joined-tree: invalid replay selector".into());
    }
    let start = Instant::now();
    git::out(
        repo,
        &[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "origin",
            source,
        ],
    )?;
    let candidate = git::Checkout::new(repo, head)?;
    let budget = JOINED_DEADLINE.saturating_sub(start.elapsed());
    if budget.is_zero() {
        return Err("joined check deadline exhausted".into());
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    cmd.current_dir(candidate.path()).args([
        "fast-checks",
        "--owned-worktree",
        "--joined-windows",
        "--base",
        base,
    ]);
    let output = pg_worker_core::host_command::capture(&mut cmd, budget)
        .map_err(|error| error.to_string())?;
    check_output(output)?;
    super::join_regressions::run(
        candidate.path(),
        recurring,
        python,
        JOINED_DEADLINE.saturating_sub(start.elapsed()),
    )?;
    Ok(vec![format!("joined check passed for {head}")])
}

#[path = "join_entry.rs"]
mod entry;
use entry::RustEntrySet;
/// Verification hook for a joined scratch checkout.
pub(super) trait Checks {
    /// Runs checks in `checkout` over the range `base..head` (train head to joined head).
    fn run(&self, checkout: &Path, base: &str, head: &str) -> Result<(), String>;
}

struct BatchRange {
    base: String,
    head: String,
    commits: Vec<String>,
}

impl BatchRange {
    /// Resolve and validate the declared batch history before preparing a scratch checkout.
    fn resolve(repo: &Path, base: &str, head: &str) -> Result<Self, String> {
        let base = resolve(CMD, repo, base)?;
        let head = resolve(CMD, repo, head)?;
        if !git::is_ancestor(repo, &base, &head)? {
            return Err(format!(
                "join refused: batch base {base} is not an ancestor of batch head {head}"
            ));
        }
        let range = format!("{base}..{head}");
        let commits = git::commits(repo, &range)?;
        if commits.is_empty() {
            return Err(format!("join refused: no commits in {range}"));
        }
        let merges = git::out(repo, &["rev-list", "--merges", "--reverse", &range])?;
        if let Some(sha) = merges.lines().next() {
            return Err(format!(
                "join refused: {sha} is a merge commit; cherry-pick needs a linear batch"
            ));
        }
        Ok(Self {
            base,
            head,
            commits,
        })
    }
}

/// Replay a validated batch in a private scratch checkout and check the joined tree.
fn replay(
    repo: &Path,
    train_head: &str,
    batch: &BatchRange,
    checks: &dyn Checks,
) -> Result<String, String> {
    let checkout = git::Checkout::new(repo, train_head)?;
    for sha in &batch.commits {
        let out = git::run(checkout.path(), None, &["cherry-pick", sha])?;
        if !out.status.success() {
            if is_empty_cherry_pick(checkout.path())? {
                let skip = git::run(checkout.path(), None, &["cherry-pick", "--skip"])?;
                if !skip.status.success() {
                    return Err(cherry_pick_failure(checkout.path(), sha, &skip.stderr));
                }
                continue;
            }
            return Err(cherry_pick_failure(checkout.path(), sha, &out.stderr));
        }
    }
    let joined_head = git::out(checkout.path(), &["rev-parse", "HEAD"])?;
    checks
        .run(checkout.path(), train_head, &joined_head)
        .map_err(|output| {
            format!(
                "join refused: checks failed for batch {}..{} on train {train_head}:\n{output}",
                batch.base, batch.head
            )
        })?;
    Ok(joined_head)
}

/// Resolve fixture inputs and exercise the same replay as the CLI.
#[cfg(test)]
pub(super) fn join(
    repo: &Path,
    train_head: &str,
    batch_base: &str,
    batch_head: &str,
    checks: &dyn Checks,
) -> Result<String, String> {
    let train_head = resolve(CMD, repo, train_head)?;
    let batch = BatchRange::resolve(repo, batch_base, batch_head)?;
    replay(repo, &train_head, &batch, checks)
}

/// Returns true when a failed cherry-pick stopped only because the commit changed nothing against HEAD
/// (its patch is already on the train head, or it was initially empty), so `--skip` can drop it.
fn is_empty_cherry_pick(checkout: &Path) -> Result<bool, String> {
    let has_pick = git::run(
        checkout,
        None,
        &["rev-parse", "--verify", "--quiet", "CHERRY_PICK_HEAD"],
    )?
    .status
    .success();
    if !has_pick {
        return Ok(false);
    }
    Ok(git::out(checkout, &["status", "--porcelain", "--untracked-files=no"])?.is_empty())
}

/// Collects sorted conflicting paths (or the first stderr line when none are unmerged) and aborts the pick.
fn cherry_pick_failure(checkout: &Path, sha: &str, stderr: &[u8]) -> String {
    let unmerged =
        git::bytes(checkout, &["diff", "--name-only", "-z", "--diff-filter=U"]).unwrap_or_default();
    let text = String::from_utf8_lossy(&unmerged);
    let mut files: Vec<&str> = text.split('\0').filter(|l| !l.is_empty()).collect();
    files.sort_unstable();
    files.dedup();
    let _ = git::run(checkout, None, &["cherry-pick", "--abort"]);
    if files.is_empty() {
        let text = String::from_utf8_lossy(stderr);
        let first = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("cherry-pick failed");
        return first.to_owned();
    }
    format!(
        "join refused: {sha} conflicts with the train head in: {}",
        files.join(", ")
    )
}

/// Verify a scratch join using the policy and helpers from its pinned train head.
pub fn run_cli(
    flags: &BTreeMap<String, String>,
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let need = |k: &str| {
        flags
            .get(k)
            .cloned()
            .ok_or_else(|| format!("{CMD}: missing --{k}"))
    };
    let repo = PathBuf::from(need("repo")?);
    let train_rev = need("train-head")?;
    let batch_base_rev = need("batch-base")?;
    let batch_head_rev = need("batch-head")?;
    let train_head = resolve(CMD, &repo, &train_rev)?;
    let batch = BatchRange::resolve(&repo, &batch_base_rev, &batch_head_rev)?;
    let train_scripts = git::Checkout::new(&repo, &train_head)?;
    if train_scripts
        .path()
        .join(pg_worker_core::check_role::CI_POLICY_SOURCE)
        .is_file()
    {
        let checks = RustEntrySet {
            policy: train_scripts.path(),
            python,
        };
        replay(&repo, &train_head, &batch, &checks)?;
    } else {
        let script = train_scripts.path().join("tools/ci_select.py");
        if !script.is_file() {
            return Err(format!(
                "{CMD}: tools/ci_select.py not found in train head {train_head}"
            ));
        }
        let checks = EntrySet {
            script: &script,
            python,
        };
        replay(&repo, &train_head, &batch, &checks)?;
    }
    Ok(vec![format!(
        "join ok: {} commits checked on {}, checks passed (scratch head not retained)",
        batch.commits.len(),
        train_head.get(..12).unwrap_or(&train_head),
    )])
}

/// Create a train and a batch with unrelated roots.
#[cfg(test)]
fn unrelated_batch() -> (tempfile::TempDir, String, String) {
    use super::build_tests::g;
    let repo = tempfile::tempdir().unwrap();
    let path = repo.path();
    g(path, &["init", "-q"]);
    g(path, &["commit", "--allow-empty", "-qm", "train"]);
    let head = g(path, &["commit-tree", "HEAD^{tree}", "-m", "batch"]);
    let train = g(path, &["rev-parse", "HEAD"]);
    (repo, train, head)
}

/// Refuse unrelated history without modifying the caller's checkout.
#[test]
fn rejects_an_unrelated_batch_base_before_replay() {
    let (repo, train, head) = unrelated_batch();
    let path = repo.path();
    let checks = EntrySet {
        script: Path::new("unused"),
        python: &|| panic!("checks must not run for a divergent base"),
    };
    let error = join(path, &train, &train, &head, &checks).unwrap_err();
    assert_eq!(
        error,
        format!("join refused: batch base {train} is not an ancestor of batch head {head}")
    );
    assert_eq!(super::build_tests::g(path, &["rev-parse", "HEAD"]), train);
}

/// Reject an unrelated batch base before looking for scripts in the train checkout.
#[test]
fn rejects_a_batch_base_outside_the_batch_history() {
    let (repo, train, head) = unrelated_batch();
    let flags = BTreeMap::from([
        ("repo".into(), repo.path().to_str().unwrap().into()),
        ("train-head".into(), train.clone()),
        ("batch-base".into(), train.clone()),
        ("batch-head".into(), head.clone()),
    ]);
    assert_eq!(
        run_cli(&flags, &|| panic!("preflight must not start")).unwrap_err(),
        format!("join refused: batch base {train} is not an ancestor of batch head {head}")
    );
}
