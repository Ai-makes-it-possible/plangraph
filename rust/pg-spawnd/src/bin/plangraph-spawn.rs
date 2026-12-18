//! Launch the dispatcher from the same installed release.
use std::{io, process::Command};

/// Forward the original arguments to the absolute sibling executable.
fn main() {
    match launch() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("plangraph-spawn: could not run installed sibling pg-spawnd: {error}");
            std::process::exit(2);
        }
    }
}

/// Use exec on Unix and propagate the process exit code elsewhere.
fn launch() -> io::Result<i32> {
    let sibling = std::env::current_exe()?
        .with_file_name(format!("pg-spawnd{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(sibling);
    command
        .args(std::env::args_os().skip(1))
        .env("PG_SPAWND_INSTALLED_LAUNCHER", "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        Ok(command.status()?.code().unwrap_or(1))
    }
}
