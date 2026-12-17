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
    let target = branch_ref(target);
    let lane_update = format!("{head}:{target}");
    if !is_lane_target(&target) {
        return run(&["push", "origin", &lane_update]).map(|_| ());
    }
    let target = lane_ref(repo, &target)?;
    let receipt = local_green_receipt(repo, head)?;
    let designated = receipt_ref_for(&target);

    let url = push_endpoint(&mut run)?;
    let advertised = RemoteRefs::read(&url, &target, Some(&designated), &mut run)?;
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

    push_pair(
        &lane_update,
        &designated,
        &receipt,
        &advertised.receipt,
        None,
        &mut run,
    )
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
                return Err("unexpected ref in publication response".into());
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
    head_lease: Option<&str>,
    run: &mut impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    let receipt_lease = format!("--force-with-lease={designated}:{old_receipt}");
    let receipt_update = format!("{receipt}:{designated}");
    let mut args = vec![
        "--no-replace-objects",
        "push",
        "--atomic",
        "--no-follow-tags",
        &receipt_lease,
    ];
    args.extend(head_lease);
    args.extend(["origin", head_update, &receipt_update]);
    run(&args).map(|_| ())
}

/// Durable evidence used by the owning host to recover its accepted push.
pub mod push_with_receipt {
    use super::*;
    use sha2::{Digest, Sha256};

    /// The native Git runner observed a failed pre-push hook before any ref update.
    pub const LOCAL_HOOK_DECLINED: &str = "pre-push hook declined before sending refs:\n";

    #[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
    pub struct Pending {
        head: String,
        target: String,
        endpoint: String,
        stamp: String,
        desired: RemoteRefs,
        previous: RemoteRefs,
        entered_git: bool,
    }

    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    /// Bind the local green stamp contents of the exact head.
    fn green_digest(repo: &Path, head: &str) -> Result<String, String> {
        let path = fast_check_stamp(repo, head).map_err(|error| error.to_string())?;
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("no green stamp for {head}: {error}"))?;
        if !text_is_green(&text, head) {
            return Err(format!("no green stamp for {head}"));
        }
        super::super::bound_tree(repo, head, &text)?;
        Ok(digest(text.as_bytes()))
    }

    impl Pending {
        /// Capture a fresh publication before starting Git or Cargo preflight.
        pub fn bind(
            repo: &Path,
            head: &str,
            target: &str,
            mut run: impl FnMut(&[&str]) -> Result<String, String>,
        ) -> Result<Self, String> {
            let target = branch_ref(target);
            if !target.starts_with("refs/heads/") || !full_oid(head) {
                return Err("managed publication requires a full head and branch ref".into());
            }
            git(repo, &["check-ref-format", &target]).map_err(|error| error.to_string())?;
            require_object_type(repo, head, "commit")?;
            let stamp = green_digest(repo, head)?;
            let designated = is_lane_target(&target).then(|| receipt_ref_for(&target));
            let receipt = if designated.is_some() {
                local_green_receipt(repo, head)?
            } else {
                String::new()
            };
            let endpoint = push_endpoint(&mut run)?;
            let previous = RemoteRefs::read(&endpoint, &target, designated.as_deref(), &mut run)?;
            Ok(Self {
                head: head.into(),
                target,
                endpoint: digest(endpoint.as_bytes()),
                stamp,
                previous,
                desired: RemoteRefs {
                    tip: head.into(),
                    receipt,
                },
                entered_git: false,
            })
        }

        /// Verify the current authority and read both sides of a lane update together.
        fn observe(
            &self,
            repo: &Path,
            head: &str,
            target: &str,
            run: &mut impl FnMut(&[&str]) -> Result<String, String>,
        ) -> Result<RemoteRefs, String> {
            if self.head != head
                || self.target != branch_ref(target)
                || self.desired.tip != head
                || self.stamp != green_digest(repo, head)?
            {
                return Err(
                    "publication head, destination or green stamp differs from the saved intent"
                        .into(),
                );
            }
            let designated = is_lane_target(&self.target).then(|| receipt_ref_for(&self.target));
            if designated.is_some() && self.desired.receipt != local_green_receipt(repo, head)? {
                return Err("publication receipt differs from the saved intent".into());
            }
            let endpoint = push_endpoint(run)?;
            if digest(endpoint.as_bytes()) != self.endpoint {
                return Err("origin push destination differs from the saved intent".into());
            }
            RemoteRefs::read(&endpoint, &self.target, designated.as_deref(), run)
        }

        /// Settle a verified effect or run the one fast-forward push from its original baseline.
        pub fn publish(
            &mut self,
            repo: &Path,
            head: &str,
            target: &str,
            mut run: impl FnMut(&[&str]) -> Result<String, String>,
            preflight: impl FnOnce() -> Result<(), String>,
            mut save: impl FnMut(&Self) -> Result<(), String>,
        ) -> Result<(), String> {
            let before = self.observe(repo, head, target, &mut run)?;
            if before == self.desired {
                return Ok(());
            }
            if self.entered_git
                || before != self.previous
                || before.tip == head
                || (before.tip.is_empty() && !before.receipt.is_empty())
            {
                return Err(
                    "publication pending: the effect is uncertain at the saved destination".into(),
                );
            }
            if !before.tip.is_empty() {
                git(
                    repo,
                    &[
                        "--no-replace-objects",
                        "merge-base",
                        "--is-ancestor",
                        &before.tip,
                        head,
                    ],
                )
                .map_err(|_| "publication would not fast-forward the saved destination")?;
            }
            preflight()?;
            if self.observe(repo, head, target, &mut run)? != before {
                return Err(
                    "publication pending: remote refs changed during Cargo preflight".into(),
                );
            }
            self.entered_git = true;
            save(self)?;
            let lease = format!("--force-with-lease={}:{}", self.target, self.previous.tip);
            let update = format!("{head}:{}", self.target);
            let push = if is_lane_target(&self.target) {
                push_pair(
                    &update,
                    &receipt_ref_for(&self.target),
                    &self.desired.receipt,
                    &self.previous.receipt,
                    Some(&lease),
                    &mut run,
                )
            } else {
                run(&[
                    "--no-replace-objects",
                    "push",
                    "--no-follow-tags",
                    &lease,
                    "origin",
                    &update,
                ])
                .map(|_| ())
            };
            match self.observe(repo, head, target, &mut run) {
                Ok(after) if after == self.desired => Ok(()),
                Ok(after)
                    if after == before
                        && push
                            .as_ref()
                            .is_err_and(|error| error.starts_with(LOCAL_HOOK_DECLINED)) =>
                {
                    self.entered_git = false;
                    save(self)?;
                    push
                }
                _ => Err(push.err().map_or_else(
                    || "publication pending: remote refs did not confirm the push".into(),
                    |error| format!("publication pending: {error}"),
                )),
            }
        }
    }
}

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
