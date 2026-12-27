use super::{HostReading, Request};
use crate::admission::{reading::nonnegative, RunClass};
use std::collections::BTreeSet;

pub(super) struct Headroom {
    pub load_per_core: f64,
    pub description: String,
}

/// Check CPU load and measured pressure independently, including projected CPU demand.
pub(super) fn headroom(
    host: &HostReading,
    request: &Request,
    cpu_closed: &mut BTreeSet<String>,
    demanded_cores: f64,
    reserved_cores: f64,
) -> Result<Headroom, String> {
    let policy = &request.policy;
    let cpus = host.cpus.filter(|&n| n > 0).ok_or("unknown: cores")? as f64;
    if let Some(io) = host.psi_io_avg10 {
        let io = nonnegative(Some(io), "I/O pressure")?;
        if io >= policy.max_psi_io {
            return Err(format!(
                "disk busy: host I/O pressure {io:.2}% >= {:.2}%{}",
                policy.max_psi_io,
                super::volume_name(host.work_drive.as_deref())
            ));
        }
    }
    if let Some(pressure) = host.psi_cpu_avg10 {
        let pressure = nonnegative(Some(pressure), "CPU pressure")?;
        if pressure >= policy.max_psi_cpu {
            return Err(format!(
                "CPU pressure {pressure:.2}% >= {:.2}%",
                policy.max_psi_cpu
            ));
        }
    }
    let used = nonnegative(host.load1, "load1")? / cpus;
    let limit = match request.class {
        RunClass::Writer => policy.writer_load,
        class if class.heavy() => policy.strict_load,
        _ => policy.loose_load,
    };
    let ceiling = host.max_load_per_core.map_or(limit, |cap| limit.min(cap));
    if host
        .max_load_per_core
        .is_some_and(|cap| !cap.is_finite() || cap <= 0.0)
    {
        return Err("unknown: invalid host load limit".into());
    }
    if policy
        .cpu_watermarks
        .closed(request.cpu_closed_hosts.contains(&host.host), used)
    {
        cpu_closed.insert(host.host.clone());
        return Err(format!("CPU closed at load/core {used:.2}"));
    }
    cpu_closed.remove(&host.host);
    let projected = used + (demanded_cores + reserved_cores) / cpus;
    if projected >= ceiling {
        return Err(format!("load/core {projected:.2} >= {ceiling:.2}"));
    }
    Ok(Headroom {
        load_per_core: used,
        description: format!("load/core {projected:.2}"),
    })
}
