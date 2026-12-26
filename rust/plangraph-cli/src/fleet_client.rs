//! Where this computer's fleet bus client is: `tools/fleet-msg` of the registered plangraph
//! checkout, or the file a setting names. The sender of alarms, the installed `fleet-msg` and the
//! status of `host-sync` all ask here.
use crate::site::config::{expand, SiteConfig};
use pg_worker_core::hosts::HostRegistry;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The client's place inside a checkout.
pub(crate) const CLIENT: &str = if cfg!(windows) {
    "tools/fleet-msg.cmd"
} else {
    "tools/fleet-msg"
};

/// The client that alarms are sent with: the file `[paths] fleet_msg` names, else the one of the
/// registered plangraph checkout, else of `[paths] checkout`. A registered one that is absent
/// gives way to a checkout that has it. A site config that cannot be read is an error: it may
/// name another client.
pub(crate) fn path(home: &Path, env: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let site = SiteConfig::load(home).map_err(|error| {
        let config = crate::site::config::path(home);
        format!("{error} at {}", config.display())
    })?;
    Ok(named_by(home, env, &site))
}

/// The client as it is named without any setting of the site config: the sender's way to get a
/// line out although the config is broken.
pub(crate) fn unset_path(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    named_by(home, env, &SiteConfig::default())
}

/// The client that `site` and the host registry name.
fn named_by(home: &Path, env: &BTreeMap<String, String>, site: &SiteConfig) -> PathBuf {
    if let Some(named) = &site.paths.fleet_msg {
        return expand(home, named);
    }
    let checkout = expand(home, &site.paths.checkout).join(CLIENT);
    let registry = crate::paths::config_from_env(home, env).join("hosts.json");
    let registered = HostRegistry::load(&registry).ok().and_then(|registry| {
        let repo = registry.self_host().repo("plangraph")?;
        Some(expand(home, &repo.root).join(CLIENT))
    });
    match registered {
        Some(path) if missing(&path).is_none() || missing(&checkout).is_some() => path,
        _ => checkout,
    }
}

/// Why the client at `path` cannot be used.
pub(crate) fn missing(path: &Path) -> Option<&'static str> {
    if crate::host_sync::is_executable(path) {
        None
    } else if path.is_file() {
        Some("is not executable")
    } else {
        Some("is missing")
    }
}

/// The line that names a client that cannot be used.
pub(crate) fn problem(path: &Path) -> Option<String> {
    missing(path).map(|reason| format!("fleet-msg client {reason} at {}", path.display()))
}

/// This process's environment, without the variables that are not Unicode: none of them is a
/// setting that is read here.
fn environment() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// The line `host-sync` prints about a client that cannot be named or used.
pub(crate) fn status(home: &Path) -> Option<String> {
    match path(home, &environment()) {
        Ok(client) => problem(&client),
        Err(error) => Some(format!("fleet-msg client is unknown: {error}")),
    }
}

/// Run the checkout's client with `args` and return its exit status; the installed `fleet-msg`
/// does this from any folder.
pub fn run(args: Vec<OsString>) -> i32 {
    // The rollout asks every installed program this where there is no checkout.
    if args.len() == 1 && args[0].as_os_str() == "--version" {
        println!("fleet-msg {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let Some(home) = crate::host_sync::Env::from_process().home else {
        eprintln!("fleet-msg: HOME is not set");
        return 1;
    };
    let client = match path(&home, &environment()) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("fleet-msg client is unknown: {error}");
            return 1;
        }
    };
    if let Some(problem) = problem(&client) {
        eprintln!("{problem}");
        return 1;
    }
    // A setting that names the installed program would start it for ever.
    let this = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    if this.is_some() && this == std::fs::canonicalize(&client).ok() {
        eprintln!(
            "fleet-msg: {} names this program, not a client",
            client.display()
        );
        return 1;
    }
    let mut command = Command::new(&client);
    command.args(args);
    hand_over(command).unwrap_or_else(|error| {
        eprintln!(
            "fleet-msg client cannot start at {}: {error}",
            client.display()
        );
        1
    })
}

/// Become the client, so that it keeps this process's signals and limits.
#[cfg(unix)]
fn hand_over(mut command: Command) -> std::io::Result<i32> {
    Err(std::os::unix::process::CommandExt::exec(&mut command))
}

/// Run the client and return its status.
#[cfg(not(unix))]
fn hand_over(mut command: Command) -> std::io::Result<i32> {
    command.status().map(|status| status.code().unwrap_or(1))
}

#[cfg(all(test, unix))]
#[path = "fleet_client_tests.rs"]
mod tests;
