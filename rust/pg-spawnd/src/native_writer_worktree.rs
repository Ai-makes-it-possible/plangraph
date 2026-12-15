//! Create a native writer checkout at its admitted base.
use super::{context, output, Host};
use std::fs;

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
        self.pin_base(&pin)?;
        let base = output(
            self.command("git")
                .arg("-C")
                .arg(&self.repo)
                .args(["rev-parse", &format!("{pin}^{{commit}}")]),
        )?;
        if expected.is_some_and(|expected| expected != base) {
            return Err("native worktree base differs from the admitted batch base".into());
        }
        self.admit_review_main(&base)?;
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
