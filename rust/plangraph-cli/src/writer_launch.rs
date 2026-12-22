//! Repository entry point for the spawner's existing writer placement policy.
use std::{collections::BTreeMap, ffi::OsString, path::Path, process::Stdio};

const USAGE: &str =
    "usage: plangraph spawn-writer --card FILE --prompt-file FILE [--wait SECONDS] [--leg LEG]";

/// Pass the assignment unchanged to implement admission on the invoking spawner.
pub(crate) fn run(args: &[String]) -> i32 {
    match launch(args) {
        Ok(code) => code,
        Err(reason) => {
            eprintln!("{reason}");
            2
        }
    }
}

/// Let the spawner own routing, placement and the receipt for the entire launch.
fn launch(args: &[String]) -> Result<i32, String> {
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
    let card = absolute(card)?;
    admit(&card)?;
    let mut card_argument = OsString::from("@");
    card_argument.push(card);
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
/// `lane-admit`, and a card this cannot read is left to the spawner, which names the fault.
fn admit(card: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(card).unwrap_or_default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let card: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    if card["run_kind"] == "native-codex" {
        return Ok(());
    }
    let members = card["item_keys"].as_array().into_iter().flatten();
    let mut keys: Vec<String> = [&card["item_key"], &card["item"]]
        .into_iter()
        .chain(members)
        .filter_map(|key| key.as_str().filter(|key| !key.is_empty()))
        .map(str::to_owned)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    pg_worker_core::spec_gate::admit(&keys, "hand")
}
