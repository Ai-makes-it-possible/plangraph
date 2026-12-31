//! What a Rust replay launched, kept when it found no passing test: arguments, directory,
//! environment names (never values) and the test list the same launch sees.

use pg_worker_core::host_command::capture;
use std::{collections::BTreeSet, process::Command, time::Duration};

/// Launch text plus the `cargo nextest list` output of the same launch.
pub(super) fn facts(run: &Command) -> String {
    let mut list = list_command(run);
    let listed = match capture(&mut list, Duration::from_secs(300)) {
        Ok(output) => format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(error) => error.to_string(),
    };
    let listed: String = listed.chars().take(6000).collect();
    crate::ci_watch::logs::scrub(&format!("{}nextest list:\n{listed}", launch(run)))
}

/// Program, one argument per line, directory and the sorted names of the environment it runs in.
pub(super) fn launch(run: &Command) -> String {
    let mut text = format!(
        "replay launch\nprogram: {}\nargv:\n",
        run.get_program().to_string_lossy()
    );
    for arg in run.get_args() {
        text += &format!("  {}\n", arg.to_string_lossy());
    }
    let cwd = run.get_current_dir().map(|dir| dir.display().to_string());
    text += &format!("cwd: {}\nenvironment names:\n", cwd.unwrap_or_default());
    let mut names: BTreeSet<String> = std::env::vars_os()
        .map(|(key, _)| key.to_string_lossy().into_owned())
        .collect();
    for (key, value) in run.get_envs() {
        let key = key.to_string_lossy().into_owned();
        if value.is_some() {
            names.insert(key);
        } else {
            names.remove(&key);
        }
    }
    for name in names {
        text += &format!("  {name}\n");
    }
    text
}

/// The same launch as a test listing: same program, directory and environment.
pub(super) fn list_command(run: &Command) -> Command {
    let mut list = Command::new(run.get_program());
    for arg in run.get_args() {
        match arg.to_str() {
            Some("run") => list.arg("list"),
            Some("--no-tests=fail" | "--status-level=pass" | "--retries=0") => &mut list,
            _ => list.arg(arg),
        };
    }
    list.args(["--message-format", "oneline"]);
    if let Some(dir) = run.get_current_dir() {
        list.current_dir(dir);
    }
    for (key, value) in run.get_envs() {
        match value {
            Some(value) => list.env(key, value),
            None => list.env_remove(key),
        };
    }
    list
}
