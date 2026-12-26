//! Stage an exact comparison for the spawner's verified review-bundle admission.
use pg_worker_core::{
    lane_delete::valid_sha,
    run::record_io::atomic_write_private,
    workspace_resolver::{git_command, git_output_until},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};

const BUNDLE_LIMIT: usize = 64 * 1024 * 1024;

/// Export both comparison commits against the worker's witnessed upstream, without source refs.
pub(super) fn stage(
    source: &Path,
    reviews: &Path,
    (base, head): (&str, &str),
    origin: &str,
    prompt: &str,
    card: &mut Value,
) -> Result<tempfile::TempDir, String> {
    if ![base, head, origin].into_iter().all(valid_sha) {
        return Err("invalid scoped review bundle identity".into());
    }
    let temporary = tempfile::tempdir_in(reviews).map_err(|error| error.to_string())?;
    let destination = temporary.path().join("repo");
    let deadline = Instant::now() + Duration::from_secs(30);
    let git = |root: &Path, args: &[&OsStr], cap| -> Result<Vec<u8>, String> {
        let mut command = git_command(root);
        command.arg("--no-replace-objects").args(args);
        let (status, output) = git_output_until(&mut command, deadline, cap)
            .map_err(|error| format!("scoped review bundle: {error}"))?;
        if !status.success() {
            return Err("cannot prepare exact scoped review bundle".into());
        }
        Ok(output)
    };
    let boundary = git(
        source,
        &["merge-base".as_ref(), head.as_ref(), origin.as_ref()],
        128,
    )?;
    let boundary = std::str::from_utf8(&boundary)
        .map_err(|_| "invalid scoped bundle boundary")?
        .trim();
    if !valid_sha(boundary) || boundary == head {
        return Err("scoped bundle has no work beyond upstream".into());
    }
    git(
        source,
        &[
            "clone".as_ref(),
            "--quiet".as_ref(),
            "--shared".as_ref(),
            "--bare".as_ref(),
            "--".as_ref(),
            source.as_os_str(),
            destination.as_os_str(),
        ],
        128,
    )?;
    for (name, sha) in [("refs/review/base", base), ("refs/review/head", head)] {
        git(
            &destination,
            &["update-ref".as_ref(), name.as_ref(), sha.as_ref()],
            128,
        )?;
    }
    let boundary = format!("^{boundary}");
    let bundle = git(
        &destination,
        &[
            "bundle",
            "create",
            "-",
            "refs/review/base",
            "refs/review/head",
            &boundary,
        ]
        .map(OsStr::new),
        BUNDLE_LIMIT,
    )?;
    let path = temporary.path().join("review.bundle");
    atomic_write_private(&path, &bundle).map_err(|error| error.to_string())?;
    card["review_bundle"] = json!({"path":path, "origin":origin,
        "sha256":format!("{:x}", Sha256::digest(&bundle)),
        "prompt_sha256":format!("{:x}", Sha256::digest(prompt.as_bytes()))});
    Ok(temporary)
}

/// The portable assignment names the exact conflicting intermediate checkout and the checked
/// upstream separately, so the remote worker can verify its own upstream and both bundle pins.
#[test]
fn native_review_transfer_binds_the_exact_conflicting_scope() {
    let dir = tempfile::tempdir().unwrap();
    let (host, repo, worktree) = super::super::sandbox_tests::fixture_host(&dir);
    let commit = |root: &Path, line: &str| {
        let git = |args: &[&str]| {
            let output = pg_worker_core::git_test_support::command(root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        std::fs::write(root.join("changed.txt"), line).unwrap();
        git(&["add", "changed.txt"]);
        git(&["commit", "-qm", "fixture"]);
        git(&["rev-parse", "HEAD"])
    };
    let base = host.git(&["rev-parse", "HEAD"]).unwrap();
    let head = commit(&worktree, "writer");
    let upstream = commit(&repo, "upstream");
    assert!(!pg_worker_core::git::merges_cleanly(
        &worktree,
        &upstream,
        &head,
        Duration::from_secs(5)
    ));
    std::fs::create_dir_all(&host.reviews).unwrap();
    let mut card = json!({});
    let bundle = stage(
        &worktree,
        &host.reviews,
        (&base, &head),
        &upstream,
        "scope prompt",
        &mut card,
    )
    .unwrap();
    let path = bundle.path().join("review.bundle");
    let declared = &card["review_bundle"];
    assert_eq!(declared["path"], json!(path));
    assert_eq!(declared["origin"], upstream);
    assert_eq!(
        declared["prompt_sha256"],
        format!("{:x}", Sha256::digest(b"scope prompt"))
    );
    let output = git_command(&repo)
        .args(["bundle", "list-heads"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("{head} refs/review/head")
    );
}
