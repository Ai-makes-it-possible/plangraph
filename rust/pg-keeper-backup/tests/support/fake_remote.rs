//! Stand-ins for `ssh` and `scp`: each "remote" host is a folder on this machine. `ssh` runs
//! the command line here; `FAKE_SSH_AWAY` names a host that does not answer and
//! `FAKE_SCP_BROKEN` one whose copies arrive cut short. `FAKE_SCP_THEN=block-ledger` puts a
//! folder where the ledger was during a transfer. With `FAKE_SCP_MEET=FOLDER` two copies to one
//! host both have their file open before either writes. `FAKE_SSH_NO_ROOM=FOLDER` refuses
//! `mktemp` while that folder holds a temporary file, and `FAKE_SSH_NOISE` names a host whose
//! `mktemp` answer has a line in front.

use super::log_call;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

fn is(variable: &str, host: &str) -> bool {
    std::env::var(variable).is_ok_and(|value| value == host)
}

fn away(host: &str) {
    if is("FAKE_SSH_AWAY", host) {
        eprintln!("ssh: connect to host {host}: No route to host");
        std::process::exit(255);
    }
}

fn then(folder: &Path) {
    if is("FAKE_SCP_THEN", "block-ledger") {
        let ledger = folder.join("keeper-schema-ledger.txt");
        if std::fs::remove_file(&ledger).is_ok() {
            std::fs::create_dir(&ledger).unwrap();
        }
    }
}

fn meet(host: &str) {
    let Ok(folder) = std::env::var("FAKE_SCP_MEET") else {
        return;
    };
    let folder = Path::new(&folder);
    std::fs::write(folder.join(format!("{host}.{}", std::process::id())), "").unwrap();
    let here = || {
        let all = std::fs::read_dir(folder).unwrap();
        all.filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_str().unwrap().starts_with(host)
        })
        .count()
    };
    // Bounded, so that a failing test ends.
    for _ in 0..3_000 {
        if here() >= 2 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn mktemp(host: &str, command: &str) {
    let part = |e: std::io::Result<std::fs::DirEntry>| {
        e.unwrap().path().extension() == Some("part".as_ref())
    };
    let full = std::env::var("FAKE_SSH_NO_ROOM").is_ok_and(|folder| {
        command.contains(&folder) && std::fs::read_dir(folder).is_ok_and(|mut all| all.any(part))
    });
    if full {
        eprintln!("mktemp: No space left on device");
        std::process::exit(1);
    }
    if is("FAKE_SSH_NOISE", host) {
        println!("welcome");
    }
}

/// `ssh [options] -- HOST COMMAND`.
pub fn ssh(args: &[String]) -> ! {
    let at = args.iter().position(|a| a == "--").expect("--") + 1;
    let (host, command) = (&args[at], args[at + 1..].join(" "));
    log_call(&format!("ssh {host} {command}"));
    away(host);
    if command.contains("mktemp") {
        mktemp(host, &command);
    }
    let status = Command::new("sh").args(["-c", &command]).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}

/// `scp [options] -- LOCAL HOST:PATH`; the file arrives readable by others, so the caller
/// has to make it private.
pub fn scp(args: &[String]) -> ! {
    let at = args.iter().position(|a| a == "--").expect("--") + 1;
    let (source, (host, path)) = (&args[at], args[at + 1].split_once(':').expect("host:path"));
    log_call(&format!("scp {host} {path}"));
    away(host);
    let mut bytes = std::fs::read(source).unwrap();
    if is("FAKE_SCP_BROKEN", host) {
        bytes.truncate(bytes.len() / 2);
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(path)
        .and_then(|mut file| {
            meet(host);
            file.write_all(&bytes)
        })
        .unwrap();
    then(Path::new(source).parent().unwrap());
    std::process::exit(0);
}
