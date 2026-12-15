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
    /// Preserve raw ref listings and share the same deadline across admission commands.
    pub(super) fn admission_git(
        &self,
        admission: &Admission,
        step: &str,
        args: &[&str],
    ) -> Result<String, String> {
        admission.git(
            step,
            self.command("git").arg("-C").arg(&self.repo).args(args),
        )
    }
    /// Pin `base_ref` at `pin`: the pushed ref when `origin` has exactly that ref, else the
    /// host repository's own exact ref (a lane head never pushed). A ref found in neither
    /// place is refused by name; an unreachable `origin` stays an error.
    pub(super) fn pin_base(&self, admission: &Admission, pin: &str) -> Result<(), String> {
        self.refresh_main(admission)?;
        let remote = self.admission_git(
            admission,
            "look up base on origin",
            &["ls-remote", "origin", &self.base_ref],
        )?;
        if exact_ref(&remote, &self.base_ref).is_some() {
            return self
                .admission_git(
                    admission,
                    "fetch base from origin",
                    &[
                        "fetch",
                        "--no-write-fetch-head",
                        "origin",
                        &format!("+{}:{pin}", self.base_ref),
                    ],
                )
                .map(drop);
        }
        let local = self.admission_git(
            admission,
            "look up local base",
            &[
                "for-each-ref",
                "--format=%(objectname)%09%(refname)",
                &self.base_ref,
            ],
        )?;
        let sha = exact_ref(&local, &self.base_ref).ok_or_else(|| {
            format!(
                "base_ref {} exists neither on origin nor in the host repository",
                self.base_ref
            )
        })?;
        let commit = self.admission_git(
            admission,
            "resolve local base",
            &["rev-parse", "--verify", &format!("{sha}^{{commit}}")],
        )?;
        self.admission_git(
            admission,
            "pin local base",
            &["update-ref", pin, commit.trim_end()],
        )
        .map(drop)
    }

    /// Pin the upstream commit after proving the admitted base contains it.
    pub(super) fn admit_review_main(
        &self,
        admission: &Admission,
        base: &str,
    ) -> Result<(), String> {
        let main = self.admission_git(
            admission,
            "resolve origin/main",
            &["rev-parse", "--verify", ORIGIN_MAIN],
        )?;
        let main = main.trim_end();
        self.admission_git(
            admission,
            "verify upstream ancestry",
            &["merge-base", "--is-ancestor", main, base],
        )
        .map_err(|error| {
            if error.starts_with(TIMEOUT) {
                error
            } else {
                "stale base: pushed ref does not contain origin/main".to_owned()
            }
        })?;
        self.admission_git(
            admission,
            "pin review main",
            &["update-ref", &self.review_main_pin(), main],
        )
        .map(drop)
    }

    /// Pin the admitted base and register its linked checkout before returning the base SHA.
    pub(super) fn prepare_at(&self, expected: Option<&str>) -> Result<String, String> {
        let started = super::commands::read_record(&self.record_path)
            .ok()
            .filter(|record| record["base_admitted"] != true && record["resume_number"].is_null())
            .and_then(|record| record["started"].as_f64());
        let admission = Admission::new(started);
        if !self.base_ref.starts_with("refs/heads/") && !self.base_ref.starts_with("refs/tags/") {
            return Err("base_ref must name a refs/heads/ or refs/tags/ ref".into());
        }
        self.admission_git(
            &admission,
            "validate base ref",
            &["check-ref-format", &self.base_ref],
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
        let base = base.trim_end();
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
