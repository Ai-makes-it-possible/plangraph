//! Name OpenCode to the spawner where its installer put it outside the PATH the daemon searches.
//! The line goes into the computer's `plangraph.env`, which the spawner unit reads and the host
//! profile projects into; the daemon's readiness check and launch both read it.

use super::{apply, Entry, Mode};
use pg_worker_core::env_check::find_cli;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const COMPONENT: &str = "opencode-path";
const KEY: &str = "PLANGRAPH_OPENCODE_BIN";
const ENV_FILE: &str = ".config/plangraph/plangraph.env";
/// Where OpenCode's own installer puts it.
const INSTALLER_DIR: &str = ".opencode/bin";
const UNIT: &str = include_str!("../../../deploy/systemd/pg-spawnd-serve.service");

/// The exit code and rows of the step; no row where there is nothing to name.
pub(super) fn run(home: &Path, mode: Mode) -> (i32, Vec<String>) {
    let row = |status: String| format!("{COMPONENT} {ENV_FILE} {status}");
    let written = unseen(home).and_then(|found| found.map(|p| name(home, &p, mode)).transpose());
    match written {
        Ok(None | Some("skipped")) => (0, Vec::new()),
        Ok(Some(status)) => (i32::from(status == "drift"), vec![row(status.into())]),
        Err(error) => (2, vec![row(format!("refused {error}"))]),
    }
}

/// The OpenCode file the daemon cannot find by itself, unless the computer's environment already
/// names one. The PATH judged is the daemon's, never the caller's: an interactive shell often
/// holds the installer's folder.
fn unseen(home: &Path) -> Result<Option<PathBuf>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let text = match fs::read_to_string(home.join(ENV_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        read => read.map_err(|error| error.to_string())?,
    };
    let set = crate::env::parse(&text)?;
    if set.contains_key(KEY) {
        return Ok(None);
    }
    let searched = std::env::join_paths(daemon_dirs(home, set.get("PATH")))
        .map_err(|error| error.to_string())?;
    if find_cli("opencode", Some(&searched)).is_some() {
        return Ok(None);
    }
    Ok(find_cli(
        "opencode",
        Some(home.join(INSTALLER_DIR).as_os_str()),
    ))
}

/// The folders the spawner looks in: the computer's own PATH, else the unit's, then the user's
/// tool folder and the Node versions a launch adds.
fn daemon_dirs(home: &Path, own: Option<&String>) -> Vec<PathBuf> {
    let unit = || {
        UNIT.lines()
            .find_map(|line| line.strip_prefix("Environment=PATH="))
            .unwrap_or_default()
            .replace("%h", &home.to_string_lossy())
    };
    let path = own.cloned().unwrap_or_else(unit);
    let node = fs::read_dir(home.join(".nvm/versions/node"));
    std::env::split_paths(&path)
        .chain([home.join(".local/bin")])
        .chain(
            node.into_iter()
                .flatten()
                .flatten()
                .map(|version| version.path().join("bin")),
        )
        .collect()
}

/// Add the line through the manifest's own `env` rule, which keeps every line already there.
fn name(home: &Path, program: &Path, mode: Mode) -> Result<&'static str, String> {
    let entry = Entry {
        platforms: Vec::new(),
        architectures: Vec::new(),
        explicit: false,
        component: COMPONENT.into(),
        target: ENV_FILE.into(),
        format: "env".into(),
        content: format!("{KEY}={}\n", program.display()),
        artifact: None,
    };
    apply(home, &home.join(ENV_FILE), &entry, mode)
}
