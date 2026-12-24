//! Repository entry point for the spawner's existing writer placement policy.
use std::{collections::BTreeMap, ffi::OsString, path::Path, process::Stdio};

const USAGE: &str =
    "usage: plangraph spawn-writer --card FILE --prompt-file FILE [--wait SECONDS] [--leg LEG]";

/// Pass the assignment unchanged to implement admission on the invoking spawner.
pub(crate) fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    match launch(env, args) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("{reason}");
            2
        }
    }
}

/// Let the spawner own routing, placement and the receipt for the entire launch.
fn launch(env: &BTreeMap<String, String>, args: &[String]) -> Result<i32, String> {
    let (pairs, remainder) = args.as_chunks::<2>();
    let mut options = BTreeMap::new();
    for [flag, value] in pairs {
        let flag = flag.as_str();
        if !matches!(flag, "--card" | "--prompt-file" | "--wait" | "--leg")
            || value.trim().is_empty()
            || options.insert(flag, value.as_str()).is_some()
        {
            return Err(USAGE.into());
        }
    }
    let (Some(card), Some(prompt), []) = (
        options.remove("--card"),
        options.remove("--prompt-file"),
        remainder,
    ) else {
        return Err(USAGE.into());
    };
    let absolute = |path: &str| std::path::absolute(Path::new(path)).map_err(|e| e.to_string());
    let settings = plangraph_cli::env::keeper_settings(env)?;
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let registry = pg_worker_core::writer_hooks::host_registry();
    pg_worker_core::writer_hooks::arm(&cwd, &registry, std::process::Command::new("cargo"))?;
    let mut card_argument = OsString::from("@");
    card_argument.push(absolute(card)?);
    let mut command = pg_worker_core::writer_families::python_command(None);
    command
        .args([
            "-m",
            "plangraph.spawner.cli",
            "spawn",
            "--role",
            "implement",
            "--card",
        ])
        .arg(card_argument)
        .arg("--prompt-file")
        .arg(absolute(prompt)?)
        .env_remove("PG_TOKEN_FILE")
        .envs(settings)
        .stdin(Stdio::null());
    for flag in ["--wait", "--leg"] {
        if let Some(value) = options.remove(flag) {
            command.args([flag, value]);
        }
    }
    pg_worker_core::priority::apply(&mut command, pg_worker_core::priority::Class::AGENT);
    command
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| format!("writer spawner unavailable: {error}"))
}
