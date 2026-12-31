//! `plangraph pass`: how a session is told what happened while it waits.
//! Reference: `docs/pass-command.md`.
pub mod folder;
mod report;
mod wait;

use chrono::Utc;
use folder::Folder;
use pg_worker_core::turn_budget::safe_name;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: plangraph pass run [--dir DIR] ROLE NAME COMMAND...
       plangraph pass wait [--dir DIR] ROLE [MINUTES]
       plangraph pass note [--dir DIR] ROLE TEXT... [--urgent]
The folder is --dir, else PLANGRAPH_PASS_DIR, else pass below the state folder of plangraph.";

const VARIABLE: &str = "PLANGRAPH_PASS_DIR";

/// The pass folder of a computer when none is named.
pub fn default_folder(home: &Path) -> PathBuf {
    crate::paths::state(home).join("pass")
}

/// The default folder for a captured command environment.
pub(crate) fn default_folder_in(home: &Path, env: &BTreeMap<String, String>) -> PathBuf {
    crate::paths::state_from_env(home, env).join("pass")
}

/// `plangraph pass …`: exit 0 when done, 2 when refused.
pub fn run(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    if matches!(
        args.first().map(String::as_str),
        None | Some("--help" | "-h")
    ) {
        println!("{USAGE}");
        return if args.is_empty() { 2 } else { 0 };
    }
    match command(home, env, args) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("refused: {message}");
            2
        }
    }
}

/// Check every name before anything is written.
fn command(home: &Path, env: &BTreeMap<String, String>, args: &[String]) -> Result<(), String> {
    let usage = || USAGE.to_owned();
    let (verb, mut rest) = args.split_first().ok_or_else(usage)?;
    let mut named = None;
    if let [flag, values @ ..] = rest {
        if flag == "--dir" {
            let (dir, after) = values
                .split_first()
                .filter(|(dir, _)| !dir.is_empty())
                .ok_or_else(usage)?;
            named = Some(PathBuf::from(dir));
            rest = after;
        }
    }
    let folder = Folder(named.unwrap_or_else(|| {
        env.get(VARIABLE)
            .filter(|value| !value.is_empty())
            .map_or_else(|| default_folder(home), PathBuf::from)
    }));
    let safe = |what: &str, name: &str| {
        safe_name(name)
            .then_some(())
            .ok_or_else(|| format!("{what} takes only letters, digits, '.', '_' and '-'"))
    };
    let (role, rest) = rest.split_first().ok_or_else(usage)?;
    safe("ROLE", role)?;
    match verb.as_str() {
        "run" | "report" => {
            let (name, command) = rest.split_first().ok_or_else(usage)?;
            safe("NAME", name)?;
            if command.is_empty() {
                return Err(usage());
            }
            if verb == "run" {
                report::start(&folder, role, name, command)
            } else {
                report::report(&folder, role, name, command)
            }
        }
        "wait" => {
            let minutes = match rest {
                [] => wait::STEP_MINUTES,
                [minutes] => minutes
                    .parse()
                    .ok()
                    .filter(|minutes| (1..=24 * 60).contains(minutes))
                    .ok_or_else(usage)?,
                _ => return Err(usage()),
            };
            wait::wait(&folder, role, minutes)
        }
        "note" => note(&folder, role, rest),
        _ => Err(usage()),
    }
}

/// One line for the role; with `--urgent` the urgent file gets it too.
fn note(folder: &Folder, role: &str, words: &[String]) -> Result<(), String> {
    let urgent = words.iter().any(|word| word == "--urgent");
    let text: Vec<&str> = words
        .iter()
        .filter(|word| *word != "--urgent")
        .map(String::as_str)
        .collect();
    if text.is_empty() {
        return Err(USAGE.into());
    }
    let line = format!("{} {}", folder::clock(Utc::now()), text.join(" "));
    let failed = |error: std::io::Error| format!("cannot write the note: {error}");
    folder.create().map_err(failed)?;
    folder::append(&folder.file(role, "events"), &line).map_err(failed)?;
    if urgent {
        folder::append(&folder.file(role, "urgent"), &line).map_err(failed)?;
    }
    Ok(())
}
