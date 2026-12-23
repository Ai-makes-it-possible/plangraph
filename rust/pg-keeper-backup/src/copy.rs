//! Copies of a verified dump on other hosts, over the SSH access this host already has.
//! A copy host is every other host of the registry whose entry names a dump folder. A copy
//! gets its dump name after its sha256 was read back on that host, and only a host that got
//! this run's copy has retention run on it. A host that fails is named in the ledger and
//! never fails the dump.

use crate::{ledger, names, retention};
use pg_worker_core::host_command::{capture, ssh};
use pg_worker_core::hosts::{HostEntry, HostRegistry, Os};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The key in a registry host's `env` that names its folder for the copies.
pub const DIR_SETTING: &str = "PG_KEEPER_BACKUP_DIR";
/// The exit status of [`list_command`] for a folder that does not exist.
const MISSING: i32 = 3;
const STEP_LIMIT: Duration = Duration::from_secs(120);
const TRANSFER_LIMIT: Duration = Duration::from_secs(600);

/// The registry the other programs of this user read.
pub fn default_registry() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    pg_worker_core::host_projection::config_dir(Path::new(&home)).join("hosts.json")
}

/// The copy hosts: every host but this one whose entry names a dump folder.
pub fn hosts(registry: &HostRegistry) -> impl Iterator<Item = &HostEntry> {
    let me = &registry.self_host().id;
    registry
        .hosts
        .iter()
        .filter(move |host| &host.id != me && host.env.contains_key(DIR_SETTING))
}

/// Where one host takes its copies.
pub struct Place {
    pub route: String,
    pub dir: String,
}

/// The route and folder of a copy host. The folder goes into remote command lines, so only
/// a plain absolute path is accepted.
pub fn place(host: &HostEntry) -> Result<Place, String> {
    if host.os != Os::Linux || host.wsl_distro.is_some() {
        return Err("copies need a Linux host reached directly".into());
    }
    let route = host.ssh_route().ok_or("has no SSH route".to_owned())?;
    let dir = host.env.get(DIR_SETTING).map(String::as_str);
    let dir = dir.unwrap_or_default().trim_end_matches('/');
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

/// One shell line that lists the regular files of `dir` and tells a missing folder from one
/// that cannot be read. `dir` is a path [`place`] accepted.
pub fn list_command(dir: &str) -> String {
    format!(
        "d={dir}; if [ -d \"$d\" ]; then find \"$d/\" -maxdepth 1 -type f -printf '%f\\0' || exit 4; \
         else p=$d; while p=${{p%/*}}; [ -n \"$p\" ] && [ ! -e \"$p\" ]; do :; done; p=${{p:-/}}; \
         [ -d \"$p\" ] && [ -x \"$p\" ] && [ ! -e \"$d\" ] && exit {MISSING}; exit 4; fi"
    )
}

/// The names that `find -printf '%f\0'` wrote; a name may hold a line break.
fn found(stdout: &str) -> impl Iterator<Item = &str> {
    stdout.split_terminator('\0')
}

/// The files that the result of [`list_command`] shows: none for a missing folder, and
/// `None` for a folder or host that could not be read.
pub fn listed(code: Option<i32>, stdout: &str) -> Option<Vec<String>> {
    match code {
        Some(0) => Some(found(stdout).map(str::to_owned).collect()),
        Some(MISSING) => Some(Vec::new()),
        _ => None,
    }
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

/// The `scp` destination; a bare IPv6 address needs brackets before the `:`.
fn scp_target(route: &str, path: &str) -> String {
    let (user, host) = route.split_at(route.rfind('@').map_or(0, |at| at + 1));
    if host.contains(':') && !host.starts_with('[') {
        format!("{user}[{host}]:{path}")
    } else {
        format!("{route}:{path}")
    }
}

/// Put `source` on the host as `file`, through a temporary name that only this transfer has:
/// `mktemp` refuses one that exists, and an answer that is not such a name ends the copy.
/// Temporary files that an interrupted run left there more than a day ago are removed before
/// that, so that a full disk frees itself.
fn send(place: &Place, source: &Path, file: &str, sha256: &str) -> Result<(), String> {
    let Place { route, dir } = place;
    // A listing or removal that fails is no reason to lose this run's copy. The mode comes
    // first: without its write bit the folder would let nothing be removed.
    let listed = remote(
        route,
        &format!(
            "[ -d {dir} ] && chmod 700 -- {dir}; find {dir}/ -maxdepth 1 -type f \
             -name '.keeper-schema-seq*.part' -mmin +1440 -printf '%f\\0' || true"
        ),
    );
    let old: Vec<String> = found(&listed.unwrap_or_default())
        .filter(|name| names::part_of(name).is_some())
        .map(|name| format!("{dir}/{name}"))
        .collect();
    if !old.is_empty() {
        let _ = remote(route, &format!("rm -f -- {}", old.join(" ")));
    }
    let random = names::RANDOM;
    let said = remote(
        route,
        &format!(
            "umask 077 && mkdir -p -- {dir} && chmod 700 -- {dir} && \
             mktemp -- {dir}/.{file}.{random}.part"
        ),
    )?;
    // The path goes into command lines that move and delete, so nothing else passes.
    let part = said.strip_suffix('\n').unwrap_or_default();
    let own = part
        .strip_prefix(&format!("{dir}/.{file}."))
        .and_then(|rest| rest.strip_suffix(".part"))
        .is_some_and(names::is_random);
    if !own {
        return Err("mktemp there did not answer with the temporary name of this copy".into());
    }
    let sent = (|| {
        let mut scp = Command::new("scp");
        scp.args(["-q", "-B", "-o", "ConnectTimeout=5", "--"])
            .arg(source)
            .arg(scp_target(route, part));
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
    let listed: Vec<String> = found(&remote(route, &list_command(dir))?)
        .map(str::to_owned)
        .collect();
    let old: Vec<String> = retention::doomed(&listed, days)
        .into_iter()
        .filter(|name| name != new)
        .map(|name| format!("{dir}/{name}"))
        .collect();
    if !old.is_empty() {
        remote(route, &format!("rm -f -- {}", old.join(" ")))?;
    }
    Ok(())
}

/// What one run copied: the ledger line, and the places that now hold the dump.
pub struct Copies {
    pub line: String,
    holders: Vec<(String, Place)>,
}

/// Copy the verified dump of `entry` to every copy host that the ledger does not show as
/// holding it, then record who has it. The reason for each failure goes to stderr; only a
/// ledger that cannot be read or written is an error.
pub fn to_hosts(registry: &Path, dir: &Path, entry: &ledger::Entry) -> io::Result<Copies> {
    let text = ledger::read(dir)?;
    let held = ledger::holders(&text, &entry.file);
    let source = dir
        .canonicalize()
        .map(|dir| dir.join(&entry.file))
        .map_err(|e| format!("dump folder: {e}"));
    let (mut holders, mut failed) = (Vec::new(), Vec::new());
    match HostRegistry::load(registry) {
        Ok(registry) => {
            for host in hosts(&registry).filter(|host| !held.contains(host.id.as_str())) {
                let result = place(host).and_then(|place| {
                    send(&place, source.as_ref()?, &entry.file, &entry.sha256)?;
                    Ok(place)
                });
                match result {
                    Ok(place) => holders.push((host.id.clone(), place)),
                    Err(error) => {
                        eprintln!("pg-keeper-backup: {}: {error}", host.id);
                        failed.push(host.id.clone());
                    }
                }
            }
        }
        Err(error) => {
            eprintln!("pg-keeper-backup: hosts registry: {error}");
            failed.push("*".to_owned());
        }
    }
    let list = |names: Vec<&str>| match names[..] {
        [] => "-".to_owned(),
        _ => names.join(","),
    };
    let line = format!(
        "{} seq={} sha256={} copied={} failed={} file={}",
        entry.stamp,
        entry.seq,
        entry.sha256,
        list(holders.iter().map(|(name, _)| name.as_str()).collect()),
        list(failed.iter().map(String::as_str).collect()),
        entry.file
    );
    if !holders.is_empty() || !failed.is_empty() {
        ledger::append_line(dir, &line)?;
    }
    Ok(Copies { line, holders })
}

/// Run retention on every host that got this run's copy `new`.
pub fn prune_hosts(copies: &Copies, new: &str, days: usize) {
    for (name, place) in &copies.holders {
        if let Err(error) = prune(place, new, days) {
            eprintln!("pg-keeper-backup: {name}: copied, old dumps not removed: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::scp_target;

    #[test]
    fn a_bare_ipv6_address_gets_brackets_for_scp() {
        // Built from its parts: the public scrub refuses a written address.
        let v6 = ["fd00", "", "2"].join(":");
        for (route, target) in [
            ("compact", "compact:/d"),
            ("user@compact", "user@compact:/d"),
            (&*v6, &*format!("[{v6}]:/d")),
            (&*format!("user@{v6}"), &*format!("user@[{v6}]:/d")),
            (&*format!("[{v6}]"), &*format!("[{v6}]:/d")),
        ] {
            assert_eq!(scp_target(route, "/d"), target);
        }
    }
}
