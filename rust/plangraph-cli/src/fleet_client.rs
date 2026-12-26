//! Where this computer's fleet bus client is: `tools/fleet-msg` of the registered plangraph
//! checkout, or the file a setting names. The sender of alarms, the installed `fleet-msg` and the
//! status of `host-sync` all ask here.
use crate::site::config::{expand, SiteConfig};
use pg_worker_core::hosts::HostRegistry;
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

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

/// Ask the installed fleet resolver for the live name; an empty, failed or ambiguous read
/// leaves the alarm in the inbox. The session address is never guessed from a stale alias.
pub(crate) fn live_overseer(
    home: &Path,
    env: &BTreeMap<String, String>,
    role: &str,
    end: Instant,
) -> Result<String, String> {
    let local = home.join(".local/bin/fleet-name");
    let mut resolver = if missing(&local).is_none() || !env.contains_key("PATH") {
        Command::new(local)
    } else {
        Command::new("fleet-name")
    };
    resolver.envs(env).env("HOME", home).arg(role);
    let output = pg_worker_core::host_command::capture_before(
        &mut resolver,
        Duration::from_secs(5),
        Some(end),
    )
    .map_err(|error| format!("fleet-name: {error}"))?;
    let name = std::str::from_utf8(&output.stdout)
        .unwrap_or_default()
        .trim();
    if !output.status.success() || !pg_worker_core::turn_budget::safe_name(name) {
        return Err(format!("fleet-name returned no live session for {role}"));
    }
    Ok(name.into())
}

/// Extend the configured role's bus route to this pass's live session. Keep the projection
/// private and leave the installed inventory untouched.
pub(crate) fn live_inventory(
    inventory: &Path,
    role: &str,
    session: &str,
) -> Result<Option<tempfile::NamedTempFile>, String> {
    let path = inventory
        .canonicalize()
        .map_err(|_| "fleet bus inventory unreadable")?;
    let bytes = std::fs::read(&path).map_err(|_| "fleet bus inventory unreadable")?;
    let mut value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "invalid fleet bus inventory")?;
    if !value.is_object() {
        return Err("invalid fleet bus inventory".into());
    }
    let aliases = value["agents"].as_object();
    let host = |name: &str| {
        aliases
            .and_then(|agents| agents.get(name))
            .and_then(Value::as_str)
            .or_else(|| {
                value["hosts"]
                    .as_array()?
                    .iter()
                    .find_map(|entry| entry["host"].as_str().filter(|host| *host == name))
            })
            .map(str::to_owned)
    };
    let role_host = host(role);
    if let Some(session_host) = host(session) {
        if role_host.as_ref().is_some_and(|host| host != &session_host) {
            return Err("live session conflicts with the configured fleet bus route".into());
        }
        return Ok(None);
    }
    let role_host = role_host.ok_or("overseer role has no fleet bus route")?;
    let hosts = value["hosts"]
        .as_array_mut()
        .ok_or("fleet bus inventory missing hosts")?;
    for host in hosts {
        let key_file = host["key_file"]
            .as_str()
            .ok_or("fleet bus host missing key file")?;
        if Path::new(key_file).is_relative() {
            let base = path
                .parent()
                .ok_or("fleet bus inventory has no directory")?;
            host["key_file"] = Value::String(base.join(key_file).to_string_lossy().into_owned());
        }
    }
    if value["agents"].is_null() {
        value["agents"] = serde_json::json!({});
    }
    let agents = value["agents"]
        .as_object_mut()
        .ok_or("invalid fleet bus aliases")?;
    agents.insert(session.into(), Value::String(role_host));
    let mut file =
        tempfile::NamedTempFile::new().map_err(|_| "cannot stage fleet bus inventory")?;
    serde_json::to_writer(file.as_file_mut(), &value)
        .map_err(|_| "cannot write fleet bus inventory")?;
    Ok(Some(file))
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

/// Path of the manifest-installed sender in this home.
fn installed(home: &Path) -> PathBuf {
    home.join(".local/bin")
        .join(format!("fleet-msg{}", std::env::consts::EXE_SUFFIX))
}

/// Supply a regular launcher that release publication and rollback can replace.
#[cfg(unix)]
pub(crate) fn setup_apply(home: &Path) -> Result<(), String> {
    use std::fs;
    use std::io::{self, ErrorKind};

    let wrapper = installed(home);
    let cli = std::env::current_exe().map_err(|error| error.to_string())?;
    let legacy = match fs::read_link(&wrapper) {
        Ok(link) if link == cli || !wrapper.exists() => Some(link),
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) if error.kind() == ErrorKind::InvalidInput => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let checkout = path(home, &environment())?;
    if let Some(error) = problem(&checkout) {
        return Err(error);
    }
    let bin = home.join(".local/bin");
    fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let publish = || -> io::Result<()> {
        let mut input = fs::File::open(&cli)?;
        let mut staged = tempfile::NamedTempFile::new_in(&bin)?;
        io::copy(&mut input, staged.as_file_mut())?;
        staged
            .as_file()
            .set_permissions(input.metadata()?.permissions())?;
        staged.as_file().sync_all()?;
        if let Some(link) = legacy {
            // The release installer refuses links, so replacing this entry never follows it.
            if fs::read_link(&wrapper).ok() == Some(link) {
                staged.persist(&wrapper).map_err(|error| error.error)?;
            }
        } else if let Err(error) = staged.persist_noclobber(&wrapper) {
            if error.error.kind() != ErrorKind::AlreadyExists {
                return Err(error.error);
            }
        }
        fs::File::open(&bin)?.sync_all()
    };
    publish().map_err(|error| error.to_string())
}

/// Name the host and sender when a no-send startup probe fails.
pub(crate) fn setup_status(home: &Path, host: &str) -> Result<(), String> {
    let env = environment();
    let client = path(home, &env).map_err(|error| format!("{host}: {error}"))?;
    let wrapper = installed(home);
    if let Some(error) = problem(&wrapper).or_else(|| problem(&client)) {
        return Err(format!("{host}: {error}"));
    }
    let mut command = Command::new(&wrapper);
    command.env("HOME", home).arg("--help");
    match pg_worker_core::host_command::capture(&mut command, Duration::from_secs(5)) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => Err(format!(
            "{host}: fleet-msg startup exited with {}",
            output.status
        )),
        Err(error) => Err(format!("{host}: fleet-msg cannot start: {error}")),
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
