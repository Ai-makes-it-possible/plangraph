//! Stand-ins for `ssh` and `scp`: each "remote" host is a folder on this machine. `ssh` runs
//! the command line here; `FAKE_SSH_AWAY` names a host that does not answer and
//! `FAKE_SCP_BROKEN` one whose copies arrive cut short. `FAKE_SCP_THEN` damages the backup
//! folder during a transfer: `seal` forbids removing from it, `block-ledger` puts a folder
//! where the ledger was.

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
    if is("FAKE_SCP_THEN", "seal") {
        let mut sealed = std::fs::metadata(folder).unwrap().permissions();
        sealed.set_readonly(true);
        std::fs::set_permissions(folder, sealed).unwrap();
    }
    if is("FAKE_SCP_THEN", "block-ledger") {
        let ledger = folder.join("keeper-schema-ledger.txt");
        if std::fs::remove_file(&ledger).is_ok() {
            std::fs::create_dir(&ledger).unwrap();
        }
    }
}

/// `ssh [options] -- HOST COMMAND`.
pub fn ssh(args: &[String]) -> ! {
    let at = args.iter().position(|a| a == "--").expect("--") + 1;
    let (host, command) = (&args[at], args[at + 1..].join(" "));
    log_call(&format!("ssh {host} {command}"));
    away(host);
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
        .and_then(|mut file| file.write_all(&bytes))
        .unwrap();
    then(Path::new(source).parent().unwrap());
    std::process::exit(0);
}
