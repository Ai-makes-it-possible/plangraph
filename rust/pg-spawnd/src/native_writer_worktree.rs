//! Create a native writer checkout at its admitted base.
use super::{context, output, Host};
use std::fs;
use std::time::{Duration, Instant};

/// Only a moving alpha release line can become admissible after the next timer tick.
fn wait_for_alpha<T>(
    source: &str,
    mut try_base: impl FnMut() -> Result<T, String>,
    mut retry: impl FnMut() -> Result<bool, String>,
) -> Result<T, String> {
    loop {
        match try_base() {
            Err(reason)
                if matches!(source, "refs/heads/alpha" | "refs/heads/alpha-good")
                    && reason.starts_with("stale base:") =>
            {
                if !retry()? {
                    return Err(
                        "alpha_sync_timeout: waiting for origin alpha to contain main".into(),
                    );
                }
            }
            result => return result,
        }
    }
}

impl Host {
    /// Pin the admitted base and register its linked checkout before returning the base SHA.
    pub(super) fn prepare_at(&self, expected: Option<&str>) -> Result<String, String> {
        if !self.base_ref.starts_with("refs/heads/") && !self.base_ref.starts_with("refs/tags/") {
            return Err("base_ref must name a refs/heads/ or refs/tags/ ref".into());
        }
        output(
            self.command("git")
                .arg("-C")
                .arg(&self.repo)
                .args(["check-ref-format", &self.base_ref]),
        )?;
        // Pin the base in a per-run namespace: parallel fetches cannot change this base.
        let pin = self.base_pin();
        let cutoff = Instant::now() + Duration::from_secs(120);
        let source = if expected.is_none() {
            &self.base_ref
        } else {
            ""
        };
        let base = wait_for_alpha(
            source,
            || {
                self.pin_base(&pin)?;
                let base = output(
                    self.command("git")
                        .arg("-C")
                        .arg(&self.repo)
                        .args(["rev-parse", &format!("{pin}^{{commit}}")]),
                )?;
                self.admit_review_main(&base)?;
                Ok(base)
            },
            || {
                if Instant::now() >= cutoff {
                    return Ok(false);
                }
                drop(crate::writer_control::mutation_guard(&self.record_path)?);
                std::thread::sleep(
                    Duration::from_secs(5).min(cutoff.saturating_duration_since(Instant::now())),
                );
                Ok(true)
            },
        )?;
        if expected.is_some_and(|expected| expected != base) {
            return Err("native worktree base differs from the admitted batch base".into());
        }
        self.create_checkout(&base)?;
        Ok(base)
    }

    /// Register a detached checkout at the given commit, including recovery after cleanup.
    pub(super) fn create_checkout(&self, base: &str) -> Result<(), String> {
        fs::create_dir_all(self.cwd.parent().ok_or("worktree parent missing")?)
            .map_err(|e| e.to_string())?;
        {
            let _creation =
                pg_worker_core::worktree::mutation_lock(&self.repo).map_err(|e| e.to_string())?;
            pg_worker_core::work_copies::create(
                &self.repo,
                &self.cwd,
                pg_worker_core::work_copies::Owner {
                    kind: pg_worker_core::work_disks::CheckoutKind::Runs,
                    run_id: Some(&self.run_id),
                    item_keys: &context::item_keys(&self.brief),
                },
                || {
                    output(
                        self.command("git")
                            .arg("-C")
                            .arg(&self.repo)
                            .args(["worktree", "add", "--detach", "--"])
                            .arg(&self.cwd)
                            .arg(base),
                    )
                    .map_err(std::io::Error::other)
                },
            )
            .map_err(|error| error.to_string())?;
        }
        fs::create_dir_all(&self.reviews).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// A writer on the moving alpha line retries, while an explicitly stale lane fails immediately.
#[test]
fn native_writer_base_waits_for_alpha_sync() {
    let mut attempts = 0;
    let result = wait_for_alpha(
        "refs/heads/alpha",
        || {
            attempts += 1;
            if attempts == 1 {
                Err("stale base: pushed ref does not contain origin/main".into())
            } else {
                Ok("updated alpha")
            }
        },
        || Ok(true),
    );
    assert_eq!(result.unwrap(), "updated alpha");
    assert_eq!(attempts, 2);
    assert!(wait_for_alpha::<()>(
        "refs/heads/lane/stale",
        || Err("stale base: pushed ref does not contain origin/main".into()),
        || panic!("other refs do not wait")
    )
    .unwrap_err()
    .starts_with("stale base:"));
}
