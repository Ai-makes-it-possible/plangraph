use pg_worker_core::run::supervise::FinishHook;
use std::{collections::BTreeMap, path::Path};

/// Reclaim only the adapter-owned Cargo target, leaving launch inputs and shared caches intact.
pub(crate) fn finishing(
    state: &Path,
    run_id: &str,
    env: &BTreeMap<String, String>,
    hook: FinishHook,
) -> FinishHook {
    #[cfg(unix)]
    if let Some(target) = private_target(state, run_id, env) {
        use pg_worker_core::run::{record::RunRecord, supervise::ReapedAttempt};
        let cleanup = move |record: &mut RunRecord, survivors, reaped: Option<&ReapedAttempt>| {
            let reason = if survivors {
                Some("survivors")
            } else {
                let repo = record
                    .get("repo")
                    .and_then(serde_json::Value::as_str)
                    .map(Path::new);
                match target.reclaim(repo, reaped) {
                    Ok(true) => None,
                    Ok(false) => Some("leased_or_changed"),
                    Err(_) => Some("guard_or_removal_failed"),
                }
            };
            if let Some(reason) = reason {
                let _ = record.push_event(serde_json::json!({
                    "event": "review_cargo_cleanup_skipped",
                    "reason": reason,
                }));
            }
            reason.is_none()
        };
        let finish_cleanup = cleanup.clone();
        return hook
            .before_terminal(move |record, reaped| {
                let survivors = record
                    .get("survivors")
                    .is_some_and(|value| !value.is_null());
                finish_cleanup(record, survivors, reaped);
            })
            .with_survivor_cleanup(move |record, reaped| {
                if cleanup(record, false, reaped) {
                    let _ = record.push_event(serde_json::json!({
                        "event": "review_cargo_reclaimed_after_survivors",
                    }));
                }
            });
    }
    #[cfg(not(unix))]
    let _ = (state, run_id, env);
    hook
}

/// Capture the adapter's original target from the environment supplied to the launched child.
#[cfg(unix)]
fn private_target(
    state: &Path,
    run_id: &str,
    env: &BTreeMap<String, String>,
) -> Option<pg_worker_core::cargo_cache::ReviewCargoTarget> {
    let scratch = Path::new(env.get("CLAUDE_CODE_TMPDIR")?);
    let target = Path::new(env.get("CARGO_TARGET_DIR")?);
    pg_worker_core::cargo_cache::ReviewCargoTarget::capture(state, run_id, scratch, target)
}
