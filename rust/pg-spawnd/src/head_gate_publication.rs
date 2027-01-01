//! Provision the managed Git hooks and enforce protected native publishing.
use super::lease_wait::{Locked, Needs};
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
        .env("PLANGRAPH_WORKTREE_MOUNTS", home.path().join("work-drive"))
        .env("GIT_ALLOW_PROTOCOL", "file")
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
    let git_dir = pg_worker_core::git_test_support::command(repo)
        .args(["rev-parse", "--absolute-git-dir"])
        .output()
        .unwrap();
    assert!(git_dir.status.success());
    let hooks =
        Path::new(String::from_utf8(git_dir.stdout).unwrap().trim_end()).join("managed-hooks");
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
    /// A moving shared origin/main gets one fresh preparation after releasing writer control.
    pub(super) fn push_with_publication(&mut self, head: &str, target: &str) -> Result<(), String> {
        let mut attempt = || {
            let mut guard = self.lock_publication()?;
            let _policy = PublicationLeaseScope::enter(&self.record_path, guard.take_policy());
            self.publish_head(head, target)
        };
        match attempt() {
            Err(error)
                if error.contains(pg_worker_core::writer_publish::PROTECTED_BASE_CHANGED) =>
            {
                attempt()
            }
            outcome => outcome,
        }
    }

    /// Free the writer's target and make room for the push build, then take the leases the push
    /// needs and the control lock.
    pub(super) fn lock_publication(&mut self) -> Result<Locked, String> {
        crate::writer_control::stop_requested(&self.record_path)?;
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
        if !pg_worker_core::writer_publish::is_managed_repository(&self.repo) {
            return self.lock_worktree(Needs {
                target: true,
                ..Needs::default()
            });
        }
        let guard = self.lock_managed_hooks()?;
        #[cfg(target_os = "linux")]
        let guard = {
            let mut guard = guard;
            guard.publication = Some(pg_worker_core::writer_publish::NativePreparation::enter(
                &self.cwd,
            )?);
            guard
        };
        Ok(guard)
    }

    /// Push `head` to `target` with its receipt in one push (a lane gets its designated receipt
    /// ref, any other branch is pushed alone). The caller holds `lock_publication`.
    pub(super) fn publish_head(&mut self, head: &str, target: &str) -> Result<(), String> {
        pg_worker_core::writer_hooks::require(
            &self.cwd,
            &pg_worker_core::writer_hooks::host_registry(),
        )?;
        self.check_publication(head)?;
        pg_spawnd::lane_keeper::confirm_single_publication(
            &self.record_path,
            &self.run_id,
            &self.tool_path,
        )?;
        pg_worker_core::fast_check_stamp::push_with_receipt(&self.cwd, head, target, |args| {
            // The lease can end while the remote lookup runs: check it again at the write.
            if is_push(args) {
                pg_spawnd::lane_keeper::confirm_single_publication(
                    &self.record_path,
                    &self.run_id,
                    &self.tool_path,
                )?;
            }
            let mut command = self.command("git");
            self.apply_cargo_target(&mut command)?;
            #[cfg(target_os = "linux")]
            pg_worker_core::writer_publish::export_native_preparation(&self.cwd, &mut command)?;
            output(
                command
                    .arg("-C")
                    .arg(&self.cwd)
                    .args(args)
                    .env("PLANGRAPH_NATIVE_PUSH_RECORD", "1")
                    // The hook runs under the control lock and never waits there.
                    .env(pg_worker_core::cargo_lease_wait::BOUND_ENV, "0"),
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
        writer_publish::check_with(
            &self.cwd,
            head,
            "origin",
            &python,
            self.command("cargo"),
            |root, cargo| self.held_policy_lease(root, cargo),
        )?;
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
        let _guard = self.lock_worktree(Needs {
            target: true,
            ..Needs::default()
        })?;
        let mut cargo = self.command("cargo");
        self.prepare_cargo_build(&mut cargo)?;
        pg_worker_core::writer_hooks::install(&self.repo, &self.cwd, cargo, |installer| {
            self.command(installer)
        })
    }

    /// Upgrade an existing managed pair before the turn snapshots Git configuration.
    pub(super) fn refresh_turn_hooks(&self) -> Result<(), String> {
        use pg_worker_core::{writer_hooks, writer_publish};
        if writer_publish::is_managed_repository(&self.repo)
            && writer_hooks::needs_managed_upgrade(&self.cwd)?
        {
            self.lock_managed_hooks()?;
        }
        Ok(())
    }

    /// Bind an installer invocation to the saved run and its registered physical worktree.
    fn verify_hook_owner(&self) -> Result<(), String> {
        let refusal = "prepare writer hooks: checkout is not owned by this native run";
        let run =
            pg_worker_core::run::record::run_dir(&self.state, &self.run_id).map_err(|_| refusal)?;
        let record = commands::read_record(&self.record_path)?;
        if self.record_path != run.join("record.json")
            || record["run_id"] != self.run_id
            || record["cwd"].as_str().map(Path::new) != Some(&self.cwd)
            || record["repo"].as_str().map(Path::new) != Some(&self.repo)
            || record["overflow_remote"] == true
        {
            return Err(refusal.into());
        }
        pg_worker_core::writer_hooks::verify_native_checkout(
            &self.repo,
            &self.cwd,
            &run.join("worktree"),
            &self.run_id,
            self.merge_other.is_some(),
        )
    }

    /// Build a checked hook installer before taking control, then refresh only this owned worktree.
    fn lock_managed_hooks(&self) -> Result<Locked, String> {
        use pg_worker_core::writer_hooks;
        crate::writer_control::stop_requested(&self.record_path)?;
        #[cfg(test)]
        let fixture = pg_worker_core::writer_publish::publication_git(&self.cwd)
            .args(["rev-parse", "--path-format=absolute", "--git-path", "hooks"])
            .output()
            .is_ok_and(|output| output.stdout.ends_with(b"/managed-hooks\n"));
        #[cfg(not(test))]
        let fixture = false;
        if !fixture {
            self.verify_hook_owner()?;
            writer_hooks::needs_managed_upgrade(&self.cwd)?;
        }
        let pin = self.cargo_build()?;
        self.cargo_slot(&pin)?;
        let lease = self.wait_for_policy_lease()?;
        let installer = if fixture {
            None
        } else {
            let mut cargo = self.command("cargo");
            super::cargo::configure_build(&mut cargo, &pin, &pin.primary)?;
            Some(writer_hooks::PublicationInstaller::stage(
                &self.repo,
                cargo,
                |installer| self.command(installer),
            )?)
        };
        let guard = Locked::new(&self.record_path, lease)?;
        if let Some(installer) = installer {
            self.verify_hook_owner()?;
            installer.refresh(&self.cwd, |installer| self.command(installer))?;
        }
        Ok(guard)
    }
}

/// Whether a git argument list runs `push`, after any leading global options such as
/// `--no-replace-objects` or `-c key=value`.
fn is_push(args: &[&str]) -> bool {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" => {
                rest.next();
            }
            option if option.starts_with('-') => (),
            word => return word == "push",
        }
    }
    false
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use pg_worker_core::git_test_support;
    use std::cell::Cell;

    type Installer = fn(&Host) -> Result<(), String>;
    thread_local! {
        static INSTALLER: Cell<Option<Installer>> = const { Cell::new(None) };
        static FIXTURE_DISK_GB: Cell<u64> = const { Cell::new(native_writer::DISK_FLOOR_GB) };
    }

    /// Use the fixture installer when a test owns this thread.
    pub(super) fn install(host: &Host) -> Option<Result<(), String>> {
        INSTALLER.get().map(|installer| installer(host))
    }

    /// Keep this fixture's disk sample independent of the host.
    pub(in super::super) fn fixture_disk() -> Option<DiskSample> {
        INSTALLER
            .get()
            .map(|_| DiskSample::fixture(FIXTURE_DISK_GB.get()))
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
        FIXTURE_DISK_GB.set(native_writer::DISK_FLOOR_GB);
        result
    }

    /// Read the saved admission while the installer is still running.
    fn observe_admission(host: &Host) -> Result<(), String> {
        let record = commands::read_record(&host.record_path)?;
        assert_eq!(record["base_admitted"], true);
        assert_eq!(
            record["admitted_base_sha"],
            host.git(&["rev-parse", "HEAD"])?
        );
        assert!(record["writer_turns"].is_null());
        Ok(())
    }

    /// Refuse after seeing the early admission receipt.
    fn refuse_after_observing_admission(host: &Host) -> Result<(), String> {
        observe_admission(host)?;
        Err("fixture install stopped after admission".into())
    }

    /// Simulate the installer using the space that was available at admission.
    fn install_with_disk_pressure(host: &Host) -> Result<(), String> {
        observe_admission(host)?;
        FIXTURE_DISK_GB.set(native_writer::DISK_FLOOR_GB - 1);
        Ok(())
    }

    /// The lane push begins with global options; the lease is still confirmed at the write.
    #[test]
    fn a_push_is_found_behind_global_git_options() {
        assert!(is_push(&["push", "--atomic"]));
        assert!(is_push(&[
            "--no-replace-objects",
            "push",
            "--atomic",
            "origin"
        ]));
        assert!(is_push(&["-c", "core.hooksPath=x", "-C", "/tmp", "push"]));
        assert!(!is_push(&["--no-replace-objects", "ls-remote", "origin"]));
        assert!(!is_push(&["-c", "push", "fetch"]));
        assert!(!is_push(&[]));
    }

    /// Native launch refuses post-install disk pressure before starting the first turn.
    #[test]
    fn native_hook_install_rechecks_disk_before_a_turn() {
        let _turn = super::super::test_seam::install(Some(vec!["false".into()]), None);
        let record = run_fixture(install_with_disk_pressure);
        assert_eq!(record["status"], "failed");
        assert!(record["reason"].as_str().unwrap().starts_with("disk_low:"));
        assert_eq!(record["base_admitted"], true);
        assert!(record["writer_turns"].is_null());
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

    /// Batch launch checks space after hooks and retries a refused write with a clean receipt.
    #[cfg(target_os = "linux")]
    #[test]
    fn native_batch_hook_install_rechecks_disk_before_a_turn() {
        use super::super::{batch_steps_actions::tests as batch, test_seam};
        use pg_spawnd::step_runner::StepActions;

        let (temp, run, tools) = batch::fixture();
        let repo = temp.path().join("repo");
        let brief = temp.path().join("brief.md");
        std::fs::write(&brief, "fixture").unwrap();
        let mut host = batch::host(temp.path(), &run, &repo, &tools);
        host.cwd = temp.path().join("worktree");
        let base = host.repo_git(&["rev-parse", "HEAD"]).unwrap();
        let args = batch::args(&run, &repo, &brief, &tools.join("provider"), &base);
        let record = json!({"run_id":host.run_id,"status":"running","host":"fixture",
            "batch_steps_file":args.steps,"reason":"previous hook refusal"});
        host.save(&record).unwrap();
        let mut actions = super::super::batch_steps_actions::Actions::new(
            host,
            record,
            batch::services(temp.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        let _turn = test_seam::install(Some(batch::node("turn_stand_in")), None);
        let claim = actions.claim(&args.items).unwrap();
        INSTALLER.set(Some(install_with_disk_pressure));
        let worktree = actions.worktree(&claim.claim, &base).unwrap();
        let path = run.join("record.json");
        let error = actions.write(&worktree.worktree, "").unwrap_err();
        assert!(error.starts_with("disk_low:"), "{error}");
        let saved = commands::read_record(&path).unwrap();
        assert_eq!(saved["base_admitted"], true);
        assert_eq!(saved["reason"], error);
        assert!(saved["writer_turns"].is_null());
        assert!(!temp.path().join("turn-count").exists());

        FIXTURE_DISK_GB.set(native_writer::DISK_FLOOR_GB);
        INSTALLER.set(Some(observe_admission));
        actions.write(&worktree.worktree, "").unwrap();
        INSTALLER.set(None);
        let saved = commands::read_record(&path).unwrap();
        assert!(saved["reason"].is_null());
        assert_eq!(saved["writer_turns"].as_array().unwrap().len(), 1);
    }
}
