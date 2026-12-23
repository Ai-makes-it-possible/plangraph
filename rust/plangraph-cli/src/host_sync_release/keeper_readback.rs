//! Prove that the restarted Keeper runs the installed release and answers.
use super::{keeper_quiet, Release, Settings, Unit};
use pg_worker_core::host_command;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

impl Release<'_> {
    /// Poll the restarted service until it passes its readback or the wait ends.
    pub(super) fn wait_ready(&self, settings: &Settings, before: &Unit) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(settings.ready_wait_secs);
        loop {
            match self.verify(before) {
                Ok(()) => return Ok(()),
                Err(reason) if Instant::now() >= deadline => return Err(reason),
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    /// Prove one new, stable service runs the installed file and answers live.
    fn verify(&self, before: &Unit) -> Result<(), String> {
        let unit = self.unit()?.ok_or("the Keeper is not running")?;
        if unit.invocation == before.invocation {
            return Err("the Keeper was not restarted".into());
        }
        // A manual restart resets the counter; anything else counted since is a crash loop.
        if unit.restarts != 0 && unit.restarts != before.restarts {
            return Err(format!(
                "systemd restarted the Keeper {} times",
                unit.restarts
            ));
        }
        if !same_file(&self.executable(unit.pid), &self.installed) {
            return Err("the running executable is not the installed file".into());
        }
        if !keeper_quiet::marker(&keeper_quiet::directory(&self.state))
            .is_some_and(|marker| marker.pid == unit.pid)
        {
            return Err("the new Keeper has not published its quiet guard".into());
        }
        self.live(self.whoami)?;
        let snapshot: Vec<String> = self
            .whoami
            .iter()
            .map(|word| match word.as_str() {
                "whoami" => "snapshot".into(),
                _ => word.clone(),
            })
            .collect();
        self.live(&snapshot)?;
        let after = self
            .unit()?
            .ok_or("the Keeper stopped during its readback")?;
        if after.pid != unit.pid || after.invocation != unit.invocation {
            return Err("the Keeper restarted again during its readback".into());
        }
        Ok(())
    }

    /// Run one Keeper read; the client reports a fallback to a local copy on standard error.
    fn live(&self, argv: &[String]) -> Result<(), String> {
        let mut command = Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(self.repo)
            .stdin(Stdio::null());
        let output = host_command::capture_with_stdout_limit(
            &mut command,
            Duration::from_secs(30),
            256 * 1024 * 1024,
        )
        .map_err(|error| format!("{}: {error}", argv[0]))?;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err(format!(
                "{} gave no live answer: {}",
                argv[0],
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }
}

/// Whether the running program is the installed file itself.
fn same_file(running: &Path, installed: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(running)
            .ok()
            .zip(fs::metadata(installed).ok())
            .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = (running, installed);
        false
    }
}
