//! Observe rollout prerequisites and describe the effects that require a live cycle.
use super::super::{unit_plan, unit_preconditions, ReleaseStamp};
use super::{atomic, cycle_lock, git, health_checks, redact, BuildRelease, Cycle};
use crate::land::deploy_host::RealSys;
use std::{
    fmt::Display,
    fs,
    fs::File,
    io,
    path::{Path, PathBuf},
};

impl Cycle<'_> {
    /// In preview mode inspect lock availability without creating state or holding the lock.
    pub(super) fn lock(&self, dir: &Path, name: &str) -> Result<(bool, Option<File>), String> {
        let path = dir.join(name);
        if self.dry_run {
            if dir.try_exists().map_err(|error| error.to_string())? && !dir.is_dir() {
                return Err(format!("{} is not a directory", dir.display()));
            }
            let available = atomic::lock_available(&path).map_err(|error| error.to_string())?;
            self.trace(
                "CHECK lock",
                format!("{} available = {available}", path.display()),
            );
            if available {
                self.trace(
                    "PLAN lock",
                    format!("ensure {} and acquire {name}", dir.display()),
                );
            }
            return Ok((available, None));
        }
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        let file = cycle_lock(&path)?;
        Ok((file.is_some(), file))
    }

    /// Print the result of an observation or a deferred effect in a preview.
    pub(super) fn trace(&self, step: &str, detail: impl Display) {
        if self.dry_run {
            println!("DRY-RUN {step} {detail}");
        }
    }

    /// Report the post-activation work without updating registered checkouts.
    pub(super) fn preview_finish(&self) {
        if !self.config.checkout_mirrors.is_empty() || !self.config.checkout_search_dirs.is_empty()
        {
            self.trace(
                "PLAN checkout-mirrors",
                "advance clean registered checkouts and report drift",
            );
        }
        self.trace(
            "PLAN controller-programs",
            "verify the installed plangraph and pg-spawnd digests and the probe path",
        );
        self.trace(
            "PLAN freshness",
            format!("verify HEAD and refreshed origin/main match {}", self.sha),
        );
        self.trace("PLAN clear-findings", &self.config.host);
    }

    /// Verify the release source and show the activation steps with their concrete inputs.
    pub(super) fn preview_install(
        &self,
        base: &str,
        pending: &Path,
        bin: &Path,
        source: Option<&BuildRelease<'_>>,
        receipt: &Path,
        prior_good: bool,
    ) -> Result<(), String> {
        let config = self.config;
        let candidate = super::super::rollout_handoff::has_candidate(&config.repo, &self.sha)
            .map_err(|error| error.to_string())?;
        let mut hook_install = "install candidate hooks before advancing the checkout".to_owned();
        let install = if let Some(source) = source {
            self.trace(
                "OK build-host-release",
                format!(
                    "verified release {} from {} with checksums for {:?}",
                    source.receipt.activated_head(),
                    source.bin.display(),
                    source.receipt.binaries.keys().collect::<Vec<_>>()
                ),
            );
            if !candidate
                && super::super::claude_hooks::needs_local_build(
                    &config.repo,
                    &self.sha,
                    self.home,
                    source,
                )
                .map_err(|error| error.to_string())?
            {
                let (cargo, target) = self.local_build_target("hook build")?;
                hook_install = format!(
                    "build candidate hooks with {} and target {} before advancing the checkout",
                    cargo.display(),
                    target.display()
                );
            }
            format!("copy verified binaries to {}", bin.display())
        } else if super::super::ready_set::receives(self.home).map_err(|error| error.to_string())? {
            self.trace(
                "PLAN release-set",
                format!(
                    "fetch and verify the set of {} from {}; no compiler runs",
                    self.sha, config.canary
                ),
            );
            hook_install = "install hooks from the received set".to_owned();
            format!("copy the received binaries to {}", bin.display())
        } else {
            self.trace(
                "OK build-host-release",
                "no matching release; select local Cargo fallback",
            );
            let (cargo, target) = self.local_build_target("local fallback")?;
            format!(
                "use {} and target {}; resolve marked binaries from candidate Cargo metadata and install to {} (Keeper backup = {})",
                cargo.display(), target.display(), bin.display(), config.with_keeper_backup
            )
        };
        self.trace(
            "PLAN snapshot",
            format!(
                "save {base}, release stamp, installed binaries and affected units to {}",
                pending.display()
            ),
        );
        self.trace("PLAN install-hooks", hook_install);
        self.trace(
            "PLAN advance",
            format!(
                "git merge --ff-only {} in {}",
                self.sha,
                config.repo.display()
            ),
        );
        self.trace("PLAN install", install);
        self.trace(
            "PLAN projections",
            "refresh generated host registry projections if configured",
        );
        let release = ReleaseStamp::from_revision(&config.repo, &self.sha)
            .map_err(|error| error.to_string())?;
        let generated = super::super::publication::telemetry_settings(
            &config.repo,
            &release,
            self.home,
            crate::setup::Mode::DryRun,
            None,
        )
        .map_err(|error| error.to_string())?;
        for name in &generated {
            self.trace("PLAN refresh-settings", format!("prepare {name}"));
        }
        if candidate {
            self.trace(
                "PLAN install-units",
                "candidate planning and hook verification require staged artifacts",
            );
        } else {
            for action in
                preview_units(&config.repo, &release, self.home, &config.units, &generated)
                    .map_err(|error| error.to_string())?
            {
                self.trace("PLAN install-units", action);
            }
        }
        self.trace(
            "PLAN readback",
            format!(
                "verify {} checkout, stamp, installed binary checksums and unit states",
                self.sha
            ),
        );
        self.trace(
            "PLAN binary-health",
            format!("probe candidate binaries in {}", bin.display()),
        );
        self.trace(
            "PLAN keeper-whoami",
            format!(
                "{} in {}",
                redact::redact(&format!("{:?}", config.whoami)),
                config.repo.display()
            ),
        );
        let route = health_checks::research_route(&config.spawn);
        self.trace(
            "PLAN dry-run-spawn",
            format!(
                "{} in {}",
                redact::redact(&format!("{:?}", route.as_ref().unwrap_or(&config.spawn))),
                config.repo.display()
            ),
        );
        self.trace(
            "PLAN failed-units-after",
            "compare the baseline and exclusions, then rerun eligible units once within one 30-second observation window",
        );
        self.trace(
            "PLAN publish-receipt",
            format!("write {} to {}", self.sha, receipt.display()),
        );
        self.trace(
            "PLAN finish",
            format!("remove {} and the snapshot copies", pending.display()),
        );
        self.preview_finish();
        self.trace(
            "PLAN rollback on failure",
            format!(
                "restore from {} and record a finding for {}",
                pending.display(),
                config.host
            ),
        );
        if prior_good {
            self.trace(
                "PLAN record failed health cycle",
                format!(
                    "write {}.pending on the first cycle and fence and request a revert in {} on the second",
                    self.sha, config.github_repo,
                ),
            );
        }
        Ok(())
    }

    /// Preflight the Cargo executable and pinned target used by a local build.
    fn local_build_target(&self, purpose: &str) -> Result<(PathBuf, PathBuf), String> {
        let cargo = super::super::cargo_path(self.home, std::env::var_os("PATH").as_deref());
        if !super::super::is_executable(&cargo) {
            return Err(format!(
                "{purpose} Cargo is unavailable at {}",
                cargo.display()
            ));
        }
        let repo = &self.config.repo;
        let target = match super::super::build::target(repo) {
            Ok((_, target)) => {
                self.trace("OK cargo-target", target.display());
                target
            }
            #[cfg(target_os = "linux")]
            Err(error) if pg_worker_core::work_disks::has_measured_shortage(&error) => {
                let configured =
                    super::super::explicit_target(repo).map_err(|error| error.to_string())?;
                self.trace(
                    "PLAN disk reclaim",
                    format!(
                        "{purpose} measured {error}. Live admission will reclaim finished targets, remeasure and validate {} before building.",
                        configured.display()
                    ),
                );
                configured
            }
            Err(error) => return Err(error.to_string()),
        };
        Ok((cargo, target))
    }
}

/// Read the remote tip without updating the checkout's tracking ref or object store.
pub(super) fn remote_tip(repo: &Path) -> Result<String, String> {
    let reference = "refs/heads/main";
    let result = git(repo, &["ls-remote", "--exit-code", "origin", reference])
        .map_err(|error| error.to_string())?;
    // Git also advertises refs whose names end in the requested pattern.
    let mut exact = result
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter_map(|(sha, name)| (name == reference).then_some(sha));
    match (exact.next(), exact.next()) {
        (Some(sha), None) if super::super::object_id(sha) => Ok(sha.to_owned()),
        _ => Err("origin/main has no full revision".into()),
    }
}

/// Report the pinned candidate's file changes and manager actions without applying them.
fn preview_units(
    repo: &Path,
    release: &ReleaseStamp,
    home: &Path,
    explicit: &[String],
    generated: &[&str],
) -> io::Result<Vec<String>> {
    let plan =
        unit_plan::prepare_with_settings(repo, release, home, explicit, &RealSys, None, generated)?;
    let mut actions = Vec::new();
    for path in &plan.retired {
        actions.push(format!("disarm and remove retired {}", path.display()));
    }
    for path in plan.writes.keys() {
        actions.push(format!("copy committed unit to {}", path.display()));
    }
    if plan.reload() {
        actions.push("systemctl --user daemon-reload".into());
    }
    for (unit, disarm) in &plan.disarm {
        actions.push(format!(
            "systemctl --user {} (owner_hold)",
            disarm.args(unit).join(" ")
        ));
    }
    for target in plan.activate {
        if target.resume.is_some() {
            let timer = target.companion_timer.as_deref().unwrap_or(&target.unit);
            actions.push(format!("restore host-sync timer enablement for {timer}"));
        }
        let unit = target.unit;
        actions.push(format!(
            "enable {unit} if disabled and start --no-block if inactive and enabled"
        ));
    }
    for (family, records) in plan.records {
        if let Some(reason) = records
            .values()
            .filter_map(|row| row.skipped.as_deref())
            .find(|reason| unit_preconditions::withheld(reason))
        {
            actions.push(format!("skip {family}: {reason}"));
        }
    }
    Ok(actions)
}
