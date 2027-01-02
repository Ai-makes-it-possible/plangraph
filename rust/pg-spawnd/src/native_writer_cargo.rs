//! The native writer's exclusive target and build-mount handoff for checks and push.
use super::{Host, Placement, PIN_ENV};
use pg_worker_core::{cargo_cache, cargo_pool, cargo_run_target};
use std::{path::Path, process::Command, time::Duration};

/// Preserve the pool admission and set both Cargo directories to the selected target.
pub(super) fn configure_build(
    command: &mut Command,
    pin: &Placement,
    target: &Path,
) -> Result<(), String> {
    command.env(
        PIN_ENV,
        serde_json::to_string(pin).map_err(|error| error.to_string())?,
    );
    cargo_pool::configure_writer_slot(command, target);
    Ok(())
}

impl Host {
    /// Take the run's own warm target at the first build entry point and keep it for every later
    /// round and for a resume. No idle pool slot to seed from means a cold start; a target another
    /// process holds is waited for.
    pub(super) fn cargo_slot(&self, pin: &Placement) -> Result<&cargo_pool::SlotLease, String> {
        if let Some(slot) = self.cargo_slot.get() {
            return Ok(slot);
        }
        self.lease_cargo_slot(pin)
    }

    pub(super) fn lease_cargo_slot(
        &self,
        pin: &Placement,
    ) -> Result<&cargo_pool::SlotLease, String> {
        let checkout = self.cwd.canonicalize().map_err(|error| error.to_string())?;
        let pool = cargo_pool::pool_root(&pin.primary).map_err(|error| error.to_string())?;
        let target = cargo_run_target::run_target_path(&pin.primary, &self.run_id)
            .map_err(|error| error.to_string())?;
        for path in [&target, &pool] {
            cargo_cache::require_writer_target(&checkout, Some(path.as_os_str()), path)
                .map_err(|error| error.to_string())?;
            if path.is_symlink() {
                return Err("native writer cargo target is a symlink".into());
            }
        }
        prepare_directory(&checkout, pin, &pin.primary).map_err(|error| {
            format!(
                "cannot prepare primary Cargo target {}: {error}",
                pin.primary.display()
            )
        })?;
        // The pool trim below must find this run's target freshly used, not idle since its last turn.
        cargo_run_target::touch_run_target(&target);
        let mut hygiene = pg_worker_core::disk_hygiene::Report::default();
        if let Err(error) = cargo_pool::enforce_pool(
            &pin.primary,
            cargo_pool::configured_cap_bytes(),
            Some(&self.state),
            true,
            &mut hygiene,
        ) {
            eprintln!(
                "native writer {} could not trim idle Cargo targets: {error}",
                self.run_id
            );
        }
        pin.revalidate().map_err(|error| error.to_string())?;
        // A seed copy may use what is free beyond the start floor.
        let budget = self
            .free()
            .map(|sample| {
                sample
                    .bytes
                    .saturating_sub(super::native_writer::DISK_FLOOR_GB << 30)
            })
            .unwrap_or(0);
        let lease = self
            .wait_for_cargo_lease(
                &target,
                pg_worker_core::cargo_lease_wait::Order::Line,
                || cargo_run_target::acquire_run_target(&pin.primary, &self.run_id, budget),
            )
            .map_err(|error| error.to_string())?;
        eprintln!(
            "native writer {} took its Cargo target {}",
            self.run_id,
            lease.path.display()
        );
        Ok(self.cargo_slot.get_or_init(|| lease))
    }

    /// Ensure the leased directory exists on the host before passing it to a writer sandbox.
    pub(super) fn prepare_turn_target(&self, pin: &Placement) -> Result<&Path, String> {
        let target = &self.cargo_slot(pin)?.path;
        let pool = target
            .parent()
            .ok_or("native writer Cargo pool is missing")?;
        if !pool.symlink_metadata().is_ok_and(|meta| meta.is_dir()) || target.is_symlink() {
            return Err("native writer Cargo pool or target is not a real directory".into());
        }
        prepare_directory(&self.cwd, pin, target).map_err(|error| {
            format!(
                "cannot prepare writer Cargo target {}: {error}",
                target.display()
            )
        })?;
        Ok(target)
    }

    /// Release the lease after writer work and reclaim its target at terminal exit.
    pub(super) fn end_cargo_target(&mut self, terminal: bool) {
        let Some(lease) = self.cargo_slot.take() else {
            return;
        };
        if !terminal {
            cargo_run_target::touch_run_target(&lease.path);
            return;
        }
        match cargo_run_target::reclaim_run_target_for(lease, Some(&self.repo), Some(&self.state)) {
            Ok(true) => {}
            Ok(false) => eprintln!("native writer {} Cargo target still in use", self.run_id),
            Err(error) => eprintln!(
                "native writer {} could not remove its Cargo target: {error}",
                self.run_id
            ),
        }
    }
    /// Apply the writer's target and shared build settings to a direct Cargo command.
    pub(super) fn apply_cargo_build(&self, command: &mut Command) -> Result<(), String> {
        let pin = self.apply_cargo_target(command)?;
        let slot = &self.cargo_slot(&pin)?.path;
        configure_writer_mode(command, &pin, slot)
    }

    /// Configure a direct Cargo command after preparing its reserved slot.
    pub(super) fn prepare_cargo_build(&self, command: &mut Command) -> Result<&Path, String> {
        let pin = self.cargo_build()?;
        let target = self.prepare_turn_target(&pin)?;
        configure_build(command, &pin, target)?;
        configure_writer_mode(command, &pin, target)?;
        Ok(target)
    }

    /// Propagate the reservation so child drivers can configure their own Cargo commands.
    pub(super) fn apply_cargo_target(&self, command: &mut Command) -> Result<Placement, String> {
        let pin = self.cargo_build()?;
        let slot = &self.cargo_slot(&pin)?.path;
        configure_build(command, &pin, slot)?;
        Ok(pin)
    }

    /// Run the format and lint steps from the shared affected plan in the writer's reserved slot.
    pub(super) fn pre_review_lints(&self) -> Result<(), String> {
        if !self.cwd.join("rust/Cargo.toml").is_file()
            || ![
                "tools/ci_select.py",
                pg_worker_core::check_role::CI_POLICY_SOURCE,
            ]
            .iter()
            .any(|path| self.cwd.join(path).is_file())
        {
            return Ok(());
        }
        // A tracked done gate lints these crates inside the head gate that ran just before.
        let gate = pg_spawnd::head_gate::WRITER_GATES;
        if !self
            .git(&["ls-tree", "--name-only", "HEAD", "--", gate])?
            .is_empty()
        {
            return Ok(());
        }
        let base = self.base_pin();
        let paths = self.committed_paths(&base, "HEAD")?;
        let plan = super::output(
            self.command("plangraph")
                .args(["fast-checks", "--plan", "--base", &base, "--files"])
                .args(paths)
                .current_dir(&self.cwd),
        )?;
        run_pre_review_lints(&plan, |command, timeout| {
            let mut lint = self.command("cargo");
            lint.args(command.split_ascii_whitespace())
                .current_dir(&self.cwd);
            self.apply_cargo_build(&mut lint)?;
            let (code, stdout, stderr) = crate::adapter::run_command(lint, timeout)
                .map_err(|error| error.into_error_data().message.into_owned())?;
            if code != 0 {
                return Err(format!(
                    "{command} exited {code}: {}\n{stderr}",
                    String::from_utf8_lossy(&stdout)
                ));
            }
            Ok(())
        })
    }

    /// Construct the owned fast-check command with the writer's admitted build mount.
    pub(super) fn fast_checks_command(&self) -> Result<Command, String> {
        #[cfg(test)]
        if let Some(argv) = &self.fast_checks_stand_in {
            let mut command = self.command(&argv[0]);
            command
                .args(&argv[1..])
                .env(super::review_tests::STAND_IN_MARKER, "1");
            let pin = self.cargo_build()?;
            configure_build(&mut command, &pin, &pin.primary)?;
            return Ok(command);
        }
        let mut command = self.command("plangraph");
        command
            .args([
                "fast-checks",
                "--owned-worktree",
                "--retry-unchanged",
                "--retry-base",
            ])
            .arg(self.base_pin())
            .env("PLANGRAPH_STATE_DIR", &self.state)
            .env("PG_FAST_CHECK_RUN_ID", &self.run_id)
            .env_remove("PG_FAST_CHECK_SLOT_WAIT_S")
            // The checks run under the control lock and never wait there for a lease.
            .env(pg_worker_core::cargo_lease_wait::BOUND_ENV, "0");
        self.apply_cargo_target(&mut command)?;
        Ok(command)
    }
}

/// Run lint steps from the affected plan, leaving the test steps to the check runner.
fn run_pre_review_lints(
    plan: &str,
    mut run: impl FnMut(&str, Duration) -> Result<(), String>,
) -> Result<(), String> {
    for (label, args, budget) in plan.lines().filter_map(|line| {
        let (label, args) = line.split_once(": cargo ")?;
        let verb = label.rsplit_once('/')?.1;
        let seconds = match verb {
            "fmt" => 120,
            // Clippy compiles the selected crates and their dependencies on a cold target.
            "clippy" => 540,
            _ => return None,
        };
        (args.split_ascii_whitespace().next() == Some(verb)).then_some((
            label,
            args,
            Duration::from_secs(seconds),
        ))
    }) {
        run(args, budget).map_err(|error| format!("{label}: {error}"))?;
    }
    Ok(())
}

/// Prepare a Cargo directory without following a replacement mount or overlapping the checkout.
fn prepare_directory(checkout: &Path, pin: &Placement, path: &Path) -> std::io::Result<()> {
    let directory = cargo_cache::require_writer_target(checkout, Some(path.as_os_str()), path)?;
    #[cfg(target_os = "linux")]
    if let Some(mount) = cargo_cache::BuildMount::open(pin)? {
        return mount.directory(path).map(drop);
    }
    #[cfg(not(target_os = "linux"))]
    pin.revalidate()?;
    std::fs::create_dir_all(directory)
}

/// Apply the writer build profile to a configured slot.
fn configure_writer_mode(
    command: &mut Command,
    pin: &Placement,
    target: &Path,
) -> Result<(), String> {
    let running = cargo_pool::busy_slots(&pin.primary).map_err(|error| error.to_string())?;
    pg_worker_core::cargo_caller_env::apply(
        command,
        pg_worker_core::cargo_caller_env::Caller::SpawnerRun,
        &[],
        target,
        running,
    )?;
    pg_worker_core::priority::apply(command, pg_worker_core::priority::Class::BUILD);
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::sandbox_tests::fixture_host;
    use super::*;
    use serde_json::json;
    use std::{fs, path::PathBuf};

    fn target_of(host: &Host, session: Option<&str>) -> PathBuf {
        let turn = host
            .writer_command("codex", session, host.record_path.parent().unwrap())
            .unwrap();
        let (_, target) = turn
            .get_envs()
            .find(|(key, _)| *key == "CARGO_TARGET_DIR")
            .unwrap();
        PathBuf::from(target.unwrap())
    }

    fn pinned(host: &Host, pin: &Placement) {
        fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
        fs::write(&host.record_path, json!({"cargo_build":pin}).to_string()).unwrap();
    }

    /// The writer's report must stay in place without widening the committed lint plan.
    #[test]
    fn pre_review_lint_plan_uses_committed_paths_with_status_present() {
        let dir = tempfile::tempdir().unwrap();
        let (mut host, _, cwd) = fixture_host(&dir);
        let git = |args: &[&str]| {
            super::super::output(pg_worker_core::git_test_support::command(&cwd).args(args))
                .unwrap()
        };
        git(&["update-ref", &host.base_pin(), "HEAD"]);
        fs::create_dir_all(cwd.join("rust/pg-spawnd/src")).unwrap();
        fs::write(cwd.join("rust/pg-spawnd/src/committed change.rs"), "").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "change"]);
        for path in [
            "rust/Cargo.toml",
            "tools/ci_select.py",
            "reviews/status.txt",
        ] {
            fs::create_dir_all(cwd.join(path).parent().unwrap()).unwrap();
            fs::write(cwd.join(path), "").unwrap();
        }
        pg_worker_core::executable_test_support::write_private_executable(
            dir.path().join("plangraph"),
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > plan-args\n",
        );
        host.tool_path = format!("{}:{}", dir.path().display(), host.tool_path);
        host.pre_review_lints().unwrap();
        let args = fs::read_to_string(cwd.join("plan-args")).unwrap();
        assert!(
            args.ends_with("--files\nrust/pg-spawnd/src/committed change.rs\n"),
            "{args}"
        );
        assert!(cwd.join("reviews/status.txt").is_file());

        let gate = cwd.join(pg_spawnd::head_gate::WRITER_GATES);
        fs::create_dir_all(gate.parent().unwrap()).unwrap();
        fs::write(gate, "").unwrap();
        fs::remove_file(cwd.join("plan-args")).unwrap();
        // Only a head that tracks the entry ran its gate.
        host.pre_review_lints().unwrap();
        fs::remove_file(cwd.join("plan-args")).unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "track the gate"]);
        host.pre_review_lints().unwrap();
        assert!(!cwd.join("plan-args").exists());
    }

    #[test]
    fn writer_creates_missing_primary_before_configuring_the_sandbox() {
        let pool = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let pin = Placement::legacy(pool.path().join("cache/cargo-target"));
        pinned(&host, &pin);

        assert!(!pin.primary.exists());
        assert!(target_of(&host, None).is_dir());
        assert!(pin.primary.is_dir());
    }

    /// A retained lease must still produce a writable root for the next Codex sandbox.
    #[test]
    fn writer_recreates_its_missing_target_before_the_second_turn() {
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let target = target_of(&host, None);
        fs::remove_dir_all(&target).unwrap();

        assert_eq!(target_of(&host, Some("session")), target);
        assert!(target.is_dir());
        assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_none());
    }

    #[test]
    fn writer_refuses_before_taking_a_slot_when_the_primary_cannot_be_created() {
        let pool = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let pin = Placement::legacy(pool.path().join("cargo-target"));
        pinned(&host, &pin);
        fs::write(&pin.primary, "occupied").unwrap();

        let Err(error) = host.writer_command("codex", None, host.record_path.parent().unwrap())
        else {
            panic!("an occupied primary must refuse the launch");
        };
        assert!(error.contains("prepare primary Cargo target"), "{error}");
        assert!(error.contains("cargo-target"), "{error}");
        assert!(!cargo_pool::pool_root(&pin.primary).unwrap().exists());
    }

    #[test]
    fn pre_review_cargo_uses_the_shared_build_settings() {
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let settings = pg_worker_core::rust_build::RustBuild::current();
        let expected = settings.incremental_flag();
        let stale = if expected == "1" { "0" } else { "1" };
        let mut lint = Command::new("cargo");
        lint.env("CARGO_INCREMENTAL", stale)
            .env_remove("CARGO_BUILD_JOBS")
            .env_remove("RUST_TEST_THREADS");

        host.apply_cargo_build(&mut lint).unwrap();

        let setting = |name| {
            lint.get_envs()
                .find(|(key, _)| *key == name)
                .and_then(|(_, value)| value)
                .and_then(|value| value.to_str())
        };
        assert_eq!(setting("CARGO_INCREMENTAL"), Some(expected));
        let jobs = settings.jobs(cargo_pool::host_cores(), 1).to_string();
        assert_eq!(setting("CARGO_BUILD_JOBS"), Some(jobs.as_str()));
        assert_eq!(setting("RUST_TEST_THREADS"), Some(jobs.as_str()));
    }

    /// A cold Clippy build gets the build limit and identifies its step if it expires.
    #[test]
    fn pre_review_clippy_uses_the_build_limit_and_labels_a_timeout() {
        let plan = "rust/fmt: cargo fmt -- --check\nrust/clippy: cargo clippy -p fixture\n";
        let err = run_pre_review_lints(plan, |args, timeout| match args {
            "fmt -- --check" => {
                assert_eq!(timeout, Duration::from_secs(120));
                Ok(())
            }
            "clippy -p fixture" => {
                assert_eq!(timeout, Duration::from_secs(540));
                Err("command timed out".into())
            }
            _ => panic!("unexpected lint {args}"),
        })
        .unwrap_err();
        assert_eq!(err, "rust/clippy: command timed out");
    }

    #[test]
    fn two_runs_get_two_targets_for_turns_and_checks_without_waiting() {
        let pool = tempfile::tempdir().unwrap();
        let first_run = tempfile::tempdir().unwrap();
        let second_run = tempfile::tempdir().unwrap();
        let (first, _, _) = fixture_host(&first_run);
        let (mut second, _, _) = fixture_host(&second_run);
        second.run_id = "run-second".into();
        let pin = Placement::legacy(pool.path().join("target"));
        for host in [&first, &second] {
            pinned(host, &pin);
        }
        let a = target_of(&first, None);
        let b = target_of(&second, None);
        assert_ne!(a, b);
        assert!(a.ends_with("run-sandbox") && b.ends_with("run-second"));
        assert_eq!(target_of(&first, Some("session")), a);
        let checks = first.fast_checks_command().unwrap();
        for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
            assert!(checks
                .get_envs()
                .any(|(key, value)| key == name && value == Some(a.as_os_str())));
        }
        assert!(checks
            .get_envs()
            .any(|(key, value)| key == cargo_pool::WRITER_SLOT_ENV && value.is_some()));
        assert!(cargo_cache::try_exclusive_lease(&a).unwrap().is_none());
        drop(first);
        assert!(cargo_cache::try_exclusive_lease(&a).unwrap().is_some());
        assert!(cargo_cache::try_exclusive_lease(&b).unwrap().is_none());
    }

    /// The writer keeps its warm target through a resume and reclaims it at terminal exit.
    #[test]
    fn a_resumed_run_gets_its_old_target_back_and_a_completed_run_removes_it() {
        let pool = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pin = Placement::legacy(pool.path().join("target"));
        let (first, _, _) = fixture_host(&dir);
        pinned(&first, &pin);
        let target = target_of(&first, None);
        fs::write(target.join("compiled"), "warm").unwrap();
        drop(first);
        let again = tempfile::tempdir().unwrap();
        let (mut resumed, _, _) = fixture_host(&again);
        pinned(&resumed, &pin);
        assert_eq!(target_of(&resumed, Some("session")), target);
        assert_eq!(fs::read_to_string(target.join("compiled")).unwrap(), "warm");
        resumed.end_cargo_target(false);
        assert!(
            target.join("compiled").exists(),
            "an unfinished run keeps it"
        );
        assert_eq!(target_of(&resumed, None), target);
        pg_worker_core::disk_runtime::test_support::with_current_process(|| {
            resumed.end_cargo_target(true);
        });
        assert!(!target.exists(), "a completed run removes it");
    }
}
