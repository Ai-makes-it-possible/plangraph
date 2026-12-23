//! Place the Keeper restart inside the rollout transaction of the Keeper host.
use super::super::{
    binary_dir, executable,
    keeper_activation::{Activation, Release, Settings},
    restart_plan::SystemctlUser,
    state_path,
};
use super::{defer, health_checks::controller_probe, restore::Snapshot, Cycle};
use crate::land::deploy_host::RealSys;
use std::{fs::File, path::Path};

/// How the rollout goes on after the Keeper step.
pub(super) enum Step {
    /// Publish the receipt; a restarted Keeper stays fenced until the file is dropped.
    Publish(Option<File>),
    /// The activation was rolled back and the cycle ends with this result.
    End(Result<Option<String>, String>),
}

impl Cycle<'_> {
    /// The switch and the identity probe, on the Keeper host of a site that turned restarts on.
    fn keeper_switch(&self) -> Result<Option<(&Settings, Vec<String>)>, String> {
        let Some(settings) = self.config.restart_keeper.as_ref() else {
            return Ok(None);
        };
        let config = crate::deploy_manifest::report::config(self.home);
        if !cfg!(target_os = "linux")
            || !crate::deploy_manifest::this_host_roles(&config)?.contains("keeper")
        {
            return Ok(None);
        }
        let repo = &self.config.repo;
        let bin = binary_dir(self.home);
        let whoami = controller_probe(repo, &bin, &[executable("plangraph")], &self.config.whoami)?;
        Ok(Some((settings, whoami)))
    }

    /// The release facts the Keeper step works on.
    fn keeper_release<'b>(&'b self, base: &'b str, whoami: &'b [String]) -> Release<'b> {
        Release {
            repo: &self.config.repo,
            home: self.home,
            state: state_path(self.home),
            base,
            sha: &self.sha,
            installed: binary_dir(self.home).join(executable("plangraph")),
            mirrors: &self.config.checkout_mirrors,
            whoami,
            sys: &RealSys,
            proc: Path::new("/proc"),
        }
    }

    /// Restart the Keeper before the receipt commits the release, or roll the release back.
    pub(super) fn keeper_step(
        &mut self,
        snapshot: &Snapshot,
        base: &str,
        fail: impl FnOnce(&Self, &str),
    ) -> Step {
        let outcome = self.keeper_switch().map(|switch| match switch {
            Some((settings, whoami)) => self
                .keeper_release(base, &whoami)
                .activate(settings, &mut SystemctlUser),
            None => Activation::Unneeded,
        });
        let outcome =
            outcome.unwrap_or_else(|error| Activation::Blocked(format!("BLOCKED keeper: {error}")));
        let held = match outcome {
            Activation::Unneeded => return Step::Publish(None),
            Activation::Restarted(fence) => {
                println!("OK keeper-restart {} runs the installed release", self.sha);
                return Step::Publish(Some(fence));
            }
            Activation::Failed(reason, fence) => {
                fail(self, &reason);
                // The incident is a write, so the fence has to be gone first.
                drop(fence);
                self.report_keeper(base, &reason);
                return Step::End(Err(reason));
            }
            Activation::Busy(reason) => Ok(reason),
            Activation::Blocked(reason) => Err(reason),
        };
        // Nothing was restarted: put the previous release back and try again later.
        let restored = snapshot
            .restore(self.config, self.home)
            .and_then(|()| snapshot.finish());
        if let Err(error) = restored {
            self.finding("rollback", &format!("restore failed: {error}"));
        }
        Step::End(match held {
            Ok(busy) => defer(&busy),
            Err(blocked) => Err(blocked),
        })
    }

    /// After a restore, bring a restarted Keeper back to the restored release.
    pub(super) fn recover_keeper(&self, base: &str) {
        self.with_keeper(base, "keeper-recovery", |release, _| {
            release.recover(&mut SystemctlUser)
        });
    }

    /// File the incident of a restart that did not survive, once per release.
    pub(super) fn report_keeper(&self, base: &str, reason: &str) {
        self.with_keeper(base, "keeper-incident", |release, settings| {
            release.report(settings, reason)
        });
    }

    /// Run one follow-up on the Keeper host and report its failure to the inbox.
    fn with_keeper(
        &self,
        base: &str,
        step: &str,
        action: impl FnOnce(&Release<'_>, &Settings) -> Result<(), String>,
    ) {
        let done = self.keeper_switch().and_then(|switch| match switch {
            Some((settings, whoami)) => action(&self.keeper_release(base, &whoami), settings),
            None => Ok(()),
        });
        if let Err(error) = done {
            self.finding(step, &error);
        }
    }
}
