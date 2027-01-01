//! Options shared by filesystem preview and application.
use pg_worker_core::disk_hygiene::{StatedThresholds, Thresholds};
use std::{io, path::PathBuf};

pub(super) struct Options {
    pub repo: PathBuf,
    pub pins: PathBuf,
    pub roots: Vec<PathBuf>,
    pub tmp_root: Option<PathBuf>,
    pub shm_root: Option<PathBuf>,
    pub apply: bool,
    /// Remove run output whose final head is not on an origin ref.
    pub force: bool,
    pub thresholds: StatedThresholds,
    pub cap: u64,
}

impl Options {
    /// Parse the same options regardless of the host's deletion release.
    pub(super) fn parse(args: &[String]) -> io::Result<Self> {
        let (mut repo, mut pins) = (None, None);
        let mut roots = Vec::new();
        let (mut tmp_root, mut shm_root) = (None, None);
        let (mut apply, mut dry, mut force) = (false, false, false);
        let mut thresholds = StatedThresholds::default();
        let mut cap = pg_worker_core::cargo_pool::configured_cap_bytes();
        let mut args = args.iter();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--alarm-free-bytes" | "--cleanup-free-bytes" | "--shared-target-cap-bytes" => {
                    let value: u64 = args
                        .next()
                        .ok_or_else(|| io::Error::other("missing option value"))?
                        .parse()
                        .map_err(io::Error::other)?;
                    match flag.as_str() {
                        "--alarm-free-bytes" => thresholds.alarm_free_bytes = Some(value),
                        "--cleanup-free-bytes" => thresholds.cleanup_free_bytes = Some(value),
                        _ => cap = value,
                    }
                }
                "--apply" => apply = true,
                "--force" => force = true,
                "--dry-run" => dry = true,
                "--repo" | "--root" | "--pins" | "--tmp-root" | "--shm-root" | "--state" => {
                    let value = PathBuf::from(
                        args.next()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| io::Error::other("missing option value"))?,
                    );
                    match flag.as_str() {
                        "--repo" => repo = Some(value),
                        "--root" => roots.push(value),
                        "--pins" => pins = Some(value),
                        "--tmp-root" => tmp_root = Some(value),
                        "--shm-root" => shm_root = Some(value),
                        _ => {}
                    }
                }
                _ => return Err(io::Error::other("unknown option")),
            }
        }
        if force && !apply {
            return Err(io::Error::other("--force needs --apply"));
        }
        if apply && dry {
            return Err(io::Error::other("conflicting --apply --dry-run"));
        }
        let repo = repo.ok_or_else(|| io::Error::other("--repo required"))?;
        if roots.is_empty() {
            return Err(io::Error::other("--root required"));
        }
        let pins = pins.ok_or_else(|| io::Error::other("--pins required"))?;
        thresholds.or(Thresholds::default()).validate()?;
        Ok(Self {
            repo,
            pins,
            roots,
            tmp_root,
            shm_root,
            apply,
            force,
            thresholds,
            cap,
        })
    }
}
