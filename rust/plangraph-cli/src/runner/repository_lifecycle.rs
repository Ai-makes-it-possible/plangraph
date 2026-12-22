//! Install, repair and retire the root-owned listener unit.
use super::{fs, Host};
use std::io::ErrorKind;

impl Host<'_> {
    /// Stop a drifted unit on removal. Require the exact identity before enabling any service.
    pub(super) fn apply(
        &self,
        remove: bool,
        token: &str,
        mut systemctl: impl FnMut(&[&str]) -> Result<(), String>,
    ) -> Result<(), String> {
        let unit = self.installed_unit()?;
        let name = self
            .unit
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("invalid service name")?;
        if remove {
            return self.unregister(unit, name, token, systemctl);
        }
        if unit == Some(false) {
            return Err("existing runner service does not match this configuration".into());
        }
        let registered = self.registered()?;
        self.ensure_prepared()?;
        if registered {
            if self.launcher_needs_repair() {
                if unit.is_some() {
                    systemctl(&["stop", name])?;
                }
                self.prepare(false)?;
            }
        } else {
            if unit.is_some() {
                return Err(
                    "installed runner service has no registration; unregister it before retrying"
                        .into(),
                );
            }
            self.prepare(true)?;
            self.configure(
                &[
                    "--unattended",
                    "--url",
                    &self.url,
                    "--name",
                    &self.runner.label,
                    "--no-default-labels",
                    "--labels",
                    &self.runner.label,
                    "--work",
                    "_work",
                ],
                token,
            )?;
            if !self.registered()? {
                return Err("runner configuration did not persist".into());
            }
        }
        if unit.is_none() {
            crate::atomic::write(&self.unit, self.unit_text.as_bytes())
                .map_err(|e| format!("install runner service: {e}"))?;
        }
        systemctl(&["daemon-reload"])?;
        systemctl(&["enable", "--now", name])
    }

    /// Identify the configured unit by its root-owned path and record any template drift.
    fn installed_unit(&self) -> Result<Option<bool>, String> {
        match fs::symlink_metadata(&self.unit) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Ok(meta) if meta.is_file() => fs::read(&self.unit)
                .map(|body| Some(body == self.unit_text.as_bytes()))
                .map_err(|e| format!("cannot read runner service: {e}")),
            Ok(_) => Err("runner service is not a regular unit file".into()),
            Err(e) => Err(format!("cannot inspect runner service: {e}")),
        }
    }

    /// Retire the local service even when its saved identity cannot authorize remote removal.
    fn unregister(
        &self,
        unit: Option<bool>,
        name: &str,
        token: &str,
        mut systemctl: impl FnMut(&[&str]) -> Result<(), String>,
    ) -> Result<(), String> {
        if unit.is_some() {
            if unit == Some(false) {
                eprintln!(
                    "runner: stopping installed unit despite service template or account drift"
                );
            }
            systemctl(&["disable", "--now", name])?;
        }
        let remote = match self.registered() {
            Ok(true) => self.remove_registration(token),
            Ok(false) if unit.is_some() => Err("no registration at the configured home".into()),
            Ok(false) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(ref error) = remote {
            eprintln!("runner: GitHub enrollment could not be removed: {error}");
        }
        if unit.is_some() {
            fs::remove_file(&self.unit).map_err(|e| format!("remove runner service: {e}"))?;
        }
        systemctl(&["daemon-reload"])?;
        remote.map_err(|e| format!(
                "{e}; local service cleanup completed, verify and remove any remaining GitHub enrollment by runner ID"
            ))
    }

    /// Use a removal credential only for the verified repository and unprivileged account.
    fn remove_registration(&self, token: &str) -> Result<(), String> {
        self.ensure_prepared()?;
        if self.launcher_needs_repair() {
            self.prepare(false)?;
        }
        self.configure(&["remove", "--unattended"], token)
    }
}
