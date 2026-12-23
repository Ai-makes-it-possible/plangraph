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
    // Read once: the spawner starts the card the gate was asked about, with the answer on it.
    let text = std::fs::read(card).map_err(|error| format!("read card: {error}"))?;
    let keeper = plangraph_cli::env::keeper_settings(env);
    let text = admit(&keeper, text)?;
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
        .stdin(Stdio::null());
    if keeper.contains_key("PG_TOKEN_FILE") {
        command.envs(&keeper);
    }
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

/// Ask the spec gate for the card's items where the launch enters, before the spawner can forward
/// it, and hand the card on with the answer. A card this cannot parse goes to the spawner as it
/// is, which names the fault.
fn admit(keeper: &BTreeMap<&str, String>, text: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut card: serde_json::Value = serde_json::from_slice(&text).unwrap_or_default();
    if !card.is_object() {
        return Ok(text);
    }
    let inherited = std::env::var("PLANGRAPH_SPAWN_ITEM").ok();
    let keys = pg_worker_core::spec_gate::start_keys(&card, inherited);
    pg_worker_core::spec_gate::forget(&mut card);
    let settings = |name: &str| keeper.get(name).map(Into::into);
    pg_worker_core::spec_gate::admit_card(settings, &mut card, &keys, "hand")?;
    serde_json::to_vec(&card).map_err(|error| error.to_string())
}
