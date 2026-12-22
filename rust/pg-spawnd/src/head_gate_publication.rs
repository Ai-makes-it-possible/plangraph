//! Provision the managed Git hooks and enforce protected native publishing.
use super::*;

impl Host {
    /// Push `head` to `target` with its receipt in one push (a lane gets its designated receipt
    /// ref, any other branch is pushed alone). The caller holds the mutation guard.
    pub(super) fn publish_head(&mut self, head: &str, target: &str) -> Result<(), String> {
        // Writer work is done. Host reclamation takes its own exclusive lease.
        self.end_cargo_target(false);
        // Resolve the target on the owning host, outside the Codex .git masks.
        if !cfg!(test)
            || commands::read_record(&self.record_path)
                .is_ok_and(|record| record.get("cargo_build").is_some())
        {
            let pin = self
                .cargo_build()
                .map_err(|error| format!("cargo push preflight: {error}"))?;
            pg_worker_core::disk_runtime::pre_push_cargo(&self.cwd, &pin)
                .map_err(|error| format!("cargo push preflight: {error}"))?;
        }
        self.check_publication(head)?;
        pg_worker_core::fast_check_stamp::push_with_receipt(&self.cwd, head, target, |args| {
            let mut command = self.command("git");
            self.apply_cargo_target(&mut command)?;
            output(
                command
                    .arg("-C")
                    .arg(&self.cwd)
                    .args(args)
                    .env("PLANGRAPH_NATIVE_PUSH_RECORD", "1"),
            )
        })
    }

    /// Require protected publication policy on the outgoing commit before transport.
    pub(super) fn check_publication(&self, head: &str) -> Result<(), String> {
        use pg_worker_core::writer_publish;
        if !writer_publish::is_managed_repository(&self.repo) {
            return Ok(());
        }
        let python = writer_publish::python_interpreter(&self.cwd, Some(self.tool_path.as_ref()))?;
        writer_publish::check(&self.cwd, head, "origin", &python, self.command("cargo"))?;
        if self.git(&["rev-parse", "HEAD"])? != head {
            return Err("writer publication head changed during checks".into());
        }
        Ok(())
    }

    /// Install the current managed pair into the owned worktree before exposing it to the writer.
    pub(super) fn install_writer_hooks(&self) -> Result<(), String> {
        use pg_worker_core::writer_publish;
        if !writer_publish::is_managed_repository(&self.repo) {
            return Ok(());
        }
        let mut cargo = self.command("cargo");
        self.apply_cargo_build(&mut cargo)?;
        let target = self.prepare_turn_target(&self.cargo_build()?)?;
        cargo.current_dir(&self.repo).args([
            "build",
            "--locked",
            "--manifest-path",
            "rust/Cargo.toml",
            "-p",
            "pg-hook",
            "--bin",
            "commit-msg",
        ]);
        let built = pg_worker_core::host_command::capture_with_environment(
            &mut cargo,
            std::time::Duration::from_secs(540),
        )
        .map_err(|error| format!("prepare writer hooks: {error}"))?;
        if !built.status.success() {
            return Err(format!(
                "prepare writer hooks: {}",
                pg_worker_core::redact::redact(&String::from_utf8_lossy(&built.stderr))
            ));
        }
        let executable = target
            .join("debug")
            .join(format!("commit-msg{}", std::env::consts::EXE_SUFFIX));
        output(
            self.command(executable)
                .arg("--install-managed")
                .arg(&self.cwd),
        )?;
        writer_publish::verify_managed_hooks(&self.cwd)
    }
}
