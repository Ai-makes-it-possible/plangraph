//! A native writer waits for a held Cargo lease and records who holds it.
use super::Host;
use pg_worker_core::{cargo_lease_wait, run::lifecycle};
use serde_json::{json, Value};
use std::{io, path::Path};

impl Host {
    /// Acquire a lease, waiting while another process holds it. A stop request ends the wait.
    pub(super) fn wait_for_cargo_lease<T>(
        &self,
        target: &Path,
        acquire: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let mut waited: Option<Value> = None;
        let outcome = cargo_lease_wait::wait_for_lease(
            target,
            cargo_lease_wait::LEASE_WAIT,
            acquire,
            |holder| {
                crate::writer_control::stop_requested(&self.record_path)
                    .map_err(io::Error::other)?;
                if waited.as_ref().is_none_or(|row| row["holder"] != holder) {
                    eprintln!(
                        "native writer {} waits for a Cargo lease: {holder}",
                        self.run_id
                    );
                    let since = chrono::Utc::now().to_rfc3339();
                    let row = json!({"status":"waiting", "holder":holder, "since":since});
                    self.record_lease_wait(&row);
                    waited = Some(row);
                }
                Ok(())
            },
        );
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
        assert_eq!(
            holder,
            format!("cache lease held (holder pid {})", std::process::id())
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
}
