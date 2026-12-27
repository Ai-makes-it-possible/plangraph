//! Resolve the selected host's checkout directory and inspect legacy locations.
use pg_worker_core::work_copies::{self, local_host, project_usage, Owner, Registry, WorkCopy};
use pg_worker_core::work_disks::{self, CheckoutKind};
use plangraph_cli::site::config::{expand, SiteConfig};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

const USAGE: &str = "usage: plangraph work-root --project ID --kind runs|clones|trains|review | --host-run PROJECT | --outside DIRECTORY... | --copies | --reconcile | --usage | --attach REPO PATH REV | --detach REPO PATH";

/// Print or manage a checkout on the host that runs this command.
pub(crate) fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok(outside) => i32::from(outside),
        Err(error) => {
            eprintln!("plangraph work-root: {error}");
            2
        }
    }
}

/// Dispatch a work-root operation and report whether an inventory found drift.
fn execute(args: &[String]) -> Result<bool, String> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let selected = || work_disks::required_work_root().map_err(|error| error.to_string());
    match args.as_slice() {
        ["--copies"] => {
            print_copies(registry()?.list().map_err(|error| error.to_string())?)?;
            Ok(false)
        }
        ["--usage"] => {
            let rows = registry()?.list().map_err(|error| error.to_string())?;
            for row in project_usage(&rows) {
                println!(
                    "{}",
                    serde_json::to_string(&row).map_err(|error| error.to_string())?
                );
            }
            Ok(false)
        }
        ["--reconcile"] => {
            let host = local_host().map_err(|error| error.to_string())?;
            let roots: Vec<_> = work_disks::configured_roots().collect();
            if roots.is_empty() {
                return Err("no host work roots configured".into());
            }
            let changes = registry()?
                .reconcile(&host, &roots)
                .map_err(|error| error.to_string())?;
            let drift = !changes.is_empty();
            print_copies(changes)?;
            Ok(drift)
        }
        ["--attach", repo, path, revision] => {
            let path = std::path::Path::new(path);
            work_copies::attach(
                std::path::Path::new(repo),
                path,
                revision,
                Owner {
                    kind: CheckoutKind::Runs,
                    run_id: path.file_name().and_then(std::ffi::OsStr::to_str),
                    item_keys: &[],
                },
            )
            .map_err(|error| error.to_string())?;
            Ok(false)
        }
        ["--detach", repo, path] => {
            work_copies::detach(std::path::Path::new(repo), std::path::Path::new(path))
                .map_err(|error| error.to_string())?;
            Ok(false)
        }
        ["--project", project, "--kind", kind] => {
            let kind = CheckoutKind::parse(kind).ok_or(USAGE)?;
            print_root(&selected()?, project, kind)?;
            Ok(false)
        }
        ["--host-run", project] => {
            if let Some((root, free)) = host_run_root()? {
                let path = work_disks::prepare_project_root(&root, project, CheckoutKind::Runs)
                    .map_err(|error| error.to_string())?;
                println!(
                    "{}",
                    pg_worker_core::workspace_launch::git_worktree_path(&path).display()
                );
                #[cfg(unix)]
                if std::env::var_os("PLANGRAPH_HOST_RUN_WORK_SPACE").is_some() {
                    use std::os::unix::fs::MetadataExt;
                    let same_volume = root
                        .metadata()
                        .ok()
                        .zip(path.metadata().ok())
                        .is_some_and(|(root, path)| root.dev() == path.dev());
                    if same_volume {
                        println!("{free}");
                    }
                }
                #[cfg(not(unix))]
                let _ = free;
            }
            Ok(false)
        }
        ["--outside", dirs @ ..] if !dirs.is_empty() => {
            let dirs: Vec<_> = dirs.iter().map(PathBuf::from).collect();
            let roots: Vec<_> = work_disks::configured_roots().collect();
            if roots.is_empty() {
                return Err("no host work roots configured".into());
            }
            let outside =
                work_disks::outside_work_roots(&roots, &dirs).map_err(|error| error.to_string())?;
            for path in &outside {
                println!("{}", path.display());
            }
            Ok(!outside.is_empty())
        }
        _ => Err(USAGE.into()),
    }
}

/// Resolve the destination's own profile. An unconfigured host prints no path.
fn host_run_root() -> Result<Option<(PathBuf, u64)>, String> {
    use pg_worker_core::hosts::{HostRegistry, HostsError};

    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .ok_or("home directory unavailable")?;
    let cfg = SiteConfig::load(&home)?;
    let registry = match HostRegistry::load(&expand(&home, &cfg.paths.hosts)) {
        Ok(registry) => registry,
        Err(HostsError::Io(error)) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("host registry: {error}")),
    };
    let host = registry.self_host();
    let Some(profile) = plangraph_cli::site::host_profile::load_for_host(&home, &cfg, &host.id)?
    else {
        return Ok(None);
    };
    if profile.host != host.id {
        return Err("local host profile id differs from the host registry".into());
    }
    work_disks::profile_worktree_disk(&profile, &home)
        .map(|disk| disk.map(|(root, space)| (root, space.free)))
        .map_err(|error| error.to_string())
}

/// Prepare and print the checkout parent using the spelling Git expects.
fn print_root(root: &Path, project: &str, kind: CheckoutKind) -> Result<(), String> {
    let root =
        work_disks::prepare_project_root(root, project, kind).map_err(|error| error.to_string())?;
    println!(
        "{}",
        pg_worker_core::workspace_launch::git_worktree_path(&root).display()
    );
    Ok(())
}

/// Require an explicitly configured registry for fleet inventory commands.
fn registry() -> Result<Registry, String> {
    Registry::configured()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "work-copy registry is unconfigured".into())
}

/// Print one JSON record per copy for scripts and fleet diagnostics.
fn print_copies(rows: Vec<WorkCopy>) -> Result<(), String> {
    for row in rows {
        println!(
            "{}",
            serde_json::to_string(&row).map_err(|error| error.to_string())?
        );
    }
    Ok(())
}
