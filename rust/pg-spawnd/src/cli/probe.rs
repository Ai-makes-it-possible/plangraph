use super::{HostProbe, HostProbeError, Write};

/// Validate a host probe invocation and print one host-bound JSON sample.
pub(super) fn parse_probe(
    args: std::vec::IntoIter<String>,
    out: &mut dyn Write,
    reader: impl FnOnce(&str) -> Result<HostProbe, HostProbeError>,
) -> Result<(), String> {
    let mut json = false;
    let mut host_id = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" if !json => json = true,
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
    let mut result = reader(&id).map_err(|e| e.to_string())?;
    crate::place::enrich_probe(&mut result);
    writeln!(
        out,
        "{}",
        serde_json::to_string(&result).map_err(|e| e.to_string())?
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
