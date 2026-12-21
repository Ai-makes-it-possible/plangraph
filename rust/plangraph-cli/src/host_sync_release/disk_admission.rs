//! Free finished caches once when build admission measures insufficient headroom.
use pg_worker_core::disk_hygiene::Report;
use std::io;

/// Retry placement against fresh disk measurements after the shared reaper completes.
pub(super) fn admit_with_reclaim<T>(
    mut sample: impl FnMut() -> io::Result<T>,
    reclaim: impl FnOnce() -> io::Result<Report>,
) -> io::Result<T> {
    match sample() {
        Err(error) if error.kind() == io::ErrorKind::StorageFull => {}
        result => return result,
    }
    let cleanup = match reclaim() {
        Ok(report) => {
            let (would_remove, removed): (Vec<_>, Vec<_>) = report
                .actions
                .into_iter()
                .partition(|action| action.starts_with("would remove "));
            serde_json::json!({
                "freed_bytes": report.freed_bytes,
                "removed": removed,
                "would_remove": would_remove,
                "kept": report.skipped,
                "error": report.error,
            })
        }
        Err(error) => serde_json::json!({"freed_bytes": 0, "cleanup_error": error.to_string()}),
    };
    match sample() {
        Ok(placement) => {
            eprintln!("release disk reclaim {cleanup}");
            Ok(placement)
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{error}; release disk reclaim {cleanup}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Exercise recovery, persistent low space, cleanup failure and unrelated refusals.
    #[test]
    fn disk_admission_reclaims_once_and_uses_fresh_measurement() {
        for (first_error, recovers, cleanup_fails, calls) in [
            (None, false, false, (1, 0)),
            (Some(io::ErrorKind::StorageFull), true, false, (2, 1)),
            (Some(io::ErrorKind::StorageFull), false, false, (2, 1)),
            (Some(io::ErrorKind::StorageFull), false, true, (2, 1)),
            (Some(io::ErrorKind::InvalidInput), false, false, (1, 0)),
        ] {
            let samples = Cell::new(0);
            let cleanups = Cell::new(0);
            let result = admit_with_reclaim(
                || {
                    samples.set(samples.get() + 1);
                    if let Some(kind) = first_error {
                        if samples.get() == 1 || !recovers {
                            return Err(io::Error::new(
                                kind,
                                format!("disk sample {}", samples.get()),
                            ));
                        }
                    }
                    Ok("selected mount")
                },
                || {
                    cleanups.set(cleanups.get() + 1);
                    if cleanup_fails {
                        Err(io::Error::other("inventory unavailable"))
                    } else {
                        Ok(Report {
                            freed_bytes: 4096,
                            actions: vec![
                                "removed finished/target".into(),
                                "would remove hand-writer/target".into(),
                            ],
                            skipped: vec!["busy/target: live run".into()],
                            error: Some("process inventory unavailable".into()),
                            ..Report::default()
                        })
                    }
                },
            );
            assert_eq!((samples.get(), cleanups.get()), calls);
            if let (Some(kind), false) = (first_error, recovers) {
                let error = result.unwrap_err();
                assert_eq!(error.kind(), kind);
                let message = error.to_string();
                assert!(
                    message.contains(&format!("disk sample {}", calls.0)),
                    "{message}"
                );
                if cleanup_fails {
                    assert!(message.contains("inventory unavailable"), "{message}");
                } else if calls.1 == 1 {
                    for text in ["4096", "finished/target", "busy/target"] {
                        assert!(message.contains(text), "{message}");
                    }
                    let (_, cleanup) = message.split_once("; release disk reclaim ").unwrap();
                    let cleanup: serde_json::Value = serde_json::from_str(cleanup).unwrap();
                    assert_eq!(cleanup["error"], "process inventory unavailable");
                    assert_eq!(
                        cleanup["removed"],
                        serde_json::json!(["removed finished/target"])
                    );
                    assert_eq!(
                        cleanup["would_remove"],
                        serde_json::json!(["would remove hand-writer/target"])
                    );
                }
            } else {
                assert_eq!(result.unwrap(), "selected mount");
            }
        }
    }
}
