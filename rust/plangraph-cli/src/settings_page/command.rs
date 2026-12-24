//! `plangraph settings-export`: write the settings document by hand.
use super::{document, Inputs};
use std::{fs, path::Path};

const USAGE: &str = "plangraph settings-export --tree DIR --out FILE [--agents FILE]";

/// Run the command; 2 where nothing was written.
pub fn run(args: &[String]) -> i32 {
    match export(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("settings-export: {error}");
            2
        }
    }
}

/// Parse the arguments and write the document.
fn export(args: &[String]) -> Result<(), String> {
    let (tree, out, agents) = match args {
        [t, tree, o, out] if t == "--tree" && o == "--out" => (tree, out, None),
        [t, tree, o, out, a, agents] if t == "--tree" && o == "--out" && a == "--agents" => {
            (tree, out, Some(agents))
        }
        _ => return Err(USAGE.into()),
    };
    let agents = agents
        .map(|path| fs::read(path).map_err(|e| format!("agents: {}", e.kind())))
        .transpose()?;
    let env = std::env::vars().collect();
    let previous = fs::read(out).ok();
    let document = document(&Inputs {
        tree: Path::new(tree),
        env: &env,
        agents: agents.as_deref(),
        previous: previous.as_deref(),
        now: chrono::Utc::now(),
    })
    .ok_or("the tree has no list of settings")?;
    crate::atomic::write(Path::new(out), document.to_string().as_bytes())
        .map_err(|e| format!("out: {}", e.kind()))
}
