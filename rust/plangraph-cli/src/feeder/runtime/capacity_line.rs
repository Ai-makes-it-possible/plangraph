//! JSON capacity details for feeder decisions.
use super::*;

/// The capacity line of a live decision: why this host admits or refuses. `load1` is null and
/// `load_paced` false when the host reports no load; `writer_limit` is null for a host the
/// policy does not list.
pub(super) fn capacity_line(
    facts: &HostFacts,
    free_ram_bytes: u64,
    policy: &Policy,
    measured: capacity::Measured,
    budget: &capacity::Budget,
    limits: capacity::Limits,
) -> Value {
    let cpu = measured.cpu;
    let pressure_source = match (cpu.psi, facts.cpu_pressure_avg300) {
        (false, _) => "load_fallback",
        (true, Some(_)) => "psi",
        (true, None) => "psi_unreadable",
    };
    json!({
        "host":facts.host, "cpus":cpu.cpus, "load1":cpu.load1, "running_writers":facts.running_writers,
        "free_ram_bytes":free_ram_bytes, "ram_floor_bytes":policy.ram_floor_bytes,
        "wsl_free_ram_bytes":measured.wsl_free_ram_bytes,
        "windows_free_ram_bytes":measured.windows.map(|windows| windows.free_bytes),
        "windows_ram_source":measured.windows.map(|windows| windows.source),
        "windows_ram_floor_bytes":measured.windows.map(|_| policy.windows_ram_floor_bytes),
        "ram_per_writer_bytes":policy.ram_per_run_bytes,
        "slots_by_ram":budget.slots_by_ram, "new_writers_allowed":budget.new_writers_allowed,
        "load_paced":budget.load_paced, "writer_limit":budget.limit,
        "writer_ceiling":limits.writer_ceiling, "place_refusal":budget.refusal,
        "build_queue_depth":limits.build_queue_depth, "build_queue_limit":limits.build_queue_limit,
        "cpu_pressure_avg300":facts.cpu_pressure_avg300,
        "cpu_pressure_max_percent":policy.cpu_pressure_max_percent,
        "cpu_pressure_source":pressure_source,
        "free_disk_bytes":facts.free_disk_bytes,
        "quota_remaining_percent":facts.quota_remaining_percent, "observed_at":facts.observed_at,
    })
}
