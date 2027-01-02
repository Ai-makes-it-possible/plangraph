//! A native writer waits for a held Cargo lease and records who holds it. It takes every lease
//! a worktree step needs before `writer-control.lock`, so `writer-stop` is never refused while a
//! lease wait runs.
use super::Host;
use pg_worker_core::{
    cargo_lease_wait::{self, Order},
    lockfile::LockGuard,
    run::lifecycle,
};
use serde_json::{json, Value};
use std::{any::Any, io, path::Path, process::Command, time::Duration};

#[cfg(test)]
thread_local! {
    /// The bound of this test's waits.
    pub(super) static TEST_BOUND: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

fn bound() -> Duration {
    #[cfg(test)]
    if let Some(bound) = TEST_BOUND.get() {
        return bound;
    }
    cargo_lease_wait::bound()
}

/// The leases a worktree step takes: the run's own target, and the shared target of the gate
/// policy build.
#[derive(Clone, Copy, Default)]
pub(super) struct Needs {
    pub(super) target: bool,
    pub(super) policy: bool,
}

/// The control lock of a worktree step, with the shared lease taken for it.
pub(super) struct Locked {
    #[cfg(target_os = "linux")]
    pub(super) publication: Option<pg_worker_core::writer_publish::NativePreparation>,
    _control: LockGuard,
    policy: Option<Box<dyn Any>>,
}

impl Locked {
    /// Take writer control only after the caller has obtained its Cargo leases.
    pub(super) fn new(
        record: &Path,
        policy: pg_worker_core::writer_publish::Lease,
    ) -> Result<Self, String> {
        Ok(Self {
            #[cfg(target_os = "linux")]
            publication: None,
            _control: crate::writer_control::mutation_guard(record)?,
            policy,
        })
    }
    /// Transfer the build lease while keeping the control lock in this guard.
    pub(super) fn take_policy(&mut self) -> pg_worker_core::writer_publish::Lease {
        self.policy.take()
    }
}

impl Host {
    /// Wait for the leases of `needs`, then take the control lock. A stop request ends the wait.
    pub(super) fn lock_worktree(&self, needs: Needs) -> Result<Locked, String> {
        crate::writer_control::stop_requested(&self.record_path)?;
        if needs.target {
            self.cargo_slot(&self.cargo_build()?)?;
        }
        let policy = if needs.policy {
            self.wait_for_policy_lease()?
        } else {
            None
        };
        Locked::new(&self.record_path, policy)
    }

    /// The shared lease of the gate policy build, waited for. Only Linux has a build lease.
    #[cfg(target_os = "linux")]
    pub(super) fn wait_for_policy_lease(&self) -> Result<Option<Box<dyn Any>>, String> {
        let pin = self.cargo_build()?;
        let lease = self
            .wait_for_cargo_lease(&pin.primary, Order::Open, || {
                pg_worker_core::cargo_cache::build_writer_lease(&pin, &pin.primary)
            })
            .map_err(|error| error.to_string())?;
        Ok(Some(Box::new(lease)))
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn wait_for_policy_lease(&self) -> Result<Option<Box<dyn Any>>, String> {
        Ok(None)
    }

    /// Write the last lease wait and the held target into the run record.
    pub(super) fn record_leases(&self, record: &mut Value) {
        if let Some(wait) = self.lease_wait() {
            record["cargo_lease_wait"] = wait;
        }
        if let Some(lease) = self.cargo_slot.get() {
            record["cargo_slot"] = json!({"index": lease.slot_index, "target": lease.path});
        }
    }

    /// The lock of a fast-check run: a local one builds in the run's target, a remote one only
    /// runs the head gates here.
    pub(super) fn lock_fast_checks(&self, local: bool) -> Result<Locked, String> {
        self.lock_worktree(Needs {
            target: local,
            policy: !local && self.gates_need_policy_lease(),
        })
    }

    /// Whether the head gates of this worktree take the shared lease for their policy build.
    pub(super) fn gates_need_policy_lease(&self) -> bool {
        cfg!(target_os = "linux")
            && self.cwd.join("rust/pg-policy/Cargo.toml").is_file()
            && self.cargo_slot.get().is_none()
    }

    /// Supply the pre-acquired publication lease, or take a shared handle without waiting when
    /// the caller retains its worktree lease.
    pub(super) fn held_policy_lease(
        &self,
        root: &Path,
        cargo: &mut Command,
    ) -> Result<pg_worker_core::writer_publish::Lease, String> {
        let policy = super::PublicationLeaseScope::take(&self.record_path);
        #[cfg(target_os = "linux")]
        if root.join("rust/pg-policy/Cargo.toml").is_file() {
            let pin = self.cargo_build()?;
            pg_worker_core::cargo_caller_env::apply(
                cargo,
                pg_worker_core::cargo_caller_env::Caller::Upload,
                &[],
                &pin.primary,
                1,
            )?;
            if policy.is_some() {
                return Ok(policy);
            }
            let lease = pg_worker_core::cargo_cache::build_writer_lease(&pin, &pin.primary)
                .map_err(|error| error.to_string())?;
            return Ok(Some(Box::new(lease)));
        }
        // As `writer_publish::policy_lease`: without a build lease there is nothing to take.
        #[cfg(not(target_os = "linux"))]
        let _ = (root, cargo);
        Ok(policy)
    }

    /// Acquire a lease, waiting while another process holds it. A stop request ends the wait.
    pub(super) fn wait_for_cargo_lease<T>(
        &self,
        target: &Path,
        order: Order,
        acquire: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let mut waited: Option<Value> = None;
        let bound = bound();
        let outcome = cargo_lease_wait::wait_for_lease(target, order, bound, acquire, |holder| {
            crate::writer_control::stop_requested(&self.record_path).map_err(io::Error::other)?;
            // The age in the line grows at every poll; only a change of holder starts a new record.
            let who = |line: &str| {
                line.split(", process running for")
                    .next()
                    .unwrap_or("")
                    .to_owned()
            };
            if waited
                .as_ref()
                .is_none_or(|row| row["holder"].as_str().map(who).as_deref() != Some(&who(holder)))
            {
                eprintln!(
                    "native writer {} waits for a Cargo lease: {holder}",
                    self.run_id
                );
                let since = chrono::Utc::now().to_rfc3339();
                let row = json!({"status":"waiting", "holder":holder, "since":since,
                        "contention_observed":true, "wait_budget_ms":bound.as_millis() as u64});
                self.record_lease_wait(&row);
                waited = Some(row);
            }
            Ok(())
        });
        if let Some(mut row) = waited {
            row["status"] = json!(if outcome.is_ok() {
                "acquired"
            } else {
                "refused"
            });
            row["ended"] = json!(chrono::Utc::now().to_rfc3339());
            self.record_lease_wait(&row);
        }
        outcome
    }

    /// The saved record's latest lease wait, so the next save of the driver's copy keeps it.
    pub(super) fn lease_wait(&self) -> Option<Value> {
        let record = crate::records::read_record_file(&self.record_path).ok()?;
        record.get("cargo_lease_wait").cloned()
    }

    fn record_lease_wait(&self, row: &Value) {
        let Ok(mut record) = crate::records::read_record_file(&self.record_path) else {
            return;
        };
        record["cargo_lease_wait"] = row.clone();
        if let Err(error) = lifecycle::publish(&self.state, &self.record_path, &record) {
            eprintln!(
                "native writer {} could not record its Cargo wait: {error}",
                self.run_id
            );
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::sandbox_tests::fixture_host;
    use super::super::Placement;
    use super::{Needs, TEST_BOUND};
    use pg_worker_core::{cargo_cache, cargo_run_target};
    use serde_json::{json, Value};
    use std::{fs, time::Duration};

    /// Another process's reclaim of the run's target delays the first turn and does not fail it.
    #[test]
    fn a_writer_waits_for_its_held_cargo_target_and_records_the_holder() {
        let pool = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let pin = Placement::legacy(pool.path().join("target"));
        fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
        let started = json!({"run_id":host.run_id, "status":"running", "cargo_build":pin});
        fs::write(&host.record_path, started.to_string()).unwrap();
        let target = cargo_run_target::run_target_path(&pin.primary, &host.run_id).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let held = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
        let record = host.record_path.clone();
        let release = std::thread::spawn(move || {
            for _ in 0..600 {
                let saved: Value = fs::read(&record)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default();
                if saved["cargo_lease_wait"]["status"] == "waiting" {
                    drop(held);
                    return saved["cargo_lease_wait"]["holder"].clone();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            drop(held);
            Value::Null
        });

        let turn = host.writer_command("codex", None, host.record_path.parent().unwrap());

        let holder = release.join().unwrap();
        turn.unwrap_or_else(|error| panic!("{error}"));
        let holder = holder.as_str().unwrap().to_owned();
        let pid = format!("cache lease held (holder pid {}", std::process::id());
        assert!(holder.starts_with(&pid), "{holder}");
        let rest = &holder[pid.len()..];
        assert!(
            rest == ")"
                || rest
                    .strip_prefix(", process running for ")
                    .and_then(|age| age.strip_suffix(" s)"))
                    .is_some_and(|age| age.parse::<u64>().is_ok()),
            "{holder}"
        );
        assert_eq!(host.lease_wait().unwrap()["status"], "acquired");
    }

    /// While the run's target stays held no turn command exists to start, and a stop ends the wait
    /// without leaving a lease behind.
    #[test]
    fn a_stopped_writer_whose_target_stays_held_starts_no_turn_and_keeps_no_lease() {
        let pool = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let pin = Placement::legacy(pool.path().join("target"));
        let directory = host.record_path.parent().unwrap().to_owned();
        fs::create_dir_all(&directory).unwrap();
        let started = json!({"run_id":host.run_id, "status":"running", "cargo_build":pin});
        fs::write(&host.record_path, started.to_string()).unwrap();
        let target = cargo_run_target::run_target_path(&pin.primary, &host.run_id).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let held = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
        let record = host.record_path.clone();
        let stop = std::thread::spawn(move || {
            for _ in 0..600 {
                let saved = fs::read_to_string(&record).unwrap_or_default();
                if saved.contains("\"waiting\"") {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            fs::write(record.with_file_name("landing-stop.json"), "{}").unwrap();
        });

        let turn = host.writer_command("codex", None, &directory);

        stop.join().unwrap();
        let Err(refusal) = turn else {
            panic!("a turn started under a held target");
        };
        assert!(
            refusal.contains(crate::writer_control::STOPPED),
            "{refusal}"
        );
        assert_eq!(host.lease_wait().unwrap()["status"], "refused");
        drop(held);
        assert!(cargo_cache::try_exclusive_lease(&target).unwrap().is_some());
    }

    /// A writer on a held lease, with the record its stop marker sits beside.
    fn held_target() -> (tempfile::TempDir, tempfile::TempDir, super::Host, Placement) {
        let pool = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (host, _, _) = fixture_host(&run);
        let pin = Placement::legacy(pool.path().join("target"));
        fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
        let started = json!({"run_id":host.run_id, "status":"running", "cargo_build":pin});
        fs::write(&host.record_path, started.to_string()).unwrap();
        (pool, run, host, pin)
    }

    /// While a worktree step waits, for the run's target or the shared one, `writer-stop` can take
    /// the control lock, and its marker ends the wait.
    #[test]
    fn the_control_lock_stays_free_while_a_step_waits_and_a_stop_ends_the_wait() {
        for needs in [
            Needs {
                target: true,
                policy: false,
            },
            Needs {
                target: false,
                policy: true,
            },
        ] {
            let (_pool, _run, host, pin) = held_target();
            let path = if needs.target {
                cargo_run_target::run_target_path(&pin.primary, &host.run_id).unwrap()
            } else {
                pin.primary.clone()
            };
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let _held = cargo_cache::try_exclusive_lease(&path).unwrap().unwrap();
            let record = host.record_path.clone();
            let stop = std::thread::spawn(move || {
                for _ in 0..600 {
                    let saved = fs::read_to_string(&record).unwrap_or_default();
                    if saved.contains("\"waiting\"") {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let free = crate::writer_control::mutation_guard(&record).map(drop);
                fs::write(record.with_file_name("landing-stop.json"), "{}").unwrap();
                free
            });

            let locked = host.lock_worktree(needs);

            assert_eq!(stop.join().unwrap(), Ok(()));
            assert_eq!(
                locked.err().as_deref(),
                Some(crate::writer_control::STOPPED)
            );
        }
    }

    /// Port of the launch that kept a local lease failure: a lease that stays held refuses the
    /// turn with a typed result, records the contention and starts no turn.
    #[test]
    fn a_launch_whose_cargo_lease_stays_held_fails_typed_and_starts_no_turn() {
        let (_pool, _run, host, pin) = held_target();
        let target = cargo_run_target::run_target_path(&pin.primary, &host.run_id).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let _held = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
        TEST_BOUND.set(Some(Duration::from_millis(100)));

        let turn = super::super::session::execute(&host, None, "prompt");

        TEST_BOUND.set(None);
        let refusal = turn.unwrap_err();
        assert!(refusal.starts_with("cargo_lease_timeout: "), "{refusal}");
        let holder = format!("holder pid {}", std::process::id());
        assert!(refusal.contains(&holder), "{refusal}");
        let row = host.lease_wait().unwrap();
        assert_eq!(row["status"], "refused");
        assert_eq!(row["contention_observed"], true);
        assert_eq!(row["wait_budget_ms"], 100);
        let log = fs::read_to_string(host.record_path.with_file_name("native.log")).unwrap();
        assert_eq!(log, "");
    }

    /// The whole run of a writer whose target stays held: the Rust successor of the deleted launch
    /// case. It ends with the typed reason and the contention, keeps its item and starts no turn.
    #[test]
    fn a_writer_run_whose_cargo_lease_stays_held_ends_failed_with_the_typed_reason() {
        let (_pool, _run, mut host, pin) = held_target();
        let target = cargo_run_target::run_target_path(&pin.primary, &host.run_id).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        let _held = cargo_cache::try_exclusive_lease(&target).unwrap().unwrap();
        let record = json!({"run_id":host.run_id, "status":"running", "item_key":"project:item",
            "cargo_build":pin, "cwd":host.cwd});
        let repo = host.repo.to_str().unwrap().to_owned();
        let worktree = host.cwd.to_str().unwrap().to_owned();
        // The run itself creates its worktree, from the fetched base.
        for args in [
            ["branch", "-M", "main"].as_slice(),
            &["remote", "add", "origin", &repo],
            &["worktree", "remove", &worktree],
        ] {
            let mut git = pg_worker_core::git_test_support::command(&host.repo);
            assert!(git.args(args).status().unwrap().success());
        }
        TEST_BOUND.set(Some(Duration::from_millis(100)));

        let ended = crate::native_writer::run(&mut host, record, "brief");

        TEST_BOUND.set(None);
        assert_eq!(ended["status"], "failed", "{ended}");
        assert_eq!(ended["exit_code"], 12, "{ended}");
        let reason = ended["reason"].as_str().unwrap();
        assert!(reason.starts_with("cargo_lease_timeout: "), "{ended}");
        assert_eq!(ended["item_key"], "project:item");
        assert_eq!(host.lease_wait().unwrap()["contention_observed"], true);
        // The run ends while preparing its first turn, before there is a turn log.
        assert!(!host.record_path.with_file_name("native.log").exists());
    }
}
