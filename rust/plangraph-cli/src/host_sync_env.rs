//! Create systemd environment files without replacing operator configuration.
use super::Env;

#[path = "host_sync_quota.rs"]
mod quota;
#[path = "host_sync_shadow.rs"]
mod shadow;
#[path = "host_sync_telemetry.rs"]
pub(crate) mod telemetry;
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::Path,
};

pub(super) fn exists(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::other(format!(
            "{} is not a file",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn create(path: &Path, contents: &[u8]) -> io::Result<()> {
    if exists(path)? {
        println!("SAME {}", path.display());
        return Ok(());
    }
    let parent = path.parent().expect("unit environment has a parent");
    pg_worker_core::run::record_io::ensure_private_dir(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(contents)?;
    staged.as_file().sync_all()?;
    match staged.persist_noclobber(path) {
        Ok(_) => println!("CREATED {}", path.display()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists && exists(path)? => {
            println!("SAME {}", path.display());
        }
        Err(error) => return Err(error.error),
    }
    Ok(())
}

fn assignment(key: &str, path: &Path) -> io::Result<String> {
    let value = path
        .to_str()
        .filter(|value| !value.contains(['\n', '\r', '\0']))
        .ok_or_else(|| io::Error::other(format!("invalid path for {key}")))?;
    let value = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    Ok(format!("{key}=\"{value}\"\n"))
}

/// The name of the run folder the collector and the publisher read writer records from.
const RUNS: &str = "PLANGRAPH_THROUGHPUT_RUNS";

/// The run folder of the spawner that uses this home folder.
fn run_folder(home: &Path) -> io::Result<String> {
    let state = pg_worker_core::spawn_state::resolve_state(None, |key| match key {
        "HOME" | "USERPROFILE" => Some(home.into()),
        _ => std::env::var_os(key),
    })
    .map_err(io::Error::other)?;
    assignment(RUNS, &state.join("runs"))
}

/// Append one assignment to an existing file that does not have the name. Every byte already
/// there stays, the file keeps its mode, and the replacement is atomic.
fn add_missing(path: &Path, name: &str, line: &str) -> io::Result<()> {
    let target = fs::canonicalize(path)?;
    let mut contents = fs::read(&target)?;
    let text = String::from_utf8_lossy(&contents).into_owned();
    let named = text.lines().any(|line| {
        line.split_once('=').is_some_and(|(key, _)| {
            let key = key.trim();
            key.strip_prefix("export ").unwrap_or(key).trim() == name
        })
    });
    if named {
        println!("SAME {}", path.display());
        return Ok(());
    }
    let separator = assignment_separator(&text);
    contents.extend_from_slice(separator.as_bytes());
    contents.extend_from_slice(line.as_bytes());
    crate::atomic::write_keeping_permissions(&target, &contents)?;
    println!("UPDATED {}", path.display());
    Ok(())
}

/// Separate an appended assignment from a partial line or a shell continuation.
fn assignment_separator(text: &str) -> &'static str {
    let last = text.lines().last().unwrap_or_default();
    let continuation = (last.len() - last.trim_end_matches('\\').len()) % 2 == 1;
    match (!text.is_empty() && !text.ends_with('\n'), continuation) {
        (true, true) => "\n\n",
        (true, false) | (false, true) => "\n",
        (false, false) => "",
    }
}

/// Serialize telemetry file edits without adding files to the settings directory.
fn throughput_settings_lock(home: &Path) -> io::Result<fs::File> {
    let state = home.join(".local/state/plangraph");
    pg_worker_core::run::record_io::ensure_private_dir(&state)?;
    crate::atomic::lock(&state.join("throughput-settings"))
}

/// Create the environment used by the throughput units and the web publisher, or add the run
/// folder to one that lacks its name.
fn install_throughput(home: &Path, env_file: &Path) -> io::Result<()> {
    let _lock = throughput_settings_lock(home)?;
    let runs = run_folder(home)?;
    if exists(env_file)? {
        telemetry::repair_existing_repository(home, env_file)?;
        return add_missing(env_file, RUNS, &runs);
    }
    let repo = home.join("code/plangraph");
    let origin = super::release::git(&repo, &["remote", "get-url", "origin"])
        .map_err(|_| io::Error::other(format!("cannot read origin for {}", repo.display())))?;
    let repo_id = crate::ci_watch::github::repository(&origin).map_err(io::Error::other)?;
    let mut contents = assignment("PLANGRAPH_THROUGHPUT_REPO", Path::new(&repo_id))?;
    contents.push_str(&format!(
        "PLANGRAPH_THROUGHPUT_PROJECT={}\n",
        crate::throughput::DEFAULT_PROJECT
    ));
    contents.push_str(&assignment(
        "PLANGRAPH_THROUGHPUT_SNAPSHOT",
        &home.join(".local/share/plangraph/plan.snapshot.json"),
    )?);
    contents.push_str(&runs);
    create(env_file, contents.as_bytes())
}

/// Supply sweep path defaults before systemd loads optional site settings.
fn install_worktree_sweep(home: &Path, config: &Path) -> io::Result<()> {
    let repo = home.join("code/plangraph");
    let state = home.join(".local/state/plangraph");
    let paths = [
        ("PG_WORKTREES", home.join("code/plangraph-worktrees")),
        ("PG_CLAUDE_WORKTREES", repo.join(".claude/worktrees")),
        ("PG_RUNS", state.join("runs")),
        ("PG_RUN_WORKTREES", state.join("worktrees")),
        ("PG_REPO", repo),
        ("PG_PINS", config.join("pins.json")),
    ];
    let mut contents = String::new();
    for (key, path) in paths {
        contents.push_str(&assignment(key, &path)?);
    }
    create(&config.join("worktree-sweep.env"), contents.as_bytes())
}

/// Install the unit family's defaults while retaining existing operator files.
pub(crate) fn install(family: &str, home: &Path, args: &[OsString]) -> io::Result<()> {
    // The unit EnvironmentFile= directives use %h/.config.
    let config = home.join(".config/plangraph");
    match (family, args) {
        ("writer-test-postgres", []) => {
            super::test_postgres::install(home, &std::env::current_dir()?)
        }
        ("writer-test-postgres", [flag, project]) if flag == "--project" => {
            super::test_postgres::install(home, Path::new(project))
        }
        ("state-shadow", [] | [_, _]) => shadow::install(home, &config.join("state-shadow")),
        ("state-shadow", _) => Err(io::Error::other(
            "state-shadow expects zero arguments or the two legacy settings paths",
        )),
        ("disk-hygiene", []) => {
            create(
                &config.join("hand-writer-reaper.env"),
                include_bytes!("../../../deploy/systemd/hand-writer-reaper.env.example"),
            )?;
            let env_file = config.join("disk-hygiene-service.env");
            let legacy = config.join("disk-hygiene.env");
            for path in [&env_file, &legacy] {
                if exists(path)? {
                    println!("SAME {}", path.display());
                    return Ok(());
                }
            }
            let repo = home.join("code/plangraph");
            let values = [
                ("PG_REPO", repo.clone()),
                ("PG_WORKTREES", repo.join(".claude/worktrees")),
                ("PG_PINS", config.join("pins.json")),
            ];
            let mut content = String::new();
            for (key, path) in values {
                content.push_str(&assignment(key, &path)?);
            }
            create(&env_file, content.as_bytes())
        }
        ("worktree-sweep", []) => install_worktree_sweep(home, &config),
        ("five-numbers", []) => {
            let rows = telemetry::configure(home, crate::setup::Mode::Apply)?;
            for (setting, status, _) in &rows {
                println!("telemetry {setting} {status}");
            }
            if rows.iter().any(|(_, _, code)| *code != 0) {
                return Err(io::Error::other(
                    "required telemetry settings are unavailable",
                ));
            }
            Ok(())
        }
        ("throughput", []) => install_throughput(home, &home.join(crate::throughput::ENV_FILE)),
        ("quota-alarms", []) => quota::install(home, &config.join("quota-alarms.env")),
        ("keeper-backup", []) => create(
            &config.join("keeper-backup.env"),
            include_bytes!("../../../deploy/systemd/keeper-backup.env.example"),
        ),
        _ => Err(io::Error::other(format!(
            "unknown unit family or unexpected arguments: {family}"
        ))),
    }
}

pub(super) fn run(args: &[OsString]) -> i32 {
    let [family, rest @ ..] = args else {
        eprintln!("usage: host-sync --install-env FAMILY [PLAN_ORDER_SETTINGS ROUTING_SETTINGS]");
        return 2;
    };
    let result = (|| {
        let family = family
            .to_str()
            .ok_or_else(|| io::Error::other("invalid unit family"))?;
        let home = Env::from_process()
            .home
            .ok_or_else(|| io::Error::other("HOME is not set"))?;
        install(family, &home, rest)
    })();
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("FAIL unit environment: {error}");
            1
        }
    }
}
