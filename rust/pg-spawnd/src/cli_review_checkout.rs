//! Disposable checkout and headless command permissions for native agy reviews.
use super::{binding, clean_head, git, json, parameter, LaunchSpec, Path, ToolError, Value};
use pg_worker_core::{
    run::supervise::FinishHook,
    work_copies::{Disposable, Owner},
    work_disks::CheckoutKind,
};

/// Keep the checkout alive until the finish hook has checked provenance and
/// prepared any quota fallthrough. Dropping it also cleans up failed launches.
pub(crate) fn isolate(
    launch: &mut LaunchSpec,
    leg: &Value,
    head: Option<&str>,
    run_id: Option<&str>,
) -> Result<Option<Disposable>, ToolError> {
    let Some(head) = head.filter(|_| leg["harness"] == "agy") else {
        return Ok(None);
    };
    let clone = disposable(&launch.cwd, head, run_id)?;
    agy_permissions(launch)?;
    launch.cwd = clone.path().into();
    Ok(Some(clone))
}

/// Reuse a prepared checkout or isolate an ordinary Agy attempt before supervision.
pub(crate) fn use_checkout(
    launch: &mut LaunchSpec,
    leg: &Value,
    head: Option<&str>,
    run_id: Option<&str>,
    prepared: Option<Disposable>,
) -> Result<Option<Disposable>, ToolError> {
    if prepared.is_none() {
        return isolate(launch, leg, head, run_id);
    }
    if leg["harness"] == "agy" {
        agy_permissions(launch)?;
    }
    Ok(prepared)
}

/// Permit agy tools only inside a disposable checkout already owned by this launch.
fn agy_permissions(launch: &mut LaunchSpec) -> Result<(), ToolError> {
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
    Ok(())
}

/// Open a remote-free disposable clone at the exact comparison commit.
pub(crate) fn disposable(
    repo: &Path,
    head: &str,
    run_id: Option<&str>,
) -> Result<Disposable, ToolError> {
    let populate = |checkout: &Path| {
        let source = repo.to_string_lossy();
        let destination = checkout.to_string_lossy();
        let git_error =
            |error: ToolError| std::io::Error::other(error.into_error_data().message.into_owned());
        git(
            repo,
            &[
                "clone",
                "--shared",
                "--no-checkout",
                "--",
                &source,
                &destination,
            ],
        )
        .map_err(git_error)?;
        git(checkout, &["checkout", "--detach", head]).map_err(git_error)?;
        git(checkout, &["remote", "remove", "origin"]).map_err(git_error)?;
        if pg_worker_core::seat_pool::verify_review_head(checkout, head).is_err()
            || !git(checkout, &["remote"]).map_err(git_error)?.is_empty()
        {
            return Err(std::io::Error::other(
                "review clone does not match exact HEAD",
            ));
        }
        Ok(())
    };
    let prefix = "plangraph-agy-review-";
    if let Some(run_id) = run_id {
        Disposable::create(
            repo,
            Owner {
                kind: CheckoutKind::Review,
                run_id: Some(run_id),
                item_keys: &[],
            },
            prefix,
            populate,
        )
    } else {
        Disposable::temporary(prefix, populate)
    }
    .map_err(|error| parameter(error.to_string()))
}

/// Release the clone after terminal provenance checks and after the reviewer group is empty.
pub(crate) fn finish_checkout(hook: FinishHook, checkout: Option<Disposable>) -> FinishHook {
    let Some(checkout) = checkout else {
        return hook;
    };
    hook.with_group_cleanup(move |record| {
        let event = match checkout.close() {
            Err(error) => {
                json!({"event":"review_checkout_cleanup_failed", "reason":error.to_string()})
            }
            Ok(()) if record.get("survivors").is_some() => {
                json!({"event":"review_checkout_reclaimed_after_survivors"})
            }
            Ok(()) => return,
        };
        let _ = record.push_event(event);
    })
}

pub(super) fn verify_completion(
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
