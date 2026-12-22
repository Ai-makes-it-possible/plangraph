//! Repository entry point for the spawner's existing writer placement policy.
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
};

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
    let (card, prompt) = (absolute(card)?, absolute(prompt)?);
    let (card, prompt, _narrowed) = admit(card, prompt)?;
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
        .arg(prompt)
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

/// Refresh due specs once and launch only the admitted members; narrowed files live in the
/// returned directory until the spawner has read them.
fn admit(
    card: PathBuf,
    prompt: PathBuf,
) -> Result<(PathBuf, PathBuf, Option<tempfile::TempDir>), String> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    if !env.contains_key("PG_URL") {
        return Ok((card, prompt, None));
    }
    let read = |path: &Path| std::fs::read_to_string(path).map_err(|e| e.to_string());
    // A card the launcher cannot read is left to the spawner, which names the fault.
    // The spawner reads a card without its byte order mark, so this check does too.
    let text = read(&card)?;
    let Ok(parsed) = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)) else {
        return Ok((card, prompt, None));
    };
    let narrowed = plangraph_cli::spec::admission::admit_launch(&env, &parsed, &read(&prompt)?)?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let replace = |original: PathBuf, name: &str, content: Option<String>| match content {
        Some(content) => {
            let path = dir.path().join(name);
            std::fs::write(&path, content).map_err(|e| e.to_string())?;
            Ok::<_, String>(path)
        }
        None => Ok(original),
    };
    let card = replace(
        card,
        "card.json",
        narrowed.card.map(|card| card.to_string()),
    )?;
    let prompt = replace(prompt, "prompt.txt", narrowed.prompt)?;
    Ok((card, prompt, Some(dir)))
}
