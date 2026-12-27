use super::{HostProbe, HostProbeError, Write};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
pub(super) use pg_worker_core::host_probe::ProbeVolumes;
use std::path::Path;

/// Validate a host probe invocation and print one host-bound JSON sample.
pub(super) fn parse_probe(
    args: std::vec::IntoIter<String>,
    out: &mut dyn Write,
    reader: impl FnOnce(&str, ProbeVolumes<'_>) -> Result<HostProbe, HostProbeError>,
) -> Result<(), String> {
    let mut json = false;
    let mut host_id = None;
    let mut checkout = None;
    let mut resources_only = false;
    let mut seat_work_root = false;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" if !json => json = true,
            "--resources-only" if !resources_only && !seat_work_root && checkout.is_none() => {
                resources_only = true;
            }
            "--seat-work-root" if !seat_work_root && !resources_only && checkout.is_none() => {
                seat_work_root = true;
            }
            "--work-cwd" if !resources_only && !seat_work_root && checkout.is_none() => {
                checkout = args
                    .next()
                    .filter(|value| value.len() <= 8192)
                    .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
                    .and_then(|value| String::from_utf8(value).ok())
                    .filter(|value| !value.is_empty());
                if checkout.is_none() {
                    return Err("missing or invalid --work-cwd".into());
                }
            }
            "--host-id" if host_id.is_none() => {
                let value = args.next().ok_or("missing or invalid --host-id")?;
                if value.starts_with('-') {
                    return Err("missing or invalid --host-id".into());
                }
                host_id = Some(value);
            }
            _ => return Err("unknown or duplicate flag".into()),
        }
    }
    let id = host_id
        .filter(|s| {
            (1..=32).contains(&s.len())
                && s.as_bytes()[0].is_ascii_lowercase()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        .ok_or("missing or invalid --host-id")?;
    if !json {
        return Err("missing --json".into());
    }
    let volumes = if resources_only {
        ProbeVolumes::ResourcesOnly
    } else if seat_work_root {
        ProbeVolumes::SeatWorkRoot
    } else {
        checkout
            .as_deref()
            .map_or(ProbeVolumes::Configured, |path| {
                ProbeVolumes::Checkout(Path::new(path))
            })
    };
    let result = reader(&id, volumes).map_err(|e| e.to_string())?;
    writeln!(
        out,
        "{}",
        serde_json::to_string(&result).map_err(|e| e.to_string())?
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
