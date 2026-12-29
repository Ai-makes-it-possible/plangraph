//! Managed transport of an exact lane head and its designated receipt.

use super::{fast_check_stamp, full_oid, git, local_receipt_ref, object_id, receipt_blob};
use super::{receipt_ref_for, require_object_type, text_is_green};
use std::path::Path;

fn branch_ref(target: &str) -> String {
    if target.starts_with("refs/") {
        target.to_owned()
    } else {
        format!("refs/heads/{target}")
    }
}

/// Whether a full ref names a lane branch.
pub fn is_lane_target(target: &str) -> bool {
    target
        .strip_prefix("refs/heads/lane/")
        .is_some_and(|name| !name.is_empty())
}

fn lane_ref(repo: &Path, target: &str) -> Result<String, String> {
    let target = branch_ref(target);
    if !is_lane_target(&target) {
        return Err(format!("expected a lane branch, got {target}"));
    }
    git(repo, &["check-ref-format", &target]).map_err(|e| e.to_string())?;
    Ok(target)
}

fn local_green_receipt(repo: &Path, head: &str) -> Result<String, String> {
    if !full_oid(head) {
        return Err(format!("expected a full head object ID, got {head}"));
    }
    require_object_type(repo, head, "commit")?;
    let _lock = crate::worktree::mutation_lock(repo).map_err(|e| e.to_string())?;
    let stamp = fast_check_stamp(repo, head).map_err(|e| e.to_string())?;
    let record =
        std::fs::read_to_string(stamp).map_err(|e| format!("no shared receipt for {head}: {e}"))?;
    if !text_is_green(&record, head) {
        return Err(format!("shared receipt of {head} is not green"));
    }
    let oid = object_id(repo, &local_receipt_ref(head))?;
    if receipt_blob(repo, &oid, Some(head))? != record.as_bytes() {
        return Err(format!(
            "receipt object {oid} differs from the shared receipt of {head}"
        ));
    }
    Ok(oid)
}

/// Push a full head, atomically with its matching local green receipt for a lane.
/// The caller supplies its Git runner so the push uses the normal hooks and environment.
pub fn push_with_receipt(
    repo: &Path,
    head: &str,
    target: &str,
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    push_with_receipt_checked(repo, head, target, || Ok(()), |args, _| run(args))
}

/// Check publication authority after remote lookup and immediately before the Git write.
pub fn push_with_receipt_checked<T>(
    repo: &Path,
    head: &str,
    target: &str,
    before_write: impl FnOnce() -> Result<T, String>,
    mut run: impl FnMut(&[&str], Option<T>) -> Result<String, String>,
) -> Result<(), String> {
    let target = branch_ref(target);
    let lane_update = format!("{head}:{target}");
    if !is_lane_target(&target) {
        return run(&["push", "origin", &lane_update], Some(before_write()?)).map(|_| ());
    }
    let target = lane_ref(repo, &target)?;
    let receipt = local_green_receipt(repo, head)?;
    let designated = receipt_ref_for(&target);

    let mut read = |args: &[&str]| run(args, None);
    let url = push_endpoint(&mut read)?;
    let advertised = RemoteRefs::read(&url, &target, Some(&designated), &mut read)?;
    if advertised.tip == head {
        // Git omits up-to-date branches from pre-push input. A retry may confirm the same pair,
        // but it cannot replace a receipt by pushing it alone.
        return if advertised.receipt == receipt {
            Ok(())
        } else {
            Err(format!(
                "{target} already points to {head} with a different or missing receipt"
            ))
        };
    }

    let mut grants = Some(before_write()?);
    push_pair(
        &lane_update,
        &designated,
        &receipt,
        &advertised.receipt,
        &[],
        &mut |args| run(args, grants.take()),
    )
    .map(|_| ())
}

/// Reserve an absent lane on the forge, atomically with the admitted base's green receipt.
/// Git may report success for an already-equal ref, so a new admission requires a creation result.
pub fn reserve_lane(
    repo: &Path,
    head: &str,
    target: &str,
    expected: Option<&str>,
    save_intent: impl FnOnce() -> Result<(), String>,
    mut run: impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    let target = lane_ref(repo, target)?;
    let receipt = local_green_receipt(repo, head)?;
    let designated = receipt_ref_for(&target);
    let endpoint = push_endpoint(&mut run)?;
    let before = RemoteRefs::read(&endpoint, &target, Some(&designated), &mut run)?;
    if expected == Some(head) && before.tip == head && before.receipt == receipt {
        return Ok(());
    }
    if expected.is_some_and(|expected| expected != head) {
        return Err(format!("branch reservation lost: {target}"));
    }
    if !before.tip.is_empty() || !before.receipt.is_empty() {
        return Err(format!("branch already reserved: {target}"));
    }
    if expected.is_none() {
        save_intent()?;
    }
    let lease = format!("--force-with-lease={target}:");
    let update = format!("{head}:{target}");
    let report = push_pair(
        &update,
        &designated,
        &receipt,
        "",
        &["--porcelain", &lease],
        &mut run,
    )
    .map_err(|error| format!("branch reservation failed for {target}: {error}"))?;
    let created = report
        .lines()
        .filter_map(|line| line.strip_prefix("*\t"))
        .filter_map(|line| line.split_once('\t'))
        .any(|(mapping, _)| mapping.ends_with(&format!(":{target}")));
    if !created {
        return Err(format!("branch already reserved: {target}"));
    }
    Ok(())
}

/// Resolve the push endpoint itself, since fetch may use a different repository.
fn push_endpoint(
    run: &mut impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<String, String> {
    let urls = run(&["remote", "get-url", "--push", "--all", "origin"])
        .map_err(|_| "could not resolve the origin push destination")?;
    let urls: Vec<_> = urls.lines().collect();
    match urls.as_slice() {
        [url] if !url.is_empty() => Ok((*url).to_owned()),
        _ => Err("managed push requires one origin push destination".into()),
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
struct RemoteRefs {
    tip: String,
    receipt: String,
}

impl RemoteRefs {
    /// Observe exactly the requested refs at the push endpoint without tracking refs.
    fn read(
        endpoint: &str,
        target: &str,
        receipt: Option<&str>,
        run: &mut impl FnMut(&[&str]) -> Result<String, String>,
    ) -> Result<Self, String> {
        let mut args = vec!["ls-remote", "--refs", "--", endpoint, target];
        args.extend(receipt);
        let response = run(&args)
            .map_err(|_| format!("could not read {target} from the origin push destination"))?;
        let mut refs = Self {
            tip: String::new(),
            receipt: String::new(),
        };
        for line in response.lines() {
            let (oid, name) = line
                .split_once('\t')
                .ok_or("malformed remote ref response")?;
            let slot = if name == target {
                &mut refs.tip
            } else if Some(name) == receipt {
                &mut refs.receipt
            } else {
                // Git matches ref patterns against suffixes as well as exact names.
                continue;
            };
            if !slot.is_empty() || !full_oid(oid) {
                return Err("invalid remote ref object in publication response".into());
            }
            *slot = oid.into();
        }
        Ok(refs)
    }
}

/// Send a lane and its receipt atomically through the ordinary hook.
fn push_pair(
    head_update: &str,
    designated: &str,
    receipt: &str,
    old_receipt: &str,
    push_options: &[&str],
    run: &mut impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<String, String> {
    let receipt_lease = format!("--force-with-lease={designated}:{old_receipt}");
    let receipt_update = format!("{receipt}:{designated}");
    let mut args = vec![
        "--no-replace-objects",
        "push",
        "--atomic",
        "--no-follow-tags",
        &receipt_lease,
    ];
    args.extend_from_slice(push_options);
    args.extend(["origin", head_update, &receipt_update]);
    run(&args)
}

/// Durable evidence used by the owning host to recover its accepted push.
#[path = "push_with_receipt.rs"]
pub mod push_with_receipt;

/// Fetch the named lane and its designated receipt from origin in one transaction.
/// Only the freshly fetched pair can satisfy this check.
pub fn fetch_lane_receipt(repo: &Path, head: &str, target: &str) -> Result<(), String> {
    if !full_oid(head) {
        return Err(format!("expected a full head object ID, got {head}"));
    }
    let target = lane_ref(repo, target)?;
    let designated = receipt_ref_for(&target);
    let scope = format!(
        "refs/plangraph/receipt-fetch/{:032x}",
        rand::random::<u128>()
    );
    let lane_ref = format!("{scope}/head");
    let receipt_ref = format!("{scope}/receipt");
    git(
        repo,
        &[
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-write-fetch-head",
            "--refmap=",
            "origin",
            &format!("{target}:{lane_ref}"),
            &format!("{designated}:{receipt_ref}"),
        ],
    )
    .map_err(|e| e.to_string())?;
    let validate = || {
        let actual = object_id(repo, &lane_ref)?;
        if actual != head {
            return Err(format!("{target} is at {actual}, expected {head}"));
        }
        require_object_type(repo, head, "commit")?;
        let receipt = object_id(repo, &receipt_ref)?;
        super::notes_commit_green(repo, &receipt, Some(head))
    };
    let result = validate();
    let cleanup = [&lane_ref, &receipt_ref]
        .map(|reference| git(repo, &["update-ref", "-d", reference]).map_err(|e| e.to_string()));
    result?;
    for removed in cleanup {
        removed?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "push_with_receipt_tests.rs"]
mod publication_tests;
