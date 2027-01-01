//! Verify and repair the PATH entries of handoff-check and the fleet tools.
use crate::setup::wsl_interop::{self, Status};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[path = "host_sync_profile.rs"]
pub(crate) mod host_profile;
#[path = "host_sync_test_postgres.rs"]
mod test_postgres;
#[path = "host_sync_env.rs"]
pub(crate) mod unit_env;

#[path = "host_sync_plan.rs"]
mod plan;

#[path = "host_sync_links.rs"]
mod links;

#[path = "host_sync_data_dir.rs"]
mod data_dir;
use data_dir::resolve_data_dir;
use links::create_symlink;

#[path = "host_sync_release.rs"]
pub(crate) mod release;

#[path = "host_sync_policy.rs"]
mod policy;

#[path = "host_sync_protoc.rs"]
mod protoc;
#[path = "host_sync_wsl.rs"]
pub(crate) mod wsl_guard;

pub const FLEET_TOOLS: [&str; 3] = ["handoff-check", "resume-digest", "fleet-name"];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Options {
    pub data_dir: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Env {
    pub path: Option<OsString>,
    pub home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub pg_data_dir: Option<PathBuf>,
    pub host_name: Option<String>,
}

impl Env {
    pub fn from_process() -> Self {
        let non_empty = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty());
        Self {
            path: std::env::var_os("PATH"),
            home: non_empty("HOME")
                .or_else(|| non_empty("USERPROFILE"))
                .map(PathBuf::from),
            xdg_config_home: non_empty("XDG_CONFIG_HOME").map(PathBuf::from),
            pg_data_dir: non_empty("PG_DATA_DIR").map(PathBuf::from),
            host_name: non_empty("PLANGRAPH_HOST_NAME").map(|v| v.to_string_lossy().into_owned()),
        }
    }
}

pub fn parse_args(args: &[OsString]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let flag = arg
            .to_str()
            .ok_or_else(|| "host-sync: invalid UTF-8 argument".to_string())?;
        let slot = match flag {
            "--data-dir" => &mut options.data_dir,
            "--bin-dir" => &mut options.bin_dir,
            _ => return Err(format!("host-sync: unknown argument {flag}")),
        };
        let value = iter
            .next()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("host-sync: {flag} requires a path"))?;
        *slot = Some(PathBuf::from(value));
    }
    Ok(options)
}

/// Keep previews and candidate subprocesses out of the outer command journal.
pub fn bypass_rollout_command_log(args: &[OsString]) -> bool {
    matches!(args, [verb, rest @ ..] if verb == "run" && rest.iter().any(|arg| arg == "--dry-run"))
        || args
            .first()
            .is_some_and(|flag| flag == release::rollout_handoff::ARG)
}

/// Dispatch host setup, rollout, and release state operations.
pub fn run_cli(args: &[OsString]) -> i32 {
    if matches!(
        args.first().and_then(|flag| flag.to_str()),
        Some("--serve-writer-test-postgres" | "--run-writer-test-postgres")
    ) {
        return test_postgres::run(args);
    }
    if args
        .first()
        .is_some_and(|flag| flag == release::rollout_handoff::ARG)
    {
        return release::rollout_handoff::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "run" || flag == "--clear-bad") {
        return release::rollout::run(args);
    }
    if matches!(args.first(), Some(flag) if flag == "--install-env") {
        return unit_env::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--install-host-profile") {
        return host_profile::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--install-host-policy") {
        return policy::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--install-release") {
        return release::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--refresh-main") {
        return release::refresh_main::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--check-release") {
        return release::check(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--release-receipts") {
        return release::fleet::run(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == release::ready_set_keep::ARG) {
        return release::ready_set_keep::serve(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--plan-release-restart") {
        return release::plan_restart(&args[1..]);
    }
    if matches!(args.first(), Some(flag) if flag == "--apply-release-restart") {
        return release::apply_restart(&args[1..]);
    }
    if matches!(args, [flag] if flag == "--check-protoc") {
        return protoc::run();
    }
    if matches!(args.first(), Some(flag) if flag == "--install-wsl-guard") {
        return wsl_guard::run(&args[1..]);
    }
    let options = match parse_args(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            eprintln!("usage: host-sync [--data-dir PATH] [--bin-dir PATH] | --refresh-main REPO [--with-keeper-backup] | --install-release REPO | --check-release REPO HEAD|--current [--with-keeper-backup] | --clear-bad REPO FULL_HEAD --reason TEXT [CONFIG] | --release-receipts REGISTRY | --release-set FULL_HEAD [PROGRAM] | --plan-release-restart REPO HEAD INVENTORY [--with-keeper-backup] | --apply-release-restart REPO HEAD INVENTORY [--with-keeper-backup] | --install-env FAMILY | --install-env writer-test-postgres [--project PATH] | --serve-writer-test-postgres | --run-writer-test-postgres -- COMMAND... | --install-host-policy SOURCE | --check-protoc | --install-wsl-guard POLICY HOST [--dry-run]");
            return 2;
        }
    };
    let (code, lines) = sync(&options, &Env::from_process());
    for line in lines {
        println!("{line}");
    }
    code
}

pub fn cli_main() -> i32 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    run_cli(&args)
}

/// Report WSL interop and reconcile the local fleet tools and launch policy.
pub fn sync(options: &Options, env: &Env) -> (i32, Vec<String>) {
    sync_with_interop(options, env, wsl_interop::current())
}

/// Reconcile local tools using the supplied observation of the kernel handler.
fn sync_with_interop(options: &Options, env: &Env, interop: Status) -> (i32, Vec<String>) {
    let mut lines = Vec::with_capacity(FLEET_TOOLS.len());
    lines.extend(wsl_interop_warning(interop, || local_host(env)));
    lines.push(muse_check(env.path.as_deref(), env.home.as_deref()));
    let mut missing = Vec::new();
    let mut policy_failed = false;

    for (name, result) in policy::sync_launch_config(options, env) {
        match result {
            Ok(line) => lines.push(line),
            Err(error) => {
                policy_failed = true;
                lines.push(format!("FAIL {name}: {error}"));
            }
        }
    }

    let native = links::native_checker(env);
    let mut checker_failed = false;
    if let Some(native) = &native {
        match links::sync_native(native, options, env) {
            Ok(line) => lines.push(line),
            Err(reason) => {
                checker_failed = true;
                lines.push(format!("FAIL {}: {reason}", links::CHECKER));
            }
        }
    }

    for tool in FLEET_TOOLS {
        if native.is_some() && tool == links::CHECKER {
            continue;
        }
        if let Some(resolved) = resolve_on_path(tool, env.path.as_deref()) {
            lines.push(format!("OK {tool}: {}", resolved.display()));
        } else {
            missing.push(tool);
        }
    }

    if missing.is_empty() {
        return (i32::from(policy_failed || checker_failed), lines);
    }

    let bin_dir = match resolve_bin_dir(options, env) {
        Ok(dir) => dir,
        Err(reason) => {
            for tool in missing {
                lines.push(format!("FAIL {tool}: missing from PATH; {reason}"));
            }
            return (1, lines);
        }
    };

    if !dir_on_path(&bin_dir, env.path.as_deref()) {
        for tool in missing {
            lines.push(format!(
                "FAIL {tool}: missing from PATH; target bin dir {} is not on PATH",
                bin_dir.display()
            ));
        }
        return (1, lines);
    }

    let data_dir = match resolve_data_dir(options, env) {
        Ok(dir) => dir,
        Err(reason) => {
            for tool in missing {
                lines.push(format!("FAIL {tool}: missing from PATH; {reason}"));
            }
            return (1, lines);
        }
    };

    let mut failed = false;
    for tool in missing {
        match links::link_and_verify(tool, &data_dir, &bin_dir, env.path.as_deref()) {
            Ok(line) => lines.push(line),
            Err(reason) => {
                failed = true;
                lines.push(format!("FAIL {tool}: missing from PATH; {reason}"));
            }
        }
    }

    (i32::from(failed || policy_failed || checker_failed), lines)
}

/// Format the warning for either host-sync entry point, resolving identity only for a fault.
fn wsl_interop_warning<H: AsRef<str>>(status: Status, host: impl FnOnce() -> H) -> Option<String> {
    if matches!(status, Status::Good | Status::NotNeeded) {
        return None;
    }
    status
        .diagnostic(host().as_ref())
        .map(|line| format!("WARN host-sync {line}"))
}

/// Use the configured host identity, falling back to the kernel's host label.
fn local_host(env: &Env) -> String {
    use pg_worker_core::{host_projection::config_dir_with_xdg, hosts::HostRegistry};
    env.host_name
        .clone()
        .or_else(|| {
            let config = config_dir_with_xdg(
                env.home.as_deref()?,
                env.xdg_config_home.as_deref().map(Path::as_os_str),
            );
            HostRegistry::load(&config.join("hosts.json"))
                .ok()
                .map(|registry| registry.self_host().id.clone())
        })
        .unwrap_or_else(pg_worker_core::cargo_pool::host_name)
}

/// Report the Muse installation using the same lookup as the spawner.
fn muse_check(path: Option<&OsStr>, home: Option<&Path>) -> String {
    pg_worker_core::muse::find_executable(path, home).map_or_else(
        || "WARN muse: missing from PATH and the user installation directory".into(),
        |path| format!("OK muse: {}", path.display()),
    )
}

fn resolve_bin_dir(options: &Options, env: &Env) -> Result<PathBuf, String> {
    if let Some(dir) = &options.bin_dir {
        return Ok(dir.clone());
    }
    env.home
        .as_ref()
        .map(|home| home.join(".local/bin"))
        .ok_or_else(|| "HOME is not set and --bin-dir was not provided".to_string())
}

pub fn resolve_on_path(tool: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let path_env = path_env?;
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(tool);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn dir_on_path(target: &Path, path_env: Option<&OsStr>) -> bool {
    let Some(path_env) = path_env else {
        return false;
    };
    let target_norm = normalize_components(target);
    let target_canon = best_effort_canonical(target);
    std::env::split_paths(path_env)
        .filter(|entry| !entry.as_os_str().is_empty())
        .any(|entry| {
            normalize_components(&entry) == target_norm
                || target_canon
                    .as_ref()
                    .zip(best_effort_canonical(&entry))
                    .is_some_and(|(a, b)| *a == b)
        })
}

fn normalize_components(path: &Path) -> Vec<Component<'_>> {
    path.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect()
}

fn best_effort_canonical(path: &Path) -> Option<PathBuf> {
    let abs = std::path::absolute(path).ok()?;
    let mut missing = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(canon) = fs::canonicalize(cur) {
            return Some(
                missing
                    .into_iter()
                    .rev()
                    .fold(canon, |acc, part| acc.join(part)),
            );
        }
        let name = cur.file_name()?;
        missing.push(name);
        cur = cur.parent()?;
    }
}

#[cfg(test)]
#[path = "host_sync_tests.rs"]
mod tests;
