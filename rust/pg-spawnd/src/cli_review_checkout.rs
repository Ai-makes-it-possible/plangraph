//! Disposable checkout and headless command permissions for native agy reviews.
use super::{binding, clean_head, git, json, parameter, LaunchSpec, Path, ToolError, Value};
use pg_worker_core::{
    run::supervise::FinishHook,
    work_copies::{Disposable, Owner},
    work_disks::CheckoutKind,
};

/// Bind a dispatched review to its exact head in a disposable, remote-free checkout.
///
/// The launch runs in the clone while its record retains the source checkout for retries.
pub(crate) fn prepare_checkout(
    launch: &mut LaunchSpec,
    leg: &Value,
    card: &Value,
    metadata: &mut Value,
    pinned_head: Option<&str>,
    run_id: Option<&str>,
) -> Result<Option<Disposable>, ToolError> {
    let agy = leg["harness"] == "agy";
    let head = pinned_head.or_else(|| {
        (agy || crate::muse::is_muse(leg))
            .then(|| metadata["head_sha"].as_str())
            .flatten()
    });
    let Some(head) = head else {
        return Ok(None);
    };
    if !pg_worker_core::lane_delete::valid_sha(head) {
        return Err(parameter("review seat requires a pinned HEAD"));
    }
    let item_key = card["item_key"].as_str().map(str::to_owned);
    let clone = pinned_clone(&launch.cwd, head, run_id, item_key.as_slice())?;
    if agy {
        allow_agy_commands(launch)?;
    }
    launch.cwd = clone.path().into();
    metadata["review_checkout"] = json!(clone.path());
    if let Some(head) = pinned_head {
        metadata["head_sha"] = json!(head);
    }
    Ok(Some(clone))
}

/// Allow headless agy commands only for the isolated checkout with no source add-dir.
fn allow_agy_commands(launch: &mut LaunchSpec) -> Result<(), ToolError> {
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

/// Materialize a pinned review head without an origin remote or a shared worktree.
fn pinned_clone(
    source: &Path,
    head: &str,
    run_id: Option<&str>,
    item_keys: &[String],
) -> Result<Disposable, ToolError> {
    let clone = Disposable::create(
        source,
        Owner {
            kind: CheckoutKind::Review,
            run_id,
            item_keys,
        },
        "plangraph-cli-review-",
        |path| {
            let step = |cwd: &Path, args: &[&str]| {
                git(cwd, args).map_err(|error| {
                    std::io::Error::other(error.into_error_data().message.into_owned())
                })
            };
            step(
                source,
                &[
                    "clone",
                    "--shared",
                    "--no-checkout",
                    "--",
                    &source.to_string_lossy(),
                    &path.to_string_lossy(),
                ],
            )?;
            step(path, &["checkout", "--detach", head])?;
            step(path, &["remote", "remove", "origin"])?;
            Ok(())
        },
    )
    .map_err(|error| parameter(format!("could not create review checkout: {error}")))?;
    if pg_worker_core::seat_pool::verify_review_head(clone.path(), head).is_err()
        || !git(clone.path(), &["remote"])?.is_empty()
    {
        return Err(parameter("review clone does not match stamped HEAD"));
    }
    Ok(clone)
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
