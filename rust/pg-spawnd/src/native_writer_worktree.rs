//! Create a native writer checkout at its admitted base.
use super::{
    base::{exact_ref, ORIGIN_MAIN},
    context, Host,
};

#[path = "native_writer_origin.rs"]
mod origin;
use std::{
    fs, io,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const TIMEOUT: &str = "base_admission_timeout";
const WINDOW: Duration = Duration::from_secs(120);

pub(super) struct Admission(Instant);

impl Admission {
    /// Bound all Git steps together and leave time for the caller to read the terminal receipt.
    pub(super) fn new(started: Option<f64>) -> Self {
        let age = started.filter(|time| time.is_finite()).map_or(0.0, |time| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            (now.as_secs_f64() - time).clamp(0.0, WINDOW.as_secs_f64())
        });
        Self(Instant::now() + WINDOW.saturating_sub(Duration::from_secs_f64(age)))
    }

    /// Reap a stalled process group before reporting which admission step exceeded the budget.
    pub(super) fn git(&self, step: &str, command: &mut Command) -> Result<String, String> {
        let remaining = self.0.saturating_duration_since(Instant::now());
        let expired = || format!("{TIMEOUT}: {step}");
        if remaining.is_zero() {
            return Err(expired());
        }
        let result =
            pg_worker_core::host_command::capture(command, remaining).map_err(|error| {
                if error.kind() == io::ErrorKind::TimedOut {
                    expired()
                } else {
                    format!("{step}: {error}")
                }
            })?;
        if !result.status.success() {
            return Err(format!(
                "command failed ({step}): {}",
                String::from_utf8_lossy(&result.stderr).trim_end()
            ));
        }
        Ok(String::from_utf8_lossy(&result.stdout).into_owned())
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
        self.pin_base(&admission, &pin)?;
        let base = self.admission_git(
            &admission,
            "resolve pinned base",
            &["rev-parse", &format!("{pin}^{{commit}}")],
        )?;
        let base = base.trim_end();
        if expected.is_some_and(|expected| expected != base) {
            return Err("native worktree base differs from the admitted batch base".into());
        }
        self.admit_review_main(&admission, base)?;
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
                    admission
                        .git(
                            "create writer worktree",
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
        Ok(base.into())
    }
}
