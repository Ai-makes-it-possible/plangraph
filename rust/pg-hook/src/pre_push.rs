//! Check merged parents against the writer launch and current open PRs.
mod ancestry;
mod parts;
mod snapshot;

use pg_worker_core::host_command::capture_until;
use pg_worker_core::writer_publish;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

pub const MANAGED_REMOTE: &str = "PLANGRAPH_MANAGED_PUSH_REMOTE";
pub const MANAGED_POLICY: &str = "PLANGRAPH_MANAGED_PUSH_POLICY";

/// Determine whether the destination can need a protected writer check.
pub fn managed_destination(destination: &str) -> bool {
    managed_branch(destination).is_some()
}

/// Extract the eligible branch after exactly one Git ref namespace.
fn managed_branch(destination: &str) -> Option<&str> {
    destination.strip_prefix("refs/heads/").filter(|branch| {
        !matches!(*branch, "alpha" | "beta" | "beta-2" | "main") && !branch.starts_with("land/")
    })
}

/// Classify a full outgoing branch update against the same protected pin used by the check.
pub fn needs_managed_policy(
    repo: &Path,
    destination: &str,
    base: &str,
    head: &str,
) -> Result<bool, String> {
    let Some(branch) = managed_branch(destination) else {
        return Ok(false);
    };
    if base.len() != head.len() || !valid_git_oid(base) || !valid_git_oid(head) {
        return Err("invalid writer publication range".into());
    }
    if writer_branch(branch)
        || std::env::var_os("PLANGRAPH_WRITER_LAUNCH_BASE").is_some()
        || std::env::var_os(writer_publish::WRITER_MODEL).is_some()
        || std::env::var_os(writer_publish::WRITER_RUN_ID).is_some()
    {
        return Ok(true);
    }
    let output = pg_worker_core::host_command::capture_with_environment(
        writer_publish::publication_git(repo).args([
            "log",
            "-1",
            "--format=%H",
            &format!("{base}..{head}"),
            "--",
            "docs/specs/",
        ]),
        Duration::from_secs(10),
    )
    .map_err(|_| "cannot classify spec publication")?;
    if !output.status.success() {
        return Err("cannot classify spec publication".into());
    }
    Ok(!output.stdout.is_empty())
}

/// Apply identical writer ancestry and warm-up scope to lane and batch topics.
fn writer_branch(branch: &str) -> bool {
    branch.starts_with("lane/") || branch.split('/').any(|part| part.starts_with("batch-"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pull {
    number: u64,
    head_ref_name: String,
    head_ref_oid: String,
    is_cross_repository: bool,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    body: Option<String>,
}

/// Verify a full lowercase SHA-1 as supplied by GitHub.
fn valid_oid(oid: &str) -> bool {
    oid.len() == 40 && valid_git_oid(oid)
}

/// Local Git pushes can use SHA-256 even though GitHub supplies SHA-1 pull heads.
fn valid_git_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64)
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Use the same Git object view as the rest of the hook.
fn git(args: &[&str]) -> io::Result<Output> {
    require_success(ancestry::Git(None).run(args)?)
}

/// Run the open-PR check after the hook has checked whitespace and trailers.
pub fn run(args: &[String]) -> i32 {
    run_with_prior_ci(args, |_, _| Ok(()))
}

/// The same open-PR check for a candidate that is about to be tested: the stored review order
/// is not required yet, because the test run that completes it is the caller itself. The real
/// upload still passes through `run`, which requires the order.
pub fn run_before_tests(args: &[String]) -> i32 {
    dispatch(args, &|_, _| Ok(()), false)
}

/// Check earlier CI evidence for the exact head of an existing same-repository PR.
pub fn run_with_prior_ci(
    args: &[String],
    prior_ci: impl Fn(&str, &str) -> Result<(), String>,
) -> i32 {
    dispatch(args, &prior_ci, true)
}

fn dispatch(
    args: &[String],
    prior_ci: &dyn Fn(&str, &str) -> Result<(), String>,
    order: bool,
) -> i32 {
    let args = match args {
        [mode] if mode == "--managed-policy-version" => {
            println!("{}", writer_publish::MANAGED_HOOK_VERSION);
            return 0;
        }
        [mode, rest @ ..] if mode == "--snapshot" => return snapshot::run(rest),
        // Older hook checkouts pass the interpreter and gate path to the same entry point.
        [remote, oid, _, _, base, head] => {
            return run_push(remote, oid, base, head, prior_ci, order)
        }
        args => args,
    };
    let [remote_ref, remote_oid, base, head] = args else {
        eprintln!("usage: plangraph pre-push-open-pr REMOTE_REF REMOTE_OID MAIN HEAD");
        return 2;
    };
    run_push(remote_ref, remote_oid, base, head, prior_ci, order)
}

/// Check one destination after whitespace and trailers have passed.
fn run_push(
    remote_ref: &str,
    remote_oid: &str,
    base: &str,
    head: &str,
    prior_ci: &dyn Fn(&str, &str) -> Result<(), String>,
    order: bool,
) -> i32 {
    if remote_ref == "refs/heads/alpha" {
        return 0;
    }
    match check(remote_ref, remote_oid, base, head, prior_ci, order) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("pre-push: {reason}: push refused");
            1
        }
    }
}

/// Use the launch SHA supplied by the writer driver, never a moving integration or remote writer ref.
fn check(
    remote_ref: &str,
    remote_oid: &str,
    base: &str,
    head: &str,
    prior_ci: &dyn Fn(&str, &str) -> Result<(), String>,
    order: bool,
) -> Result<i32, String> {
    if base.len() != head.len() || !valid_git_oid(base) || !valid_git_oid(head) {
        return Err("invalid open PR check range".into());
    }
    let repo = std::env::current_dir().map_err(|_| "cannot locate publication checkout")?;
    if (writer_publish::is_managed_repository(&repo) || std::env::var_os(MANAGED_REMOTE).is_some())
        && needs_managed_policy(&repo, remote_ref, base, head)?
    {
        let remote = std::env::var(MANAGED_REMOTE)
            .map_err(|_| "install managed hooks with commit-msg --install-managed CHECKOUT")?;
        let preparation = std::env::var_os(MANAGED_POLICY)
            .ok_or("missing protected policy; retry with the managed pre-push hook")?;
        let python = writer_publish::python_interpreter(&repo, None)?;
        writer_publish::check_prepared(
            &repo,
            base,
            head,
            &remote,
            &python,
            Path::new(&preparation),
        )?;
    }
    let branch = remote_ref.strip_prefix("refs/heads/").unwrap_or_default();
    let launch = std::env::var_os("PLANGRAPH_WRITER_LAUNCH_BASE");
    let launch = launch
        .as_deref()
        .map(|sha| {
            sha.to_str()
                .filter(|sha| sha.len() == head.len() && valid_git_oid(sha))
                .ok_or("invalid writer launch base")
        })
        .transpose()?;
    let writer = launch.is_some() || writer_branch(branch);
    // Every writer push, spawner or hand-started, needs the stored order of exactly this head:
    // a verdict of the review and a green test run that started after it. The drivers store it
    // through `review_order::store_from_record`, the hand-started writer with `--then-tests`.
    // The rule is about commits: every commit this push adds to the hosted repository needs a
    // reading and its tests. The remote itself says whether the pushed head is already hosted main
    // (or an ancestor of it); then there is nothing to read. No answer counts as commits added.
    if order
        && (writer
            || std::env::var_os(writer_publish::WRITER_RUN_ID).is_some()
            || std::env::var_os(writer_publish::WRITER_MODEL).is_some())
    {
        let remote = std::env::var(MANAGED_REMOTE).unwrap_or_else(|_| "origin".into());
        match pg_worker_core::review_order::hosted_main(&repo, &remote, head) {
            pg_worker_core::review_order::Hosted::AddsNothing => {}
            hosted => pg_worker_core::review_order::check_stored(&repo, head).map_err(|e| {
                if hosted == pg_worker_core::review_order::Hosted::NoAnswer {
                    format!("{e} (the remote gave no answer about hosted main, so the push counts as adding commits)")
                } else {
                    e
                }
            })?,
        }
    }
    let ancestry = ancestry::Git(None);
    if let Some(launch) = launch {
        if !ancestry.contains(head, launch)? {
            return Err("writer launch base is outside the pushed history".into());
        }
    }
    let pending = ancestry.pending(head, base, launch)?;
    let offline = || offline_check(head, &pending, writer);
    let probe = configured_output(
        Command::new("gh")
            .args([
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "10000",
                "--json",
                "number,headRefName,headRefOid,isCrossRepository,body",
            ])
            .stdin(Stdio::null()),
        Duration::from_secs(15),
        require_success,
    );
    let Ok(probe) = probe else {
        return offline().map_err(str::to_owned);
    };
    let prs: Vec<Pull> =
        serde_json::from_slice(&probe.stdout).map_err(|_| "invalid open PR response")?;
    if prs.iter().any(|pr| !valid_oid(&pr.head_ref_oid)) {
        return Err("invalid open PR response".into());
    }
    if prs
        .iter()
        .any(|pr| pr.head_ref_name == branch && !pr.is_cross_repository)
    {
        prior_ci(branch, head)?;
    }
    for sha in prs
        .iter()
        .map(|pr| pr.head_ref_oid.as_str())
        .collect::<BTreeSet<_>>()
    {
        if git(&["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_err()
            && git(&["fetch", "--quiet", "origin", sha]).is_err()
        {
            return offline().map_err(str::to_owned);
        }
    }

    let remote_oid = remote_oid.to_ascii_lowercase();
    let (own, foreign): (Vec<_>, Vec<_>) = prs.iter().partition(|pr| {
        !branch.is_empty()
            && pr.head_ref_name == branch
            && pr.head_ref_oid == remote_oid
            && !pr.is_cross_repository
    });
    let body = match own.as_slice() {
        [pr] => pr.body.as_deref().unwrap_or_default(),
        _ => "",
    };
    let recorded = parts::recorded(branch, body);
    let heads: BTreeSet<_> = foreign.iter().map(|pr| pr.head_ref_oid.as_str()).collect();
    let unfolded: BTreeSet<_> = foreign
        .iter()
        .filter(|pr| {
            !recorded.contains(&(Some(pr.number), pr.head_ref_oid.clone()))
                && !recorded.contains(&(None, pr.head_ref_oid.clone()))
        })
        .map(|pr| pr.head_ref_oid.as_str())
        .collect();
    let folded = heads.difference(&unfolded).copied().collect();
    let code = ancestry
        .check(head, &pending, &heads, &folded, writer, |line| {
            eprintln!("{line}")
        })
        .map_err(str::to_owned)?;
    if code == 0
        && branch.starts_with("batch/")
        && pending
            .iter()
            .any(|(_, parent)| folded.contains(parent.as_str()))
    {
        eprintln!("open_pr_merged expected (batch)");
    }
    Ok(code)
}

/// Writer merge boundaries still apply when no PR snapshot can be fetched.
fn offline_check(
    head: &str,
    pending: &[(String, String)],
    writer: bool,
) -> Result<i32, &'static str> {
    eprintln!(
        "pre-push: open PR merge check skipped (network/gh unavailable); local trailer gate passed"
    );
    ancestry::Git(None).check(
        head,
        pending,
        &BTreeSet::new(),
        &BTreeSet::new(),
        writer,
        |line| eprintln!("{line}"),
    )
}

/// Bound the query without dropping Git's hook-local repository settings.
fn configured_output(
    command: &mut Command,
    timeout: Duration,
    finish: impl FnOnce(Output) -> io::Result<Output>,
) -> io::Result<Output> {
    let deadline = Instant::now() + timeout;
    capture_until(
        command,
        Some((deadline, deadline)),
        &mut false,
        false,
        finish,
    )
}

/// A command which has no meaningful negative status must succeed.
fn require_success(output: Output) -> io::Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(io::Error::other("command failed"))
    }
}
