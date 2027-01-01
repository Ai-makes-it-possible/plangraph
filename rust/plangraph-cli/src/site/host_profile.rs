//! `plangraph host-profile check|env|drift PROFILE`: the host profile of
//! `configuration/hosts/<host>.toml` checked, written as a unit environment file, or compared with
//! the drives it names. `PROFILE` is a file path or a registry host id read from the product
//! checkout's `configuration/hosts/`.
use super::config::{expand, SiteConfig};
use super::host_profile_set as set;
use pg_worker_core::host_profile::{Drive, HostProfile};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: plangraph host-profile (check|env|drift|show) PROFILE_FILE_OR_HOST | host-profile propose HOST [--write] [--no-speed] | host-profile set PROFILE DRIVE_PATH [--order N] [--min-free-gb N] [--exclude REASON | --include] [--expect READING]";

/// The profile of `host` in the product checkout, when it has one.
pub fn load_for_host(
    home: &Path,
    cfg: &SiteConfig,
    host: &str,
) -> Result<Option<HostProfile>, String> {
    let path = HostProfile::path_in(&expand(home, &cfg.paths.checkout), host);
    if !path.is_file() {
        return Ok(None);
    }
    HostProfile::load(&path).map(Some)
}

/// Sample configured drives using the same mount checks as host readiness.
pub(crate) fn free_gb(home: &Path) -> impl Fn(&Drive) -> Option<u64> + '_ {
    move |drive| drive.local_free_gb(home)
}

/// Print, validate, or compare a host's profile using the local drive probe.
pub fn run(home: &Path, cfg: &SiteConfig, args: &[String]) -> Result<i32, String> {
    let [action, target, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    if action == "propose" {
        return propose_cli(home, cfg, target, rest);
    }
    if action == "set" {
        return set_cli(home, cfg, args.get(1..).unwrap_or_default());
    }
    let path = profile_path(home, cfg, target);
    let profile = HostProfile::load(&path)?;
    let free = free_gb(home);
    match (action.as_str(), rest) {
        ("check", []) => {
            println!("OK host={} drives={}", profile.host, profile.drives.len());
            Ok(0)
        }
        ("show", []) => {
            let text = std::fs::read_to_string(&path).map_err(|e| e.kind().to_string())?;
            print!("{}", set::show(&text, &profile));
            Ok(0)
        }
        ("env", []) => {
            print!("{}", profile.env_file(&home.to_string_lossy(), 0, &free));
            Ok(0)
        }
        ("drift", []) => {
            let found = profile.drift(&free);
            for drift in &found {
                println!("DRIFT {drift}");
            }
            let rollout = crate::host_sync::host_profile::drift(home, &profile)
                .unwrap_or_else(|error| vec![format!("worker environment readback: {error}")]);
            for drift in &rollout {
                println!("DRIFT {drift}");
            }
            let drift = !found.is_empty() || !rollout.is_empty();
            if !drift {
                println!("OK host={} no drift", profile.host);
            }
            Ok(i32::from(drift))
        }
        _ => Err(USAGE.into()),
    }
}

/// Print the profile proposed from the measured drives of this computer, fastest first; with
/// `--write` create it in the checkout. A profile that exists is never replaced: what differs from
/// the measuring is printed as proposals. `--no-speed` measures nothing that needs a write.
fn propose_cli(home: &Path, cfg: &SiteConfig, host: &str, rest: &[String]) -> Result<i32, String> {
    use pg_worker_core::host_profile::propose::{
        differences, listed_path, measure_local, measure_speeds, propose, Evidence,
    };
    let (mut write, mut speed) = (false, true);
    for flag in rest {
        match flag.as_str() {
            "--write" => write = true,
            "--no-speed" => speed = false,
            _ => return Err(USAGE.into()),
        }
    }
    let path = HostProfile::path_in(&expand(home, &cfg.paths.checkout), host);
    let existing = if path.exists() {
        Some(HostProfile::load(&path)?)
    } else {
        None
    };
    let evidence = if speed {
        Evidence::probing(existing.as_ref())
    } else {
        Evidence::declared(existing.as_ref())
    };
    let mut drives = measure_local(home, evidence);
    if speed {
        let excluded: Vec<PathBuf> = existing
            .iter()
            .flat_map(|profile| &profile.drives)
            .filter(|drive| drive.exclude.is_some())
            .map(|drive| listed_path(&drive.path, home))
            .collect();
        measure_speeds(&mut drives, &|drive| {
            excluded.iter().any(|path| path == drive)
        });
    }
    if let Some(profile) = &existing {
        println!("KEEP {} exists; not replaced", path.display());
        for line in differences(profile, home, &drives) {
            println!("PROPOSE {line}");
        }
        return Ok(0);
    }
    if !write {
        print!("{}", propose(host, home, &drives)?);
        return Ok(0);
    }
    let text = propose(host, home, &drives)?;
    if !pg_worker_core::host_profile::propose::write_proposed(&path, &text)
        .map_err(|e| format!("profile {}: {}", path.display(), e.kind()))?
    {
        println!("KEEP {} exists; not replaced", path.display());
        return Ok(0);
    }
    println!("WROTE {}", path.display());
    Ok(0)
}

/// `host-profile set PROFILE DRIVE [options]`: change one drive and keep the rest of the file.
fn set_cli(home: &Path, cfg: &SiteConfig, args: &[String]) -> Result<i32, String> {
    let [target, drive, rest @ ..] = args else {
        return Err(set::USAGE.into());
    };
    let path = profile_path(home, cfg, target);
    let old = std::fs::read_to_string(&path)
        .map_err(|e| format!("profile {}: {}", path.display(), e.kind()))?;
    let text = set::apply(&old, home, drive, &set::parse_change(rest)?)?;
    if text == old {
        println!("UNCHANGED {}", path.display());
        return Ok(0);
    }
    set::replace(&path, &old, &text)
        .map_err(|e| format!("profile {}: {}", path.display(), e.kind()))?;
    println!("SET {} reading {}", path.display(), set::reading(&text));
    Ok(0)
}

fn profile_path(home: &Path, cfg: &SiteConfig, target: &str) -> PathBuf {
    if Path::new(target).is_file() {
        PathBuf::from(target)
    } else {
        HostProfile::path_in(&expand(home, &cfg.paths.checkout), target)
    }
}
