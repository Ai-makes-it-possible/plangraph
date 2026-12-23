//! Copies of a verified dump on other hosts, over the SSH access this host already has.
//! The setting [`HOSTS_SETTING`] only names the hosts; the route and the folder of each come
//! from the hosts registry. A copy gets its dump name after its sha256 was read back on
//! that host, and only then does retention run there. A host that fails is named in the
//! ledger and never fails the dump.

use crate::{ledger, names, retention};
use pg_worker_core::host_command::{capture, ssh};
use pg_worker_core::hosts::{HostRegistry, Os};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The key in `keeper-backup.env` that names the copy hosts.
pub const HOSTS_SETTING: &str = "PG_KEEPER_BACKUP_COPY_HOSTS";
/// The key in a registry host's `env` that names its folder for the copies.
pub const DIR_SETTING: &str = "PG_KEEPER_BACKUP_DIR";
const STEP_LIMIT: Duration = Duration::from_secs(120);
const TRANSFER_LIMIT: Duration = Duration::from_secs(600);

/// The host names in the value of [`HOSTS_SETTING`]: separated by commas or spaces.
pub fn host_names(value: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in value.split(|c: char| c.is_whitespace() || ",\"'".contains(c)) {
        if !name.is_empty() && !names.iter().any(|seen| seen == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The registry the other programs of this user read.
pub fn default_registry() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    pg_worker_core::host_projection::config_dir(Path::new(&home)).join("hosts.json")
}

/// Where one host takes its copies.
pub struct Place {
    pub route: String,
    pub dir: String,
}

/// Resolve a copy host. The folder goes into remote command lines, so only a plain
/// absolute path is accepted.
pub fn place(registry: &HostRegistry, name: &str) -> Result<Place, String> {
    let host = registry
        .resolve(name)
        .ok_or("not in the hosts registry".to_owned())?;
    if host.id == registry.self_host().id {
        return Err("is this host: a copy here protects nothing".into());
    }
    if host.os != Os::Linux || host.wsl_distro.is_some() {
        return Err("copies need a Linux host reached directly".into());
    }
    let route = host.ssh_route().ok_or("has no SSH route".to_owned())?;
    let dir = host
        .env
        .get(DIR_SETTING)
        .ok_or(format!("has no {DIR_SETTING} in the hosts registry"))?
        .trim_end_matches('/');
    let plain = dir.starts_with('/')
        && dir.split('/').all(|part| part != "..")
        && dir
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./+-".contains(&b));
    if !plain {
        return Err(format!("{DIR_SETTING} is not a plain absolute path"));
    }
    Ok(Place {
        route,
        dir: dir.to_owned(),
    })
}

/// Run one `ssh` or `scp` process within its time limit; returns its stdout.
fn run(command: &mut Command, limit: Duration) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let out = capture(command, limit).map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let said: String = said.trim().replace('\n', " ").chars().take(200).collect();
        return Err(format!("{program} failed ({}): {said}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn remote(route: &str, line: &str) -> Result<String, String> {
    let mut command = ssh(route).map_err(|e| e.to_string())?;
    command.arg(line);
    run(&mut command, STEP_LIMIT)
}

/// Put `source` on the host as `file`, through a temporary name.
fn send(place: &Place, source: &Path, file: &str, sha256: &str) -> Result<(), String> {
    let Place { route, dir } = place;
    remote(
        route,
        &format!("umask 077 && mkdir -p -- {dir} && chmod 700 -- {dir}"),
    )?;
    let part = format!("{dir}/.{file}.{}.part", std::process::id());
    let sent = (|| {
        let mut scp = Command::new("scp");
        scp.args(["-q", "-B", "-o", "ConnectTimeout=5", "--"])
            .arg(source)
            .arg(format!("{route}:{part}"));
        run(&mut scp, TRANSFER_LIMIT)?;
        let read = remote(
            route,
            &format!("chmod 600 -- {part} && sync -- {part} && sha256sum -- {part}"),
        )?;
        if read.split_whitespace().next() != Some(sha256) {
            return Err("the checksum of the copy differs".to_owned());
        }
        remote(
            route,
            &format!("mv -f -T -- {part} {dir}/{file} && sync -- {dir}"),
        )
    })();
    if sent.is_err() {
        let _ = remote(route, &format!("rm -f -- {part}"));
    }
    sent.map(drop)
}

/// Apply [`retention::doomed`] on the host; `new` is the copy just verified there.
fn prune(place: &Place, new: &str, days: usize) -> Result<(), String> {
    let Place { route, dir } = place;
    let listed: Vec<String> = remote(route, &format!("ls -1A -- {dir}"))?
        .lines()
        .map(str::to_owned)
        .collect();
    let old: Vec<String> = retention::doomed(&listed, days)
        .into_iter()
        .filter(|name| name != new && names::parse(name).is_some())
        .map(|name| format!("{dir}/{name}"))
        .collect();
    if !old.is_empty() {
        remote(route, &format!("rm -f -- {}", old.join(" ")))?;
    }
    Ok(())
}

/// Copy the verified dump of `entry` to every named host, then record who has it.
/// Returns the ledger line; the reason for each failure goes to stderr.
pub fn to_hosts(
    registry: &Path,
    hosts: &[String],
    dir: &Path,
    entry: &ledger::Entry,
    days: usize,
) -> String {
    let registry = HostRegistry::load(registry).map_err(|e| format!("hosts registry: {e}"));
    let source = dir
        .canonicalize()
        .map(|dir| dir.join(&entry.file))
        .map_err(|e| format!("dump folder: {e}"));
    let (mut copied, mut failed) = (Vec::new(), Vec::new());
    for name in hosts {
        let result = (|| {
            let place = place(registry.as_ref()?, name)?;
            send(&place, source.as_ref()?, &entry.file, &entry.sha256)?;
            if let Err(error) = prune(&place, &entry.file, days) {
                eprintln!("pg-keeper-backup: {name}: copied, old dumps not removed: {error}");
            }
            Ok::<(), String>(())
        })();
        match result {
            Ok(()) => copied.push(name.as_str()),
            Err(error) => {
                eprintln!("pg-keeper-backup: {name}: {error}");
                failed.push(name.as_str());
            }
        }
    }
    let list = |hosts: &[&str]| match hosts {
        [] => "-".to_owned(),
        _ => hosts.join(","),
    };
    let line = format!(
        "{} seq={} sha256={} copied={} failed={} file={}",
        entry.stamp,
        entry.seq,
        entry.sha256,
        list(&copied),
        list(&failed),
        entry.file
    );
    if let Err(error) = ledger::append_line(dir, &line) {
        eprintln!("pg-keeper-backup: ledger: {error}");
    }
    line
}
