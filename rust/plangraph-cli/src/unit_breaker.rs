//! `plangraph unit-breaker` and `migrate-breaker` hand over to the installed `unit-breaker`.
use std::process::Command;

/// The executable beside this one, else the one on PATH.
pub fn delegate(args: &[String]) -> i32 {
    let name = format!("unit-breaker{}", std::env::consts::EXE_SUFFIX);
    let binary = std::env::current_exe()
        .ok()
        .map(|own| own.with_file_name(&name))
        .filter(|path| path.is_file())
        .or_else(|| {
            pg_worker_core::env_check::find_cli(&name, std::env::var_os("PATH").as_deref())
        });
    let Some(binary) = binary else {
        eprintln!("unit-breaker is not installed beside plangraph or on PATH");
        return 2;
    };
    let mut command = Command::new(binary);
    command.args(args);
    // Replacing this process keeps stop signals and the exit status with the breaker.
    #[cfg(unix)]
    let error = {
        use std::os::unix::process::CommandExt;
        command.exec()
    };
    #[cfg(not(unix))]
    let error = match command.status() {
        Ok(status) => return status.code().unwrap_or(1),
        Err(error) => error,
    };
    eprintln!("unit-breaker did not start: {error}");
    2
}
