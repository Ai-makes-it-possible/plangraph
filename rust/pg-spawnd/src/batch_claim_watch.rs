//! Maintain the placed writer's epoch lease from the serving process.
use super::{batch_services::Services, launch_claim};
use pg_worker_core::{
    lockfile,
    run::{
        chain_record::{self, Admission, LandingQueue, Receipt},
        record::valid_run_id,
        record_io::ensure_private_dir,
    },
};
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) struct ClaimWatch {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ClaimWatch {
    /// One daemon maintains leases for admissions in this local run state.
    pub(crate) fn start(state: &Path) -> Option<Self> {
        std::env::var_os("PG_URL")?;
        let directory = state.join("run-lifecycle");
        ensure_private_dir(&directory).ok()?;
        let guard = lockfile::try_lock(&directory.join("batch-claim-watch.lock")).ok()??;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let state = state.to_owned();
        let thread = thread::spawn(move || {
            let _guard = guard;
            while !stopping.load(Ordering::Acquire) {
                for path in crate::records::run_record_paths(&state) {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(run) = path
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|run| run.to_str())
                        .filter(|run| valid_run_id(run))
                    else {
                        continue;
                    };
                    if let Err(error) = maintain(&state, run, &path) {
                        eprintln!("batch claim alarm for {run}: {error}");
                    }
                }
                thread::park_timeout(Duration::from_secs(30));
            }
        });
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ClaimWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // A Keeper request can be in flight when serve shuts down. Its epoch fences the
            // old request, and its owned lock prevents the next daemon from overlapping it.
        }
    }
}

/// Release only on an authoritative landing disposition or an ended run without work.
fn release_reason(
    row: &Value,
    admission: &Receipt<Admission>,
    landing: Option<&Receipt<LandingQueue>>,
) -> Option<&'static str> {
    if let Some(landing) = landing.filter(|landing| {
        landing.common.batch_id == admission.common.batch_id
            && landing.common.items == admission.common.items
            && landing.common.repository == admission.common.repository
    }) {
        match landing.common.state.as_str() {
            "merged" => return Some("landing merged"),
            "refused" => return Some("landing refused"),
            _ => {}
        }
    }
    let work = row["final_head"]
        .as_str()
        .is_some_and(|head| !head.is_empty() && head != admission.detail.base_commit);
    (crate::run_owner_client::settled(row) && !work).then_some("writer ended without a head")
}

/// Reconcile one admission using the same authenticated principal as the launcher.
fn maintain(state: &Path, run: &str, path: &Path) -> Result<(), String> {
    let Some(mut admission) =
        chain_record::read::<Admission>(state, run).map_err(|error| error.to_string())?
    else {
        return Ok(());
    };
    if admission.common.state != "admitted" {
        return Ok(());
    }
    let record = crate::records::read_record_file(path)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    let placed = record["host"].as_str().unwrap_or_default();
    let same_host = admission.detail.computer == placed
        || crate::worker_liveness::registry().is_ok_and(|registry| {
            registry
                .resolve(placed)
                .is_some_and(|entry| entry.id == admission.detail.computer)
        });
    if pg_worker_core::run::review_signal::is_origin_copy(&record) || !same_host {
        return Ok(());
    }
    let repo = record["repo"].as_str().ok_or("writer repository missing")?;
    let service = launch_claim::services(
        admission.common.repository.clone(),
        &admission.common.batch_id,
        admission.detail.base_commit.clone(),
        run,
        repo.into(),
    );
    let items: Vec<_> = admission
        .common
        .items
        .iter()
        .map(|item| item.key.clone())
        .collect();
    let grants = Services::admitted_grants(&admission, &items)?;
    if service.principal()? != admission.detail.claimant {
        return Err(format!(
            "serving Keeper login does not match claimant {}",
            admission.detail.claimant
        ));
    }
    let landing =
        chain_record::read::<LandingQueue>(state, run).map_err(|error| error.to_string())?;
    if let Some(reason) = release_reason(&record, &admission, landing.as_ref()) {
        for grant in &grants {
            service.release(grant)?;
        }
        admission.common.state = "released".into();
        admission.common.reason = Some(reason.into());
        admission.common.time = chrono::Utc::now();
        admission.common.attempt += 1;
        return chain_record::write(state, &admission).map_err(|error| error.to_string());
    }
    service.verify(&items, &grants)
}
