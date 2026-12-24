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
    // These stand-ins represent the checked hook pair and accept every push.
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
    assert!(pg_worker_core::git_test_support::command(repo)
        .args(["config", "core.hooksPath"])
        .arg(&hooks)
        .status()
        .unwrap()
        .success());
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

    /// Install the current managed hooks before exposing the owned worktree to the writer.
    pub(super) fn install_writer_hooks(&self) -> Result<(), String> {
        #[cfg(all(test, unix))]
        if let Some(result) = tests::install(self) {
            return result;
        }
        use pg_worker_core::writer_publish;
        if !writer_publish::is_managed_repository(&self.repo) {
            return Ok(());
        }
        let _guard = crate::writer_control::mutation_guard(&self.record_path)?;
        let mut cargo = self.command("cargo");
        self.prepare_cargo_build(&mut cargo)?;
        pg_worker_core::writer_hooks::install(&self.repo, &self.cwd, cargo, |installer| {
            self.command(installer)
        })
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use pg_worker_core::git_test_support;
    use std::cell::Cell;

    type Installer = fn(&Host) -> Result<(), String>;
    thread_local! {
        static INSTALLER: Cell<Option<Installer>> = const { Cell::new(None) };
    }

    /// Use the fixture installer when a test owns this thread.
    pub(super) fn install(host: &Host) -> Option<Result<(), String>> {
        INSTALLER.get().map(|installer| installer(host))
    }

    /// Keep this fixture's disk sample independent of the host.
    pub(in super::super) fn fixture_disk() -> Option<DiskSample> {
        INSTALLER
            .get()
            .map(|_| DiskSample::fixture(native_writer::DISK_FLOOR_GB))
    }

    /// Make a native writer with a local pinned base and a saved initial record.
    fn fixture() -> (tempfile::TempDir, Host, Value) {
        let temp = tempfile::tempdir().unwrap();
        let (mut host, origin, _) = super::super::sandbox_tests::fixture_host(&temp);
        assert!(git_test_support::command(&origin)
            .args(["update-ref", "refs/heads/main", "HEAD"])
            .status()
            .unwrap()
            .success());
        host.repo = temp.path().join("source");
        assert!(git_test_support::command(temp.path())
            .args(["clone", "-q", "-b", "main"])
            .arg(&origin)
            .arg(&host.repo)
            .status()
            .unwrap()
            .success());
        host.cwd = temp.path().join("writer");
        host.record_path = temp.path().join("runs/run-sandbox/record.json");
        let record = json!({"run_id":host.run_id,"repo":host.repo,"cwd":host.cwd,
            "host":"fixture","status":"running","run_kind":"native-codex","role":"implement"});
        host.save(&record).unwrap();
        (temp, host, record)
    }

    /// Run the native lifecycle with the fixture installer.
    fn run_fixture(installer: Installer) -> Value {
        let (_temp, mut host, record) = fixture();
        INSTALLER.set(Some(installer));
        let result = native_writer::run(&mut host, record, "fixture");
        INSTALLER.set(None);
        result
    }

    /// Read the saved admission while the installer is still running.
    fn refuse_after_observing_admission(host: &Host) -> Result<(), String> {
        let record = commands::read_record(&host.record_path)?;
        assert_eq!(record["base_admitted"], true);
        assert_eq!(
            record["admitted_base_sha"],
            host.git(&["rev-parse", "HEAD"])?
        );
        assert!(record["writer_turns"].is_null());
        Err("fixture install stopped after admission".into())
    }

    /// The base and second disk check are published before installation returns.
    #[test]
    fn native_admission_is_saved_while_hooks_install() {
        let record = run_fixture(refuse_after_observing_admission);
        assert_eq!(record["reason"], "fixture install stopped after admission");
    }

    /// Installation failure retains its reason and prevents the first writer turn.
    #[test]
    fn native_hook_install_failure_ends_the_run_before_a_turn() {
        let record = run_fixture(|_| Err("fixture installer failed".into()));
        assert_eq!(record["status"], "failed");
        assert_eq!(record["reason"], "fixture installer failed");
        assert_eq!(record["base_admitted"], true);
        assert!(record["writer_turns"].is_null());
    }

    /// The first batch write uses the admitted worktree and persists an installer refusal.
    #[cfg(target_os = "linux")]
    #[test]
    fn native_batch_hook_failure_keeps_admission_and_starts_no_turn() {
        let (_temp, mut host, mut record) = fixture();
        let base = host.repo_git(&["rev-parse", "refs/heads/main"]).unwrap();
        INSTALLER.set(Some(refuse_after_observing_admission));
        assert_eq!(host.prepare_at(Some(&base)).unwrap(), base);
        host.disk_free()
            .unwrap()
            .require(native_writer::DISK_FLOOR_GB)
            .unwrap();
        record["base_admitted"] = json!(true);
        record["admitted_base_sha"] = json!(base);
        record["batch_steps_file"] = json!("steps.json");
        host.save(&record).unwrap();
        let error = native_writer::batch_turn(&mut host, &mut record, None, "fixture").unwrap_err();
        INSTALLER.set(None);
        assert_eq!(error.1, "fixture install stopped after admission");
        let saved = commands::read_record(&host.record_path).unwrap();
        assert_eq!(saved["reason"], error.1);
        assert_eq!(saved["base_admitted"], true);
        assert!(saved["writer_turns"].is_null());
    }
}
