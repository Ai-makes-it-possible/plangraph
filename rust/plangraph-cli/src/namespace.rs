//! `plangraph namespace`: the listed moves away from the AutoOS names, after their imports.
//! Only `state` rows are moved. Secret, container and operator rows are reported, never touched.
use crate::{
    atomic, paths,
    setup::{self, Mode},
};
use serde::Deserialize;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

#[path = "namespace_transaction.rs"]
mod transaction;
use transaction::{symlink, Link, Transaction};

const USAGE: &str = "usage: plangraph namespace inventory|check|apply [--dry-run]|apply --yes";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    State,
    Secret,
    Container,
    Operator,
}
/// The proof an import leaves below `new`, needed while legacy content is still in use.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    pub command: String,
    pub marker: String,
    /// Legacy files that need the proof; none listed means any legacy content.
    #[serde(default)]
    pub holds: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub old: String,
    pub new: String,
    pub kind: Kind,
    pub consumers: Vec<String>,
    #[serde(default)]
    pub import: Option<Import>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gate {
    pub task: String,
    pub requires: Vec<String>,
    pub gates: Vec<String>,
}

struct Row {
    entry: Entry,
    olds: Vec<PathBuf>,
    new: PathBuf,
}

/// `@STATE@/x` is below the XDG state directory, and older tools also wrote it below home.
fn places(home: &Path, state: &Path, text: &str) -> io::Result<Vec<PathBuf>> {
    let (base, rest) = match text.strip_prefix("@STATE@/") {
        Some(rest) => (state, rest),
        None => (home, text),
    };
    let plain = Path::new(rest)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if rest.is_empty() || !plain {
        return Err(io::Error::other(format!("unsafe manifest path {text}")));
    }
    let mut places = vec![base.join(rest)];
    let below_home = home.join(".local/state").join(rest);
    if text.starts_with("@STATE@/") && below_home != places[0] {
        places.push(below_home);
    }
    Ok(places)
}

fn rows(home: &Path, state: &Path, manifest: &str) -> io::Result<Vec<Row>> {
    let manifest: setup::Manifest = toml::from_str(manifest)
        .map_err(|error| io::Error::other(format!("invalid manifest: {error}")))?;
    let mut rows = Vec::new();
    for entry in manifest.namespace {
        let olds = places(home, state, &entry.old)?;
        let new = places(home, state, &entry.new)?.swap_remove(0);
        rows.push(Row { entry, olds, new });
    }
    // A moved row that holds another row would move names nobody classified.
    for row in rows.iter().filter(|row| row.entry.kind == Kind::State) {
        let holds =
            |other: &Row| other.olds[0] != row.olds[0] && other.olds[0].starts_with(&row.olds[0]);
        if rows.iter().any(holds) {
            return Err(io::Error::other(format!("{} is a root", row.entry.name)));
        }
    }
    Ok(rows)
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
/// Refuse a link anywhere on the way to a path this command writes.
fn unlinked(path: &Path) -> io::Result<()> {
    for part in path.ancestors() {
        if present(part)? && fs::symlink_metadata(part)?.file_type().is_symlink() {
            return Err(io::Error::other(format!("link at {}", part.display())));
        }
    }
    Ok(())
}
fn same(old: &Path, new: &Path) -> io::Result<bool> {
    Ok(present(old)? && present(new)? && fs::canonicalize(old)? == fs::canonicalize(new)?)
}

fn missing_import(rows: &[Row]) -> io::Result<Option<String>> {
    for row in rows {
        let Some(import) = &row.entry.import else {
            continue;
        };
        for old in &row.olds {
            if !present(old)? || same(old, &row.new)? {
                continue;
            }
            let mut needed = import.holds.is_empty();
            for file in &import.holds {
                needed |= present(&old.join(file))?;
            }
            let marker = row.new.join(&import.marker);
            if needed && !fs::symlink_metadata(marker).is_ok_and(|meta| meta.is_file()) {
                let (name, command) = (&row.entry.name, &import.command);
                return Ok(Some(format!("{name}: run `{command}` first")));
            }
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn private(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(path)?;
    let wanted = if meta.is_dir() { 0o700 } else { 0o600 };
    if meta.file_type().is_symlink() || meta.permissions().mode() & 0o777 != wanted {
        return Ok(false);
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            if !private(&entry?.path())? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
/// Mode bits say nothing about an access list, so only the operator can attest it.
#[cfg(not(unix))]
fn private(_: &Path) -> io::Result<bool> {
    Ok(false)
}

fn reported(entry: &Entry, old: &Path, new: &Path) -> io::Result<&'static str> {
    let done = !present(old)? || (same(old, new)? && (entry.kind != Kind::Secret || private(new)?));
    Ok(if done { "skipped" } else { "operator-only" })
}

/// A free name for a legacy copy whose content the import already took over.
fn archive(new: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = new.with_file_name("legacy-namespace");
    unlinked(&dir)?;
    let mut target = dir.join(name);
    let mut number = 0;
    while present(&target)? {
        number += 1;
        target = dir.join(format!("{name}.{number}"));
    }
    Ok(target)
}

fn action(
    row: &Row,
    old: &Path,
    mode: Mode,
    done: &mut Transaction,
    link: Link,
) -> io::Result<&'static str> {
    let new = &row.new;
    if row.entry.kind != Kind::State {
        return reported(&row.entry, old, new);
    }
    unlinked(new)?;
    let (source, there) = (present(old)?, present(new)?);
    if same(old, new)? || (!source && !there) {
        return Ok("skipped");
    }
    let parent = old.parent().ok_or_else(|| io::Error::other("no parent"))?;
    unlinked(parent)?;
    // A cut-off move left the old directory behind; a fresh host never had one.
    if !source && !parent.is_dir() {
        return Ok("skipped");
    }
    if source && fs::symlink_metadata(old)?.file_type().is_symlink() {
        return Err(io::Error::other("the old name is another link"));
    }
    if source && there && row.entry.import.is_none() {
        return Err(io::Error::other("two copies, reconcile by hand"));
    }
    match mode {
        Mode::Check => return Ok("drift"),
        Mode::DryRun if !source => return Ok("would-link"),
        Mode::DryRun if there => return Ok("would-archive"),
        Mode::DryRun => return Ok("would-move"),
        Mode::Apply => (),
    }
    if source {
        let target = if there {
            archive(new, &row.entry.name)?
        } else {
            new.clone()
        };
        fs::create_dir_all(
            target
                .parent()
                .ok_or_else(|| io::Error::other("no parent"))?,
        )?;
        done.rename(old, &target)?;
    }
    done.link(new, old, link)?;
    Ok(if source { "moved" } else { "linked" })
}

pub fn run(home: &Path, state: &Path, manifest: &str, mode: Mode) -> (i32, Vec<String>) {
    run_with(home, state, manifest, mode, symlink)
}

fn run_with(
    home: &Path,
    state: &Path,
    manifest: &str,
    mode: Mode,
    link: Link,
) -> (i32, Vec<String>) {
    let refused = |why: String| (2, vec![format!("namespace refused: {why}")]);
    if !home.is_absolute() || !state.is_absolute() {
        return refused("absolute roots required".into());
    }
    let rows = match rows(home, state, manifest) {
        Ok(rows) => rows,
        Err(error) => return refused(error.to_string()),
    };
    let blocked = || match missing_import(&rows) {
        Ok(why) => why,
        Err(error) => Some(error.to_string()),
    };
    // Before the lock, so a refusal writes nothing, and again under it.
    if let Some(why) = blocked() {
        return refused(why);
    }
    // The lock the imports take; only a real move takes it.
    let _lock = if mode == Mode::Apply {
        let dir = state.join("plangraph");
        let locked =
            fs::create_dir_all(&dir).and_then(|()| atomic::lock(&dir.join("namespace-migration")));
        match locked {
            Ok(lock) => Some(lock),
            Err(error) => return refused(format!("migration busy: {error}")),
        }
    } else {
        None
    };
    if let Some(why) = blocked() {
        return refused(why);
    }
    let (mut code, mut lines, mut done) = (0, Vec::new(), Transaction::default());
    'rows: for row in &rows {
        for old in &row.olds {
            let name = &row.entry.name;
            match action(row, old, mode, &mut done, link) {
                Ok(status) => {
                    if mode == Mode::Check && status != "skipped" {
                        code = 1;
                    }
                    lines.push(format!("namespace {name} {status}"));
                }
                Err(error) => {
                    code = 2;
                    lines.push(format!("namespace {name} refused: {error}"));
                    break 'rows;
                }
            }
        }
    }
    if code == 2 && !done.is_empty() {
        code = 3;
        lines.push(if done.rollback() {
            "namespace rollback restored the completed moves".into()
        } else {
            "namespace rollback refused a concurrent change; data retained".into()
        });
    }
    (code, lines)
}

fn inventory() -> i32 {
    let manifest: setup::Manifest = match toml::from_str(setup::MANIFEST) {
        Ok(manifest) => manifest,
        Err(error) => {
            eprintln!("namespace refused: invalid manifest: {error}");
            return 2;
        }
    };
    for entry in manifest.namespace {
        let kind = format!("{:?}", entry.kind).to_lowercase();
        println!(
            "{} {} -> {} kind={kind} consumers={}",
            entry.name,
            entry.old,
            entry.new,
            entry.consumers.join(",")
        );
    }
    for gate in manifest.operator_tasks {
        let (requires, gates) = (gate.requires.join(","), gate.gates.join(","));
        println!("{} requires={requires} gates={gates}", gate.task);
    }
    0
}

pub fn cli(args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mode = match args[..] {
        ["inventory"] => return inventory(),
        ["check"] => Mode::Check,
        ["apply"] | ["apply", "--dry-run"] => Mode::DryRun,
        ["apply", "--yes"] => Mode::Apply,
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let Some(home) = home.map(PathBuf::from) else {
        eprintln!("namespace refused: HOME is unset");
        return 2;
    };
    let state = paths::state(&home);
    let (code, lines) = run(
        &home,
        state.parent().unwrap_or(&state),
        setup::MANIFEST,
        mode,
    );
    for line in lines {
        println!("{line}");
    }
    code
}

#[cfg(all(test, target_os = "linux"))]
#[path = "namespace_tests.rs"]
mod tests;
