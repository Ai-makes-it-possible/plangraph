//! Query open PRs for the Git pre-push hook. The commit gate owns ancestry policy.
mod parts;

use pg_worker_core::host_command::capture_until;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    io,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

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
    oid.len() == 40
        && oid
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Use the same Git object view as the rest of the hook.
fn git(args: &[&str]) -> io::Result<Output> {
    configured_output(
        Command::new("git")
            .arg("--no-replace-objects")
            .args(args)
            .stdin(Stdio::null()),
        Duration::from_secs(30),
    )
}

/// Run the open-PR check after the hook has checked whitespace and trailers.
pub fn run(args: &[String], prior_ci: impl Fn(&str, &str) -> Result<(), String>) -> i32 {
    let [remote_ref, remote_oid, python, gate, base, head] = args else {
        eprintln!("usage: plangraph pre-push-open-pr REMOTE_REF REMOTE_OID PYTHON GATE BASE HEAD");
        return 2;
    };
    let branch = remote_ref.strip_prefix("refs/heads/").unwrap_or_default();
    if branch == "alpha" {
        return 0;
    }
    if matches!(branch, "beta" | "beta-2") {
        return match prior_ci(branch, head) {
            Ok(()) => 0,
            Err(reason) => {
                eprintln!("pre-push: {reason}: push refused");
                1
            }
        };
    }
    match check(remote_ref, remote_oid, python, gate, base, head, &prior_ci) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("pre-push: {reason}: push refused");
            1
        }
    }
}

/// Keep offline behavior unchanged and treat malformed responses as a refusal.
fn check(
    remote_ref: &str,
    remote_oid: &str,
    python: &str,
    gate: &str,
    base: &str,
    head: &str,
    prior_ci: &dyn Fn(&str, &str) -> Result<(), String>,
) -> Result<i32, String> {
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
    );
    let Ok(probe) = probe else {
        return Ok(offline());
    };
    let prs: Vec<Pull> =
        serde_json::from_slice(&probe.stdout).map_err(|_| "invalid open PR response")?;
    if prs.iter().any(|pr| !valid_oid(&pr.head_ref_oid)) {
        return Err("invalid open PR response".into());
    }
    let branch = remote_ref.strip_prefix("refs/heads/").unwrap_or_default();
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
            return Ok(offline());
        }
    }

    let branch = remote_ref.strip_prefix("refs/heads/").unwrap_or_default();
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
    let folded = heads.difference(&unfolded).copied();
    run_gate(python, gate, base, head, heads.iter().copied(), folded).map_err(str::to_owned)
}

/// Report an unavailable network probe while retaining the preceding local gate result.
fn offline() -> i32 {
    eprintln!(
        "pre-push: open PR merge check skipped (network/gh unavailable); local trailer gate passed"
    );
    0
}

/// Pass the offline open and folded head sets to the shared ancestry gate.
fn run_gate<'a>(
    python: &str,
    gate: &str,
    base: &str,
    head: &str,
    heads: impl Iterator<Item = &'a str>,
    folded: impl Iterator<Item = &'a str>,
) -> Result<i32, &'static str> {
    let dir = tempfile::tempdir().map_err(|_| "cannot stage open PR heads")?;
    let open = dir.path().join("open-heads");
    let part = dir.path().join("folded-heads");
    let lines = |rows: Vec<&str>| rows.join("\n");
    std::fs::write(&open, lines(heads.collect())).map_err(|_| "cannot stage open PR heads")?;
    let mut command = Command::new(python);
    command
        .args([
            gate,
            "check",
            "--base",
            base,
            "--head",
            head,
            "--open-heads",
        ])
        .arg(open);
    let folded: Vec<_> = folded.collect();
    if !folded.is_empty() {
        std::fs::write(&part, lines(folded)).map_err(|_| "cannot stage folded PR heads")?;
        command.arg("--folded-heads").arg(part);
    }
    command
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|_| "cannot run open PR ancestry gate")
}

/// Bound the query without dropping Git's hook-local repository settings.
fn configured_output(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let deadline = Instant::now() + timeout;
    capture_until(
        command,
        Some((deadline, deadline)),
        &mut false,
        false,
        |output| {
            if output.status.success() {
                Ok(output)
            } else {
                Err(io::Error::other("command failed"))
            }
        },
    )
}
