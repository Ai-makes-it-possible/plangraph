//! A listing that may write nothing. The spawner's listing finishes abandoned runs through the
//! program `PLANGRAPH_LIFECYCLE_PUBLISHER` names, here and on every computer it asks over SSH. A
//! tick that starts nothing names a publisher that cannot run, and puts this program before `ssh`
//! so that the command sent to another computer names it too and writes no bytecode there.

use super::Env;
use pg_worker_core::host_projection_cli::NO_PUBLISHER;
use std::process::Command;

const PUBLISHER: &str = "PLANGRAPH_LIFECYCLE_PUBLISHER";
/// The `ssh` this program runs once it has named the publisher.
const REAL_SSH: &str = "PLANGRAPH_READ_ONLY_SSH";

/// Make `listing` leave every run record as it is. The directory returned holds its `ssh` and
/// goes with the value.
pub(super) fn apply(listing: &mut Command, env: &Env) -> Result<Option<tempfile::TempDir>, String> {
    listing.env(PUBLISHER, NO_PUBLISHER);
    before_ssh(listing, env).map_err(|_| "cannot make the listing read-only".into())
}

#[cfg(unix)]
fn before_ssh(listing: &mut Command, env: &Env) -> std::io::Result<Option<tempfile::TempDir>> {
    let path = env
        .get("PATH")
        .map(Into::into)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("ssh"))
        .find(|file| file.is_file());
    // Without an `ssh` no other computer is asked.
    let Some(real) = real else {
        return Ok(None);
    };
    let dir = tempfile::tempdir()?;
    let link = dir.path().join("ssh");
    std::os::unix::fs::symlink(std::env::current_exe()?, &link)?;
    // A link to a replaced program would leave the search to the real `ssh`.
    if !link.exists() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let dirs = std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path));
    let path = std::env::join_paths(dirs).map_err(std::io::Error::other)?;
    listing.env("PATH", path).env(REAL_SSH, real);
    Ok(Some(dir))
}

/// Writer computers are Unix; elsewhere the local listing finishes no runs.
#[cfg(not(unix))]
fn before_ssh(_: &mut Command, _: &Env) -> std::io::Result<Option<tempfile::TempDir>> {
    Ok(None)
}

/// Run as `ssh`: send the remote command, the last argument, with the publisher named in it.
#[cfg(unix)]
pub fn run_as_ssh(mut args: Vec<std::ffi::OsString>) -> i32 {
    use std::os::unix::process::CommandExt;
    let Some(real) = std::env::var_os(REAL_SSH) else {
        return 255;
    };
    let Some(command) = args.pop().and_then(|last| last.into_string().ok()) else {
        return 255;
    };
    args.push(switched(&command).into());
    let error = Command::new(real).args(args).exec();
    eprintln!("cannot run ssh: {error}");
    255
}

/// `command` as the other computer is to run it: a POSIX shell exports the two names, a WSL guest
/// gets them before the program `wsl.exe --exec` starts. A listing finishes no runs on Windows, so
/// its Python query there only writes no bytecode; a bare source probe runs no Python.
fn switched(command: &str) -> String {
    let named = format!("{PUBLISHER}={NO_PUBLISHER} PYTHONDONTWRITEBYTECODE=1");
    if command.starts_with("wsl.exe ") {
        command.replacen(" --exec ", &format!(" --exec /usr/bin/env {named} "), 1)
    } else if command.starts_with("(if not exist ") {
        format!("set \"PYTHONDONTWRITEBYTECODE=1\" & {command}")
    } else if command.starts_with("if not exist ") {
        command.into()
    } else {
        format!("export {named}; {command}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each form of remote command the spawner sends.
    #[test]
    fn the_publisher_is_named_in_the_command_of_the_other_computer() {
        let named = "PLANGRAPH_LIFECYCLE_PUBLISHER=/dev/null/read-only PYTHONDONTWRITEBYTECODE=1";
        assert_eq!(
            switched("test -d src || exit 44; python3 -m x"),
            format!("export {named}; test -d src || exit 44; python3 -m x")
        );
        assert_eq!(
            switched("wsl.exe --distribution d --exec /usr/bin/env PATH=/bin pg-spawnd steps"),
            format!(
                "wsl.exe --distribution d --exec /usr/bin/env {named} /usr/bin/env PATH=/bin pg-spawnd steps"
            )
        );
        let probe = "if not exist \"C:\\src\\\" exit /b 44";
        assert_eq!(switched(probe), probe);
        let query = "(if not exist \"C:\\src\\\" exit /b 44) & python -m x";
        assert_eq!(
            switched(query),
            format!("set \"PYTHONDONTWRITEBYTECODE=1\" & {query}")
        );
    }
}
