use std::{fs, io, path::Path};

/// Parse the percentage of time at least one task was stalled over the given PSI window.
pub fn parse_pressure(text: &str, window: &str) -> Option<f64> {
    text.lines()
        .find_map(|line| line.strip_prefix("some "))?
        .split_whitespace()
        .filter_map(|field| field.split_once('='))
        .find_map(|(key, value)| (key == window).then_some(value))?
        .parse()
        .ok()
        .filter(|pressure| (0.0..=100.0).contains(pressure))
}

/// Read a PSI window. A missing file is unsupported; failed reads and invalid samples are errors.
pub(crate) fn read_pressure(
    proc_root: &Path,
    resource: &str,
    window: &str,
) -> io::Result<Option<f64>> {
    let name = format!("pressure/{resource}");
    match fs::read_to_string(proc_root.join(&name)) {
        Ok(text) => parse_pressure(&text, window).map(Some).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name}: invalid some {window}"),
            )
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{name} unreadable: {error}"),
        )),
    }
}
