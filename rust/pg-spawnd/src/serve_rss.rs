//! Sample the serving instance and let its user service manager replace it once idle.
use pg_worker_core::{
    run::spawnd_rss::{Instance, Sample, DEFAULT_CAP_BYTES, RESTART_FILE, SAMPLE_FILE},
    run::{record_io::atomic_write_private_in_existing_dir, supervisor::Supervisor},
};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock, RwLockReadGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const INTERVAL: Duration = Duration::from_secs(30);

pub(crate) struct Watch {
    state: PathBuf,
    born: Instant,
    cap_bytes: u64,
    enabled: bool,
    restarting: RwLock<bool>,
    sample: Mutex<Option<Sample>>,
}

impl Watch {
    /// Load per-service settings. Only an explicit "on" opts into replacement.
    pub(super) fn from_env(state: &Path) -> Result<Self, String> {
        let cap = parse_cap(std::env::var_os("PG_SPAWND_RSS_CAP_BYTES").as_deref())?;
        let enabled = std::env::var("PG_SPAWND_RSS_RESTART").as_deref() == Ok("on");
        Ok(Self::new(state, cap, enabled))
    }

    /// Initialize the gate before the server can admit a request.
    pub(crate) fn new(state: &Path, cap_bytes: u64, enabled: bool) -> Self {
        Self {
            state: state.to_owned(),
            born: Instant::now(),
            cap_bytes,
            enabled,
            restarting: RwLock::new(false),
            sample: Mutex::new(None),
        }
    }

    /// Hold admission until the operation has finished all of its state changes.
    pub(crate) fn enter(&self) -> Option<RwLockReadGuard<'_, bool>> {
        let guard = self.restarting.try_read().ok()?;
        (!*guard).then_some(guard)
    }

    /// Retrieve the observation from this server alone.
    fn sample(&self) -> Option<Sample> {
        self.sample.lock().ok()?.clone()
    }

    /// Wait for a recorded, idle replacement request. Systemd restarts on the serve error exit.
    pub(super) async fn watch(self: Arc<Self>, supervisor: Arc<Supervisor>) -> Result<(), String> {
        let mut timer = tokio::time::interval(INTERVAL);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            timer.tick().await;
            let watch = self.clone();
            let supervisor = supervisor.clone();
            match tokio::task::spawn_blocking(move || watch.tick(&supervisor)).await {
                Ok(true) => {
                    return Err(
                        "RSS cap exceeded while idle; handing replacement to service manager"
                            .into(),
                    );
                }
                Ok(false) => {}
                Err(error) => eprintln!("pg-spawnd RSS watch unavailable: {error}"),
            }
        }
    }

    /// Measure, then check real supervisor and durable ownership while admission is closed.
    fn tick(&self, supervisor: &Supervisor) -> bool {
        let proc_root = Path::new("/proc");
        let instance = Instance::read(proc_root, std::process::id());
        let rss_bytes = instance.as_ref().and_then(|id| id.rss_bytes(proc_root));
        let mut sample = Sample {
            instance,
            source: rss_bytes.map(|_| "proc_status_vmrss".into()),
            rss_bytes,
            cap_bytes: self.cap_bytes,
            restart_enabled: self.enabled,
            observed_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            serve_elapsed_seconds: self.born.elapsed().as_secs(),
            action: String::new(),
        };
        let requested = self.check_restart(
            &mut sample,
            || supervisor.is_idle() && crate::records::idle_for_restart(&self.state),
            |id| manager_can_replace(proc_root, id),
        );
        match self.publish(SAMPLE_FILE, &sample) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("pg-spawnd RSS health: {error}");
            }
            _ => {}
        }
        if let Ok(mut last) = self.sample.lock() {
            *last = Some(sample);
        }
        requested
    }

    /// Leave the admission gate closed only after recording an authorized replacement.
    pub(crate) fn check_restart(
        &self,
        sample: &mut Sample,
        idle: impl FnOnce() -> bool,
        managed: impl FnOnce(&Instance) -> bool,
    ) -> bool {
        sample.action = self.decide_restart(sample, idle, managed).into();
        sample.action == "restart_requested"
    }

    /// Serialize the idle decision with admission and preserve its proof through replacement.
    fn decide_restart(
        &self,
        sample: &Sample,
        idle: impl FnOnce() -> bool,
        managed: impl FnOnce(&Instance) -> bool,
    ) -> &'static str {
        let (Some(instance), Some(_)) = (&sample.instance, sample.rss_bytes) else {
            return "unavailable";
        };
        if !sample.over_cap() {
            return "within_cap";
        }
        if !self.enabled {
            return "restart_disabled";
        }
        let Ok(mut gate) = self.restarting.try_write() else {
            return "busy";
        };
        if *gate || !idle() {
            return "busy";
        }
        if !managed(instance) {
            return "restart_manager_unverified";
        }
        let mut receipt = sample.clone();
        receipt.action = "restart_requested".into();
        if let Err(error) = self.publish(RESTART_FILE, &receipt) {
            eprintln!("pg-spawnd RSS restart receipt: {error}");
            return "restart_receipt_failed";
        }
        *gate = true;
        "restart_requested"
    }

    /// Atomically publish a private sample in the existing state directory.
    fn publish(&self, name: &str, sample: &Sample) -> std::io::Result<()> {
        atomic_write_private_in_existing_dir(&self.state.join(name), &serde_json::to_vec(sample)?)
    }
}

/// Use the default cap when unset and reject settings below the same floor.
fn parse_cap(value: Option<&OsStr>) -> Result<u64, String> {
    match value {
        None => Ok(DEFAULT_CAP_BYTES),
        Some(value) => value
            .to_str()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|cap| *cap >= DEFAULT_CAP_BYTES)
            .ok_or_else(|| format!("PG_SPAWND_RSS_CAP_BYTES must be at least {DEFAULT_CAP_BYTES}")),
    }
}

/// Check the exact instance is managed before exiting only this process.
fn manager_can_replace(proc_root: &Path, instance: &Instance) -> bool {
    const UNIT: &str = "pg-spawnd-serve.service";
    let mut command = std::process::Command::new("systemctl");
    command.args([
        "--user",
        "show",
        "--all",
        "--property=MainPID,Restart,RestartPreventExitStatus,SuccessExitStatus",
        "--",
        UNIT,
    ]);
    pg_worker_core::host_command::output(&mut command, Duration::from_secs(5))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|show| manager_matches(&show, instance.pid))
        && Instance::read(proc_root, instance.pid).as_ref() == Some(instance)
}

/// Require the exact MainPID and a policy that restarts a failed daemon exit.
fn manager_matches(show: &str, pid: u32) -> bool {
    let property = |name| {
        show.lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    };
    property("MainPID").and_then(|pid| pid.parse::<u32>().ok()) == Some(pid)
        && matches!(property("Restart"), Some("always" | "on-failure"))
        && property("RestartPreventExitStatus") == Some("")
        && property("SuccessExitStatus") == Some("")
}

/// Render health for the serving instance, with no process sample for standalone calls.
pub(crate) fn health(
    state: &std::path::Path,
    runs: Option<&crate::runs::Runs>,
    watch: Option<&Watch>,
) -> rmcp::model::CallToolResult {
    let (total, running) = runs
        .map(|runs| runs.health_counts(state))
        .unwrap_or_default();
    let rss = watch.and_then(Watch::sample);
    let payload = serde_json::json!({
        "status": "healthy",
        "daemon": "pg-spawnd",
        "spawner_version": concat!("pg-spawnd ", env!("CARGO_PKG_VERSION")),
        "placement": "off",
        "runner_jobs_total": total,
        "active_jobs_count": running,
        "catalog_models_count": 0,
        "gateway_default_url": "",
        "rss": rss,
        "rss_over_cap": rss.as_ref().is_some_and(Sample::over_cap)
    });
    rmcp::model::CallToolResult::success(vec![rmcp::model::ContentBlock::text(payload.to_string())])
}

#[cfg(test)]
#[path = "serve_rss_tests.rs"]
pub(crate) mod tests;
