//! The one fetcher and owner-prefix sorter of the host's Taildrop inbox.
//! Received files are moved by name; their contents are never opened.
use crate::atomic;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const DEFAULT_TIMEOUT: u64 = 30;
const MAX_TIMEOUT: u64 = 3600;
const USAGE: &str = "usage: plangraph taildrop-sort [--dry-run] [--timeout-seconds N]";

/// `owner__rest` files under `owner`; every other name stays as it is under `unsorted`.
fn destination(name: &OsStr) -> (String, OsString) {
    let owned = name.to_str().and_then(|name| {
        if name.chars().any(char::is_control) {
            return None;
        }
        let (owner, rest) = name.split_once("__")?;
        let valid = owner.starts_with(|c: char| c.is_ascii_lowercase())
            && owner
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && owner != "incoming"
            && !rest.is_empty();
        valid.then(|| {
            let guard = if rest.starts_with(['.', '-']) {
                "_"
            } else {
                ""
            };
            (owner.to_owned(), OsString::from(format!("{guard}{rest}")))
        })
    });
    owned.unwrap_or_else(|| ("unsorted".into(), name.into()))
}

/// Create a private directory, refusing a link or a file in its place.
fn directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(io::Error::other(format!(
            "{} is not a directory",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            pg_worker_core::run::record_io::ensure_private_dir(path)
        }
        Err(error) => Err(error),
    }
}

fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (fs::symlink_metadata(a)?, fs::symlink_metadata(b)?);
        Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        Ok(false)
    }
}

/// Link into the first free name, never replacing one, then drop the incoming name.
fn file(source: &Path, dir: &Path, name: &OsStr) -> io::Result<()> {
    let mut target = dir.join(name);
    for number in 1.. {
        match fs::hard_link(source, &target) {
            Ok(()) => break,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                // An earlier run linked this file and could not remove the incoming name.
                if same_file(source, &target)? {
                    break;
                }
                let mut numbered = name.to_os_string();
                numbered.push(format!(".{number}"));
                target = dir.join(numbered);
            }
            Err(error) => return Err(error),
        }
    }
    fs::remove_file(source)
}

fn log_unsorted(root: &Path, name: &OsStr) -> io::Result<()> {
    let log = root.join("sort.log");
    atomic::regular(&log)?;
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let name: String = name
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    writeln!(
        options.open(log)?,
        "{} unsorted {name}",
        chrono::Utc::now().to_rfc3339()
    )
}

/// Regular files waiting in `incoming`; links and directories stay where they are.
fn waiting(incoming: &Path) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(incoming)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name());
        }
    }
    names.sort();
    Ok(names)
}

/// Fetch and sort under one lock. `None` means nothing was fetched or sorted.
fn sort(root: &Path, timeout: Duration) -> io::Result<Option<usize>> {
    let incoming = root.join("incoming");
    directory(root)?;
    directory(&incoming)?;
    let _fetcher = atomic::lock(&root.join("fetcher"))?;
    let mut fetch = Command::new("tailscale");
    fetch
        .args(["file", "get", "--wait=false", "--conflict=rename"])
        .arg(&incoming);
    match pg_worker_core::host_command::capture(&mut fetch, timeout) {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            eprintln!("taildrop-sort: fetch unavailable: {}", output.status);
            return Ok(None);
        }
        Err(error) => {
            eprintln!("taildrop-sort: fetch unavailable: {error}");
            return Ok(None);
        }
    }
    let names = waiting(&incoming)?;
    for name in &names {
        let (owner, rest) = destination(name);
        let dir = root.join(&owner);
        directory(&dir)?;
        file(&incoming.join(name), &dir, &rest)?;
        if owner == "unsorted" {
            log_unsorted(root, name)?;
        }
    }
    Ok(Some(names.len()))
}

/// Report what a run would meet, without creating a directory or a lock.
fn check(root: &Path) -> io::Result<bool> {
    let fetch =
        pg_worker_core::env_check::find_cli("tailscale", std::env::var_os("PATH").as_deref());
    let queued = match waiting(&root.join("incoming")) {
        Ok(names) => names.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
    };
    let free = atomic::lock_available(&root.join("fetcher"))?;
    println!(
        "taildrop-sort check: waiting={queued} fetch={} lock={}",
        if fetch.is_some() {
            "available"
        } else {
            "missing"
        },
        if free { "free" } else { "held" }
    );
    Ok(fetch.is_some() && free)
}

fn parse(args: &[String]) -> Option<(bool, Duration)> {
    let (mut dry_run, mut timeout, mut args) = (false, DEFAULT_TIMEOUT, args);
    loop {
        match args {
            [] => break,
            [flag, rest @ ..] if flag == "--dry-run" => {
                dry_run = true;
                args = rest;
            }
            [flag, value, rest @ ..] if flag == "--timeout-seconds" => {
                timeout = value.parse().ok()?;
                args = rest;
            }
            _ => return None,
        }
    }
    (1..=MAX_TIMEOUT)
        .contains(&timeout)
        .then(|| (dry_run, Duration::from_secs(timeout)))
}

/// `plangraph taildrop-sort`.
pub fn cli(args: &[String]) -> i32 {
    let Some((dry_run, timeout)) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let root = std::env::var_os("PLANGRAPH_TAILDROP_ROOT")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
            Some(PathBuf::from(home).join("fleet/taildrop"))
        });
    let Some(root) = root else {
        eprintln!("taildrop-sort: HOME is unset");
        return 2;
    };
    let result = if dry_run {
        check(&root).map(|ready| i32::from(!ready))
    } else {
        sort(&root, timeout).map(|filed| {
            if let Some(filed) = filed {
                println!("taildrop-sort filed={filed}");
            }
            0
        })
    };
    result.unwrap_or_else(|error| {
        eprintln!("taildrop-sort refused: {error}");
        3
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fetch_has_thirty_seconds_unless_told_otherwise() {
        assert_eq!(parse(&[]), Some((false, Duration::from_secs(30))));
    }
}
