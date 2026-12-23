//! Shared entry point for submitting a pinned review to the split executor.
#[path = "review_part_client/result.rs"]
mod result;
#[cfg(unix)]
pub use result::has_result_handle;
pub use result::{checked_review, take_result_handle};

use super::{measure_review_patches, plan_review_parts, ReviewLimits};
use crate::batch_steps::{ReviewRouteCause, ReviewRouteKind, ReviewRouteStage};
use crate::run::record::{normalize_item_key, valid_item_key};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Ownership evidence for every name in one measured Git entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "binding", rename_all = "snake_case")]
pub enum ReviewPathOwnership {
    Owned(String),
    Ambiguous {
        candidates: BTreeSet<String>,
        unattributed: bool,
    },
}

#[derive(Clone, Default)]
pub(super) struct PathClaims {
    candidates: BTreeSet<String>,
    ambiguous: bool,
    pub(super) unattributed: bool,
}

impl PathClaims {
    /// Read commit trailer claims without accepting an alias or guessing a merge's owner.
    pub(super) fn from_trailers(trailers: &str, merge: bool) -> Self {
        let mut claims = Self {
            unattributed: merge,
            ..Self::default()
        };
        for key in trailers.split('\x1f').map(str::trim) {
            if valid_item_key(key) && normalize_item_key(key) == key {
                claims.ambiguous |=
                    !claims.candidates.is_empty() && !claims.candidates.contains(key);
                claims.candidates.insert(key.into());
            } else {
                claims.unattributed = true;
            }
        }
        claims
    }

    /// Combine all claims from the commits and names that contributed to one change.
    pub(super) fn include(&mut self, other: &Self) {
        self.candidates.extend(other.candidates.iter().cloned());
        self.ambiguous |= other.ambiguous;
        self.unattributed |= other.unattributed;
    }

    /// Supply an owner only when the measured claims identify one canonical item.
    pub(super) fn is_owned(&self) -> bool {
        self.candidates.len() == 1 && !self.ambiguous && !self.unattributed
    }

    /// Retain all candidate owners when the measurement cannot establish one binding.
    pub(super) fn binding(self) -> ReviewPathOwnership {
        if self.is_owned() {
            return ReviewPathOwnership::Owned(self.candidates.into_iter().next().unwrap());
        }
        ReviewPathOwnership::Ambiguous {
            candidates: self.candidates,
            unattributed: self.unattributed,
        }
    }
}

/// Exact changed paths and the ownership Git establishes for each.
pub type ReviewOwnership = BTreeMap<String, ReviewPathOwnership>;

/// Load review part policy next to the other reviewer reliability settings.
pub fn configured_review_parts() -> Value {
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "APPDATA" } else { "HOME" })
                .map(|root| std::path::PathBuf::from(root).join(".config"))
        });
    root.and_then(|root| std::fs::read(root.join("plangraph/reliability.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|doc| doc.get("review_parts").cloned())
        .unwrap_or(Value::Null)
}

/// Detect when the common tool-review policy requires the split executor.
pub fn needs_review_parts(repo: &Path, base: &str, head: &str) -> Result<bool, String> {
    let files = measure_review_patches(repo, base, head, None)?;
    let policy = configured_review_parts();
    let limits = preview_limits(&policy);
    let plan = plan_review_parts(base, head, &files, limits, &Value::Null, "", false, false)?;
    Ok(plan.manifest.parts.len() > 1 || files.iter().any(|file| file.omitted))
}

/// Apply the tightest configured limits before a live route selects the review legs.
pub fn preview_limits(policy: &Value) -> ReviewLimits {
    let mut limits = ReviewLimits::from_policy(policy, &Value::Null);
    limits.max_changed_lines = limits
        .max_changed_lines
        .min(crate::review_leg_limits::ReviewLegLimits::preview_changed_lines());
    if let Some(overrides) = policy["legs"].as_object() {
        for id in overrides.keys() {
            let next = ReviewLimits::from_policy(policy, &json!({"id":id}));
            limits = limits.restrict(next);
        }
    }
    limits
}

/// Version of the joined answer. Version 2 lists every saved seat and slot of the review.
pub const REVIEW_JOIN_PROTOCOL: u64 = 2;

/// The split supervisor's typed policy refusal or an ordinary dispatch failure.
#[derive(Debug)]
pub enum ReviewPartsError {
    Refused(ReviewRouteCause),
    Command(String),
}

impl From<ReviewPartsError> for String {
    /// Preserve the original diagnostic for ordinary CLI and train callers.
    fn from(error: ReviewPartsError) -> String {
        match error {
            ReviewPartsError::Command(reason) => reason,
            ReviewPartsError::Refused(cause) => cause
                .reasons
                .first()
                .and_then(|reason| reason["diagnostic"].as_str())
                .map_or(cause.reason, str::to_owned),
        }
    }
}

/// Send a pinned split request while preserving the supervisor's ordinary diagnostic.
pub fn dispatch_review_parts(
    checkout: &Path,
    card: Value,
    prompt: &str,
    writers: &[String],
    wait_seconds: u64,
    dry: bool,
) -> Result<Value, String> {
    dispatch_review_parts_typed(checkout, card, prompt, writers, wait_seconds, dry)
        .map_err(String::from)
}

/// Send a pinned split request and decode the trusted supervisor's typed response.
pub fn dispatch_review_parts_typed(
    checkout: &Path,
    mut card: Value,
    prompt: &str,
    writers: &[String],
    wait_seconds: u64,
    dry: bool,
) -> Result<Value, ReviewPartsError> {
    card["review_parts"] = json!(true);
    card["review_checkout"] = json!(checkout);
    let args = json!({
        "role":"review", "verbose":true, "card":card, "prompt":prompt,
        "writer_families":writers, "wait_seconds":wait_seconds, "dry_run":dry,
        "join_protocol":REVIEW_JOIN_PROTOCOL
    });
    let response = dispatch(&args)?;
    let spoken = response["join_protocol"].as_u64().unwrap_or(1);
    if !dry && spoken < REVIEW_JOIN_PROTOCOL {
        return Err(ReviewPartsError::Command(format!(
            "split review supervisor speaks join protocol {spoken}, which hides open seats; \
             protocol {REVIEW_JOIN_PROTOCOL} is required: restart pg-spawnd from this release"
        )));
    }
    Ok(response)
}

/// Preview the supervisor route, or return no preview when no supervisor is listening.
pub fn supervisor_review_route(card: &Value, writers: &[String]) -> Result<Option<Value>, String> {
    let response = request(
        "review-route",
        &json!({"role":"review","card":card,"writer_families":writers}),
    )?;
    Ok((response["supervisor_unavailable"] != true).then_some(response))
}

/// Submit ordinary seats over the same transport as split seats.
pub fn dispatch_review_seats(
    card: &Value,
    prompt: &str,
    writers: &[String],
    wait_seconds: u64,
    dry: bool,
    leg: Option<&str>,
    seats: bool,
) -> Result<Value, String> {
    let mut card = card.clone();
    card["review_parts"] = json!(false);
    let mut args = json!({
        "role":"review", "verbose":true, "card":card, "prompt":prompt,
        "writer_families":writers, "wait_seconds":wait_seconds, "dry_run":dry, "seats":seats
    });
    if let Some(leg) = leg {
        args["leg"] = json!(leg);
        args["no_fallthrough"] = json!(true);
    }
    dispatch(&args).map_err(String::from)
}

/// Return a recognizable refusal when no seat request reached the supervisor.
fn dispatch(args: &Value) -> Result<Value, ReviewPartsError> {
    let response = request("review-parts", args)?;
    if response["supervisor_unavailable"] == true {
        return Err(ReviewPartsError::Command(
            "split review supervisor: review prelaunch: supervisor unavailable".into(),
        ));
    }
    Ok(response)
}

/// Check whether dispatch failed before a request could reach the supervisor.
pub fn dispatch_prelaunch(error: &str) -> bool {
    error.starts_with("split review supervisor: review prelaunch: ")
        || error.starts_with("could not reach split review supervisor: ")
}

/// Use the installed client to preserve the local supervisor's ownership of seats.
fn request(verb: &str, args: &Value) -> Result<Value, ReviewPartsError> {
    let command = ReviewPartsError::Command;
    let mut child = Command::new("pg-spawnd")
        .arg(verb)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| command(format!("could not reach split review supervisor: {error}")))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let sent = write!(stdin, "{args}");
    drop(stdin);
    let result = child
        .wait_with_output()
        .map_err(|error| command(error.to_string()))?;
    sent.map_err(|error| command(error.to_string()))?;
    if !result.status.success() {
        return Err(command(format!(
            "split review supervisor: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        )));
    }
    let response: Value = serde_json::from_slice(&result.stdout)
        .map_err(|error| command(format!("invalid split review receipt: {error}")))?;
    if response["status"] == "review_route_refusal" {
        let cause: ReviewRouteCause = serde_json::from_value(response["cause"].clone())
            .map_err(|error| command(format!("invalid split review refusal: {error}")))?;
        if cause.kind == ReviewRouteKind::Policy
            && cause.stage == ReviewRouteStage::SplitDispatch
            && cause.reason == "required_review_family_unavailable"
            && cause.valid()
        {
            return Err(ReviewPartsError::Refused(cause));
        }
        return Err(command("unrecognized split review refusal".into()));
    }
    Ok(response)
}
#[cfg(test)]
mod ownership_tests {
    use crate::review_split::{
        measure_review_patches, measure_review_patches_and_ownership, ReviewPathOwnership,
    };

    /// Ownership uses canonical trailers and keeps both names of a rename together.
    #[test]
    fn measured_rename_ownership_requires_a_canonical_item_key() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| {
            let output = crate::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("before"), "fixture\n").unwrap();
        git(&["add", "before"]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["mv", "before", "after"]);
        git(&["commit", "-qm", "rename\n\nPlan-Item: example:ONE"]);
        let head = git(&["rev-parse", "HEAD"]);
        let owned = measure_review_patches(root, &base, &head, None).unwrap();
        assert_eq!(owned[0].paths, ["before", "after"]);
        assert_eq!(owned[0].item.as_deref(), Some("example:ONE"));

        git(&[
            "commit",
            "--amend",
            "-qm",
            "rename\n\nPlan-Item: example:example:ONE",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        let ambiguous = measure_review_patches(root, &base, &head, None).unwrap();
        assert_eq!(ambiguous[0].paths, ["before", "after"]);
        assert_eq!(ambiguous[0].item, None);
    }

    /// A combined rename has one path per parent and retains ambiguous claims.
    #[test]
    fn measured_ownership_handles_combined_rename() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| {
            let output = crate::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-qb", "main"]);
        let original = "unchanged line for similarity scoring\n".repeat(8);
        std::fs::write(root.join("initial.rs"), &original).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", "rename"]);
        git(&["mv", "initial.rs", "renamed.rs"]);
        git(&["commit", "-qm", "rename\n\nPlan-Item: example:ONE"]);
        git(&["checkout", "-q", "main"]);
        std::fs::write(root.join("initial.rs"), format!("{original}added line\n")).unwrap();
        git(&["commit", "-qam", "modify\n\nPlan-Item: example:TWO"]);
        git(&["merge", "--no-ff", "-qm", "merge fixture", "rename"]);
        let head = git(&["rev-parse", "HEAD"]);
        let (_, ownership) =
            measure_review_patches_and_ownership(root, &base, &head, None).unwrap();
        let expected = ReviewPathOwnership::Ambiguous {
            candidates: ["example:ONE".into(), "example:TWO".into()].into(),
            unattributed: true,
        };
        assert_eq!(ownership["initial.rs"], expected);
        assert_eq!(ownership["renamed.rs"], expected);
    }

    /// An ambiguous path supplies its candidate owners without obscuring other paths.
    #[test]
    fn measured_ownership_preserves_disjoint_paths_and_ambiguous_candidates() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| {
            let output = crate::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["commit", "--allow-empty", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        for (path, contents, message) in [
            ("shared", "first\n", "first\n\nPlan-Item: example:ONE"),
            ("shared", "second\n", "second\n\nPlan-Item: example:TWO"),
            ("disjoint", "third\n", "third\n\nPlan-Item: example:THREE"),
            (
                "multi",
                "fourth\n",
                "fourth\n\nPlan-Item: example:ONE\nPlan-Item: example:TWO",
            ),
            ("missing", "fifth\n", "missing"),
        ] {
            std::fs::write(root.join(path), contents).unwrap();
            git(&["add", path]);
            git(&["commit", "-qm", message]);
        }
        let head = git(&["rev-parse", "HEAD"]);
        let (_, ownership) =
            measure_review_patches_and_ownership(root, &base, &head, None).unwrap();
        let ambiguous = ReviewPathOwnership::Ambiguous {
            candidates: ["example:ONE".into(), "example:TWO".into()].into(),
            unattributed: false,
        };
        assert_eq!(ownership["shared"], ambiguous);
        assert_eq!(ownership["multi"], ambiguous);
        assert_eq!(
            ownership["disjoint"],
            ReviewPathOwnership::Owned("example:THREE".into())
        );
        assert_eq!(
            ownership["missing"],
            ReviewPathOwnership::Ambiguous {
                candidates: Default::default(),
                unattributed: true,
            }
        );
    }

    /// Clean merges preserve branch ownership and a later deletion follows both rename names.
    #[test]
    fn measured_ownership_follows_rename_deletion_through_clean_merge() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        let git = |args: &[&str]| {
            let output = crate::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-qb", "main"]);
        std::fs::write(root.join("first.rs"), "fixture").unwrap();
        git(&["add", "first.rs"]);
        git(&["commit", "-qm", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "-qb", "review"]);
        git(&["mv", "first.rs", "second.rs"]);
        git(&[
            "commit",
            "-qm",
            "rename\n\nPlan-Item: example:ONE\nPlan-Item: example:ONE",
        ]);
        git(&["checkout", "-q", "main"]);
        git(&["merge", "--no-ff", "-qm", "merge", "review"]);
        let merged = git(&["rev-parse", "HEAD"]);
        let (_, owned) = measure_review_patches_and_ownership(root, &base, &merged, None).unwrap();
        assert_eq!(
            owned["first.rs"],
            ReviewPathOwnership::Owned("example:ONE".into())
        );
        git(&["rm", "second.rs"]);
        git(&["commit", "-qm", "delete\n\nPlan-Item: example:TWO"]);
        let deleted = git(&["rev-parse", "HEAD"]);
        let (_, ownership) =
            measure_review_patches_and_ownership(root, &base, &deleted, None).unwrap();
        assert_eq!(
            ownership["first.rs"],
            ReviewPathOwnership::Ambiguous {
                candidates: ["example:ONE".into(), "example:TWO".into()].into(),
                unattributed: false,
            }
        );
    }
}
