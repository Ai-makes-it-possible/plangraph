use super::deadline::check_source;
use super::runtime::Options;
use super::{canonical_host, same_host, windows_ram, writer_limit, Env, HostFacts, Policy, Run};
use pg_worker_core::{cargo_pool, fleet_series::valid_host, host_probe, host_profile::HostProfile};
use std::io::Read;
use std::path::Path;

/// What a live sample says about CPU, beside the host facts: the host CPU count, the
/// one-minute load when the host reports one, and whether the kernel keeps a CPU pressure
/// (PSI) file, which then owns CPU saturation instead of load1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Cpu {
    pub cpus: usize,
    pub load1: Option<f64>,
    pub psi: bool,
}

/// Only a missing `pressure/cpu` means "no PSI": a present file that is malformed, or that
/// cannot be opened (permission denied, a non-directory parent), still belongs to a PSI
/// kernel, so load must not pace in its place.
fn psi_present<T>(opened: &std::io::Result<T>) -> bool {
    !matches!(opened, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}
/// Opens a file for the PSI check; tests replace it to inject an open error.
pub(super) type OpenPsi = fn(&Path) -> std::io::Result<std::fs::File>;
pub(super) fn open_psi(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

#[derive(Clone, Copy)]
pub(super) struct Measured {
    pub cpu: Cpu,
    pub wsl_free_ram_bytes: u64,
    pub windows: Option<windows_ram::WindowsRam>,
}

/// Percent of the last five minutes during which at least one task waited for CPU.
fn parse_cpu_pressure(text: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix("some "))?
        .split_whitespace()
        .find_map(|field| field.strip_prefix("avg300="))?
        .parse()
        .ok()
        .filter(|pressure| (0.0..=100.0).contains(pressure))
}

/// Count the kernel's logical CPUs before service affinity and cgroup quota are applied.
#[cfg(target_os = "linux")]
fn host_cpus(proc_root: &Path) -> std::io::Result<usize> {
    let stat = std::fs::read_to_string(proc_root.join("stat"))?;
    let count = stat
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.strip_prefix("cpu"))
        .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .count();
    if count == 0 {
        return Err(std::io::Error::other("no per-CPU rows in proc stat"));
    }
    Ok(count)
}

/// Supply the platform count for non-Linux builds.
#[cfg(not(target_os = "linux"))]
fn host_cpus(_: &Path) -> std::io::Result<usize> {
    std::thread::available_parallelism().map(std::num::NonZeroUsize::get)
}

/// Measure host capacity and retain any Windows probe issue alongside usable Linux facts.
#[allow(clippy::too_many_arguments)]
pub(super) fn sample(
    host: &str,
    disk_root: &Path,
    env: &Env,
    options: &Options,
    policy: &Policy,
    state: &Path,
    now: i64,
) -> Result<(HostFacts, Measured, Option<String>), String> {
    let proc_root = &options.proc;
    let cpus = host_cpus(proc_root).map_err(|e| format!("capacity probe: {e}"))?;
    let ts_ms = u64::try_from(now)
        .map_err(|_| "capacity probe: invalid tick time")?
        .saturating_mul(1000);
    let metrics = host_probe::probe_load_optional_at(host, proc_root, cpus, ts_ms)
        .map_err(|e| format!("capacity probe: {e}"))?;
    let disk =
        |path: &Path| (options.disk_usage)(path).map_err(|e| format!("capacity disk probe: {e}"));
    let mut free_disk_bytes = disk(disk_root)?;
    if let Some(target) = env
        .get("CARGO_TARGET_DIR")
        .map(Path::new)
        .filter(|p| p.exists())
    {
        free_disk_bytes = free_disk_bytes.min(disk(target)?);
    }
    let observed_at = now;
    let wsl_free_ram_bytes = metrics.mem_available_mb.saturating_mul(1024 * 1024);
    let version = std::fs::read_to_string(proc_root.join("version")).unwrap_or_default();
    let mut windows_error = None;
    let windows = if crate::setup::wsl_interop::is_wsl(
        &version,
        env.get("WSL_INTEROP").map(String::as_str),
    ) {
        check_source()?;
        let cached = if let Some(path) = env.get("PLANGRAPH_WINDOWS_RAM_SAMPLE").map(Path::new) {
            windows_ram::read_task_sample(path, observed_at, policy.facts_max_age_seconds)
        } else {
            let live = windows_ram::read_powershell(
                |key| env.get(key).map(Into::into),
                super::deadline::source_deadline(),
            )
            .inspect_err(|why| windows_error = Some(why.clone()));
            check_source()?;
            windows_ram::read_with_cache(
                || live,
                state,
                observed_at,
                policy.facts_max_age_seconds,
                options.dry,
                crate::atomic::write,
            )
        };
        cached
            .inspect_err(|why| {
                windows_error.get_or_insert_with(|| why.clone());
            })
            .ok()
    } else {
        None
    };
    let psi = (options.open_psi)(&proc_root.join("pressure/cpu"));
    let has_psi = psi_present(&psi);
    let cpu_pressure_avg300 = psi.ok().and_then(|mut file| {
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        parse_cpu_pressure(&text)
    });
    let facts = HostFacts {
        host: host.to_owned(),
        free_ram_bytes: windows_ram::effective_free(
            wsl_free_ram_bytes,
            windows.filter(|_| windows_error.is_none()),
            policy.windows_ram_floor_bytes,
        ),
        free_disk_bytes,
        quota_remaining_percent: None,
        cpu_pressure_avg300,
        observed_at,
        running_writers: 0,
        kill_switch: false,
        now: 0,
        fleet: Default::default(),
    };
    let cpu = Cpu {
        cpus: metrics.cpus,
        load1: metrics.load1,
        psi: has_psi,
    };
    Ok((
        facts,
        Measured {
            cpu,
            wsl_free_ram_bytes,
            windows,
        },
        windows_error,
    ))
}

/// The writer budget of one live sample: the slots free RAM allows, the pacing that load adds,
/// and the numbers behind both, so the decision line shows why a host admits or refuses.
/// `limit` is `None` for a host the policy does not list: it has RAM slots but no writers.
#[derive(Debug, PartialEq)]
pub(super) struct Budget {
    pub slots_by_ram: usize,
    pub new_writers_allowed: usize,
    pub load_paced: bool,
    pub limit: Option<usize>,
    pub refusal: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Limits {
    pub writer_ceiling: Option<usize>,
    pub build_queue_depth: usize,
    pub build_queue_limit: Option<usize>,
}

/// Read this host's trusted profile and count current waiters on its build pool.
pub(super) fn live_limits(
    repo: &Path,
    host: &str,
    policy: &Policy,
    runs: &[Run],
) -> Result<Limits, String> {
    let id = canonical_host(host, policy);
    if !valid_host(&id) {
        return Err("invalid capacity profile host".into());
    }
    let path = repo.join("configuration/hosts").join(format!("{id}.toml"));
    let profile = match std::fs::read_to_string(path) {
        Ok(data) => {
            let profile = HostProfile::parse(&data)?;
            if profile.host != id {
                return Err("capacity profile host mismatch".into());
            }
            Some(profile)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("capacity profile unreadable: {}", error.kind())),
    };
    let build_queue_depth = runs
        .iter()
        .filter(|run| {
            waiting_for_build(run)
                && same_host(
                    run.capacity_wait["host"].as_str().unwrap_or(&run.host),
                    host,
                    policy,
                )
        })
        .count();
    Ok(Limits {
        writer_ceiling: profile
            .as_ref()
            .and_then(HostProfile::writer_limit)
            .map(|n| n as usize),
        build_queue_depth,
        build_queue_limit: Some(
            profile
                .and_then(|p| p.pool_slots)
                .map_or_else(cargo_pool::slot_limit, |n| n as usize),
        ),
    })
}

/// Count live demand for a build lease, excluding review, disk, and CI waits.
fn waiting_for_build(run: &Run) -> bool {
    run.writer()
        && run.writer_place_released
        && matches!(
            run.capacity_wait["phase"].as_str(),
            Some("cargo" | "fast-checks" | "pre-review-checks")
        )
        && run.capacity_wait["reason"].as_str().is_some_and(|reason| {
            reason.starts_with("fast_checks_busy")
                || matches!(
                    reason,
                    "cargo pool slots are busy"
                        | "cargo lease unavailable"
                        | "CargoLeaseTimeout"
                        | "cache lease held"
                )
                || reason.contains("cargo_lease_timeout")
                || reason.contains("the run's cargo target is held by another process")
        })
}

/// Hosts admit by free RAM (D-5122): new writer slots = (free RAM - floor) / RAM per writer.
/// Load never refuses; a host without a PSI file whose load1 is at or above its cpu count
/// only starts one new writer per tick, so builds already running get room first.
/// A listed host uses its policy cap bounded by its profile ceiling. A full build queue or low disk pauses launches.
pub(super) fn apply(
    facts: &mut HostFacts,
    policy: &mut Policy,
    cpu: Cpu,
    limits: Limits,
) -> Result<Budget, String> {
    if facts.host.is_empty()
        || cpu.cpus == 0
        || cpu
            .load1
            .is_some_and(|load| !load.is_finite() || load < 0.0)
    {
        return Err("invalid live host capacity".into());
    }
    facts.free_ram_bytes = facts.free_ram_bytes.saturating_sub(policy.ram_floor_bytes);
    let slots_by_ram = usize::try_from(
        facts
            .free_ram_bytes
            .checked_div(policy.ram_per_run_bytes)
            .unwrap_or(0),
    )
    .unwrap_or(usize::MAX);
    let load_paced = !cpu.psi && cpu.load1.is_some_and(|load| load >= cpu.cpus as f64);
    let cap =
        writer_limit(&facts.host, policy).map(|cap| cap.min(limits.writer_ceiling.unwrap_or(cap)));
    let refusal = cap.and_then(|cap| {
        if facts.free_disk_bytes < policy.disk_floor_bytes {
            Some("no_writer_place: work_disk")
        } else if limits
            .build_queue_limit
            .is_some_and(|limit| limits.build_queue_depth >= limit)
        {
            Some("no_writer_place: build_queue_full")
        } else if facts.running_writers >= cap && limits.writer_ceiling == Some(cap) {
            Some("no_writer_place: host_profile_ceiling")
        } else if slots_by_ram == 0 {
            Some("no_writer_place: memory")
        } else {
            None
        }
    });
    let paced_slots = if load_paced {
        slots_by_ram.min(1)
    } else {
        slots_by_ram
    };
    let new_writers_allowed = cap.filter(|_| refusal.is_none()).map_or(0, |cap| {
        paced_slots.min(cap.saturating_sub(facts.running_writers))
    });
    let limit = cap.map(|cap| cap.min(facts.running_writers.saturating_add(new_writers_allowed)));
    if let Some(limit) = limit {
        policy.max_writers.insert(facts.host.clone(), limit);
    }
    Ok(Budget {
        slots_by_ram,
        new_writers_allowed,
        load_paced,
        limit,
        refusal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    /// A host profile can lower the writer cap and is named only when its ceiling binds.
    #[test]
    fn live_capacity_never_exceeds_the_policy_cap() {
        for (writer_ceiling, running_writers, expected, refusal) in [
            (None, 1, 3_usize, None),
            (Some(9), 1, 3, None),
            (Some(2), 1, 2, None),
            (Some(0), 1, 0, Some("no_writer_place: host_profile_ceiling")),
            (None, 3, 3, None),
            (Some(9), 3, 3, None),
            (Some(2), 2, 2, Some("no_writer_place: host_profile_ceiling")),
        ] {
            let mut policy = Policy::default();
            policy.max_writers.insert("fixture-writer".into(), 3);
            let mut facts: HostFacts = serde_json::from_value(serde_json::json!({
                "host": "fixture-writer", "running_writers": running_writers,
                "free_ram_bytes": 35_000_000_000u64,
                "free_disk_bytes": 20_000_000_000u64, "observed_at": 1000
            }))
            .unwrap();
            let budget = apply(
                &mut facts,
                &mut policy,
                Cpu {
                    cpus: 12,
                    load1: None,
                    psi: true,
                },
                Limits {
                    writer_ceiling,
                    ..Limits::default()
                },
            )
            .unwrap();
            assert_eq!(budget.slots_by_ram, 8);
            assert_eq!(
                budget.new_writers_allowed,
                expected.saturating_sub(running_writers)
            );
            assert_eq!(budget.limit, Some(expected));
            assert_eq!(budget.refusal, refusal);
            assert_eq!(writer_limit(&facts.host, &policy), Some(expected));
        }
    }

    #[test]
    fn only_a_missing_pressure_file_means_no_psi() {
        assert!(!psi_present::<()>(&Err(ErrorKind::NotFound.into())));
        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidData,
            ErrorKind::NotADirectory,
            ErrorKind::Other,
        ] {
            assert!(psi_present::<()>(&Err(Error::from(kind))), "{kind:?}");
        }
        assert!(psi_present(&Ok(())));
    }

    #[test]
    fn psi_text_gives_some_avg300_and_other_text_gives_none() {
        let text =
            "some avg10=63.12 avg60=65.26 avg300=70.15 total=21880727490\nfull avg300=0.00\n";
        assert_eq!(parse_cpu_pressure(text), Some(70.15));
        for bad in [
            "",
            "full avg300=3.0",
            "some avg10=1.0",
            "some avg300=NaN",
            "some avg300=101",
        ] {
            assert_eq!(parse_cpu_pressure(bad), None);
        }
    }
}
