//! Repository entry point for the spawner's existing writer placement policy.
use std::{collections::BTreeMap, ffi::OsString, io::Write, path::Path, process::Stdio};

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
    // Read once: the spawner starts the card the gate was asked about.
    let text = std::fs::read(card).map_err(|error| format!("read card: {error}"))?;
    admit(env, &text)?;
    let mut input = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    input.write_all(&text).map_err(|error| error.to_string())?;
    let mut card_argument = OsString::from("@");
    card_argument.push(input.path());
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
        .envs(plangraph_cli::env::keeper_settings(env))
        .stdin(Stdio::null());
    for flag in ["--wait", "--leg"] {
        if let Some(value) = options.remove(flag) {
            command.args([flag, value]);
        }
    }
    command
        .status()
        .map(|status| status.code().unwrap_or(1))
        .map_err(|error| format!("writer spawner unavailable: {error}"))
}

/// Ask the spec gate for the card's items. A native writer is asked by the spawner's
/// `lane-admit`, and a card this cannot parse is left to the spawner, which names the fault.
fn admit(env: &BTreeMap<String, String>, text: &[u8]) -> Result<(), String> {
    let card: serde_json::Value = serde_json::from_slice(text).unwrap_or_default();
    if !card.is_object() || card["run_kind"] == "native-codex" {
        return Ok(());
    }
    let inherited = std::env::var("PLANGRAPH_SPAWN_ITEM").ok();
    let keys = pg_worker_core::spec_gate::start_keys(&card, inherited);
    // A checkout that is gone cannot start, so nothing is asked about it.
    let gone = |path: &str| !Path::new(path).is_dir();
    for field in ["cwd", "repo"] {
        if !keys.is_empty() && card[field].as_str().is_some_and(gone) {
            return Err(format!("card.{field} must name an existing directory"));
        }
    }
    pg_worker_core::spec_gate::admit(|name| env.get(name).map(Into::into), &keys, "hand").map(drop)
}
