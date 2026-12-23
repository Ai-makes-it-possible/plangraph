//! Provision the managed Git hooks and enforce protected native publishing.
use super::*;

#[cfg(test)]
/// Run a publication fixture with its own home, Cargo and Git inputs.
pub(crate) fn isolate_publication_fixture() -> bool {
    const CHILD: &str = "PG_PUBLICATION_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let home = tempfile::tempdir().unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    pg_worker_core::git_test_support::configure(&mut command, home.path());
    pg_worker_core::git_test_support::configure_publication_build(
        &mut command,
        &home.path().join("cargo"),
        &home.path().join("state"),
    );
    let output = command
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(CHILD, "1")
        .env_remove("PLANGRAPH_HOST_NAME")
        .env_remove("PLANGRAPH_SCRUB_RULES")
        .env_remove("PLANGRAPH_SCRUB_WORDS")
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
    true
}

#[cfg(test)]
/// Supply a protected trailer checker and disposable fake policy executable for publisher tests.
pub(crate) fn install_publication_fixture(repo: &Path, tools: &Path) {
    use pg_worker_core::executable_test_support::write_ready_executable;
    std::fs::create_dir_all(tools).unwrap();
    for (name, bytes) in [
        (
            "tools/ci_commit_gate.py",
            include_bytes!("../../../tools/ci_commit_gate.py").as_slice(),
        ),
        ("tools/ci_commit_exempt.txt", &[][..]),
        ("tools/check_new_code_lang.py", &[][..]),
        ("tools/split/scrub_check.py", &[][..]),
        ("tools/split/manifest.toml", &[][..]),
        ("tools/split/scrub_ci.toml", &[][..]),
        ("tools/hooks/pre-push", &[][..]),
        ("rust/pg-spawnd/Cargo.toml", &[][..]),
        ("rust/pg-policy/Cargo.toml", &[][..]),
    ] {
        let path = repo.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    // A managed writer gets its hook pair at prepare; these stand-ins accept every push.
    let hooks = tools.join("managed-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let version = pg_worker_core::writer_publish::MANAGED_HOOK_VERSION;
    for hook in ["commit-msg", "pre-push"] {
        write_ready_executable(
            hooks.join(hook),
            format!("#!/bin/sh\n# {version}\nexit 0\n"),
        );
    }
    std::fs::write(hooks.join(".managed-version"), version).unwrap();
    pg_worker_core::writer_hooks::set_hooks_path(repo, &hooks).unwrap();
    let policy = tools.join("policy");
    write_ready_executable(&policy, b"#!/bin/sh\nexit 0\n");
    let artifact = serde_json::json!({
        "reason":"compiler-artifact","target":{"name":"pg-policy","kind":["bin"]},"executable":policy,
    });
    write_ready_executable(
        tools.join("cargo"),
        format!("#!/bin/sh\nprintf '%s\\n' '{artifact}'\n"),
    );
}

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
        pg_worker_core::writer_hooks::require(
            &self.cwd,
            &pg_worker_core::writer_hooks::host_registry(),
        )?;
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
        let target = self.prepare_cargo_build(&mut cargo)?;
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
