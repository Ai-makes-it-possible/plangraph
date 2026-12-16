//! Disposable checkout and headless command permissions for native agy reviews.
use super::{binding, clean_head, git, json, parameter, LaunchSpec, Path, ToolError, Value};

/// Keep the checkout alive until the finish hook has checked provenance and
/// prepared any quota fallthrough. Dropping it also cleans up failed launches.
pub(crate) fn isolate(
    launch: &mut LaunchSpec,
    leg: &Value,
    head: Option<&str>,
) -> Result<Option<tempfile::TempDir>, ToolError> {
    let muse = crate::muse::is_muse(leg);
    let Some(head) = head.filter(|_| muse || leg["harness"] == "agy") else {
        return Ok(None);
    };
    let clone = pinned_clone(&launch.cwd, head)?;
    if muse {
        launch.cwd = clone.path().into();
        return Ok(Some(clone));
    }
    // D-6054: headless permission globs cannot reliably constrain commands.
    // Allow commands only after switching to a remote-free disposable clone.
    let settings = launch
        .argv
        .iter()
        .rposition(|s| s == "--settings")
        .filter(|i| i + 1 < launch.argv.len())
        .ok_or_else(|| parameter("missing agy review permissions"))?;
    launch.argv[settings + 1] = json!({"permissions":{"allow":[
        "command(*)", "read_file(*)", "list_dir(*)", "grep_search(*)", "find_by_name(*)"
    ]}})
    .to_string();
    // Do not grant the child access to the original checkout via add-dir.
    let mut argv = launch.argv.drain(..);
    let mut isolated = Vec::new();
    while let Some(arg) = argv.next() {
        if arg == "--add-dir" {
            argv.next();
        } else if !arg.starts_with("--add-dir=") {
            isolated.push(arg);
        }
    }
    drop(argv);
    launch.argv = isolated;
    launch.cwd = clone.path().into();
    Ok(Some(clone))
}

/// Materialize a pinned review head without an origin remote or a shared worktree.
pub(crate) fn pinned_clone(source: &Path, head: &str) -> Result<tempfile::TempDir, ToolError> {
    let clone = tempfile::Builder::new()
        .prefix("plangraph-cli-review-")
        .tempdir()
        .map_err(|_| parameter("could not create review checkout"))?;
    let destination = clone.path().to_string_lossy().into_owned();
    git(
        source,
        &[
            "clone",
            "--shared",
            "--no-checkout",
            "--",
            &source.to_string_lossy(),
            &destination,
        ],
    )?;
    git(clone.path(), &["checkout", "--detach", head])?;
    git(clone.path(), &["remote", "remove", "origin"])?;
    if pg_worker_core::seat_pool::verify_review_head(clone.path(), head).is_err()
        || !git(clone.path(), &["remote"])?.is_empty()
    {
        return Err(parameter("review clone does not match stamped HEAD"));
    }
    Ok(clone)
}

/// Verify the checkout and the diff binding after a reviewer exits.
pub(crate) fn verify_completion(
    cwd: &Path,
    checkout: Option<&Path>,
    head: &str,
    binding: &Value,
) -> Result<(), &'static str> {
    if let Some(checkout) = checkout {
        let local_dir =
            |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
        if !local_dir(checkout)
            || !local_dir(&checkout.join(".git"))
            || pg_worker_core::seat_pool::verify_review_head(checkout, head).is_err()
        {
            return Err("review checkout is dirty, detached at another head, or unreadable");
        }
    }
    if clean_head(cwd).ok().as_deref() != Some(head)
        || (!binding.is_null() && !binding::matches(checkout.unwrap_or(cwd), head, binding))
    {
        return Err("review diff does not match dispatch");
    }
    Ok(())
}
