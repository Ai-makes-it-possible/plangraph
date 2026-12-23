//! Install and check the pair of live-render units.

use super::{oversight::configure_units, Mode};
use std::{fs, path::Path};

pub(super) const COMPONENT: &str = "plangraph-render";
const SOURCES: &[(&str, &str)] = &[
    (
        "plangraph-render.service",
        include_str!("../../../deploy/systemd/plangraph-render.service"),
    ),
    (
        "plangraph-render.timer",
        include_str!("../../../deploy/systemd/plangraph-render.timer"),
    ),
];

/// Validate render.env before staging any files. Setup leaves existing drop-ins intact.
pub(super) fn run(home: &Path, mode: Mode) -> (i32, Vec<String>) {
    let mut rows = Vec::new();
    let result = validate(home)
        .and_then(|()| configure_units(home, mode, &mut rows, COMPONENT, SOURCES, None));
    match result {
        Ok(()) if mode == Mode::Check && rows.iter().any(|row| row.ends_with(" drift")) => {
            (1, rows)
        }
        Ok(()) => (0, rows),
        Err(error) => {
            rows.push(format!("{COMPONENT} {error}"));
            (2, rows)
        }
    }
}

/// Report missing required names without exposing their values.
fn validate(home: &Path) -> Result<(), String> {
    let text = fs::read_to_string(home.join(".config/plangraph/render.env"))
        .map_err(|_| "cannot read render.env")?;
    crate::live_page::require(&crate::env::parse(&text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn live_page_setup_dispatch_checks_required_env_before_staging() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        let env = config.join("render.env");
        fs::write(&env, "PLANGRAPH_OUT=/example/out\n").unwrap();
        let dry_run = || super::super::run_selected(home.path(), "", Mode::DryRun, Some(COMPONENT));
        let (status, rows) = dry_run();
        assert_eq!(status, 2);
        assert_eq!(rows, ["plangraph-render PLANGRAPH_LIVE_TREE is not set"]);
        assert!(!home.path().join(".config/systemd").exists());
        fs::write(
            env,
            include_str!("../../../deploy/systemd/render.env.example"),
        )
        .unwrap();
        let (status, rows) = dry_run();
        assert_eq!(status, 0, "{rows:?}");
        assert_eq!(rows.len(), 2);
        assert!(!home.path().join(".config/systemd").exists());
    }
}
