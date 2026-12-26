//! Resolve shell paths against known directories without executing expansions.
use super::{home, Config};
use crate::{shell_argv::DirectoryBuiltin, shell_directory::ShellDirectories, shell_words};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

#[derive(Clone)]
pub(super) struct Context<'a> {
    policy: &'a Config,
    clones: Vec<PathBuf>,
    pub(super) dirs: ShellDirectories,
    vars: BTreeMap<String, Option<String>>,
    home: PathBuf,
}

impl<'a> Context<'a> {
    /// Record only known clone roots, rebasing aliases to their physical directories.
    pub(super) fn new(policy: &'a Config, cwd: &Path) -> io::Result<Self> {
        let clones = policy
            .clones
            .iter()
            .filter_map(|path| {
                let root = path.canonicalize().ok()?;
                root.join(".git").exists().then_some(root)
            })
            .collect();
        Ok(Self {
            policy,
            clones,
            dirs: ShellDirectories::new(cwd.canonicalize().ok()),
            vars: BTreeMap::new(),
            home: home()?,
        })
    }

    /// Apply an explicit per-tool cwd before reading relative paths.
    pub(super) fn with_workdir(mut self, cwd: Option<&str>) -> Self {
        if let Some(cwd) = cwd {
            self.change(DirectoryBuiltin::Cd(cwd, true));
        }
        self
    }

    /// Resolve a directory change using shared Bash directory semantics.
    pub(super) fn change(&mut self, action: DirectoryBuiltin<'_>) {
        let mut dirs = self.dirs.clone();
        dirs.apply(action, |word| self.expand(word).map(PathBuf::from));
        self.dirs = dirs;
    }

    /// Apply literal assignments; unresolved values stay unknown for subsequent commands.
    pub(super) fn assign(&mut self, words: &[String]) {
        for word in words.iter().filter(|word| shell_words::is_assignment(word)) {
            let (name, value) = word.split_once('=').expect("assignment");
            self.vars.insert(name.into(), self.expand(value));
        }
    }

    /// Stop trusting values changed by input-dependent shell builtins.
    pub(super) fn forget(&mut self, names: &[&str]) {
        for name in names.iter().filter(|name| !name.starts_with('-')) {
            self.vars.insert((*name).into(), None);
        }
    }

    /// Expand only literal tilde and previously established scalar variables.
    fn expand(&self, word: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = word;
        if let Some(suffix) = word.strip_prefix('~') {
            if !suffix.is_empty() && !suffix.starts_with('/') {
                return None;
            }
            out.push_str(self.home.to_str()?);
            rest = suffix;
        }
        while let Some((before, after)) = rest.split_once('$') {
            if let Some(literal) = before.strip_suffix('\0') {
                out.push_str(literal);
                out.push('$');
                rest = after;
                continue;
            }
            out.push_str(before);
            let (name, suffix) = if let Some(braced) = after.strip_prefix('{') {
                braced.split_once('}')?
            } else {
                let end = after
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(after.len());
                after.split_at(end)
            };
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            let value = match self.vars.get(name) {
                Some(value) => value.clone()?,
                None => env::var(name).ok()?,
            };
            out.push_str(&value);
            rest = suffix;
        }
        out.push_str(rest);
        Some(out.replace('\0', ""))
    }

    /// Resolve a file operand without guessing at shell patterns or failed expansion.
    pub(super) fn resolve(&self, word: &str) -> Option<PathBuf> {
        let path = self.expand(word)?;
        if path.is_empty() || path.contains(['*', '?', '[', ']', '\0', '`']) {
            return None;
        }
        resolve_links(&self.dirs.resolve(Path::new(&path))?, 0).ok()
    }

    /// Runtime-managed clone roots are exempt only after link resolution.
    pub(super) fn watched(&self, path: &Path) -> bool {
        !self.clones.iter().any(|clone| path.starts_with(clone))
    }

    /// Find a bare executable through PATH, keeping user-managed binary roots in scope.
    pub(super) fn command(&self, verb: &str) -> Option<PathBuf> {
        self.path_dirs()
            .find_map(|dir| {
                let path = dir.join(verb);
                let stat = fs::metadata(&path).ok()?;
                (stat.is_file() && executable(&stat)).then_some(path)
            })
            .filter(|path| {
                path.starts_with(&self.home)
                    || self
                        .policy
                        .watch_roots
                        .iter()
                        .any(|root| path.starts_with(root))
            })
            .and_then(|path| resolve_links(&path, 0).ok())
    }

    /// Is this a new file in a directory shell commands are loaded from?
    pub(super) fn in_path(&self, file: &Path) -> bool {
        self.path_dirs()
            .any(|folder| folder == file.parent().unwrap_or(file))
    }

    /// PATH entries are interpreted relative to the current command directory.
    fn path_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        let paths = match self.vars.get("PATH") {
            Some(value) => value.as_ref().map(OsStr::new).map(OsStr::to_os_string),
            None => env::var_os("PATH"),
        };
        paths
            .into_iter()
            .flat_map(|value| env::split_paths(&value).collect::<Vec<_>>())
            .filter_map(|path| self.dirs.resolve(&path))
            .filter_map(|path| resolve_links(&path, 0).ok())
    }
}

/// Resolve existing links, including a dangling link to a file about to be created.
fn resolve_links(path: &Path, depth: usize) -> io::Result<PathBuf> {
    if depth == 40 {
        return Err(io::Error::other("too many links"));
    }
    let mut real = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                real.pop();
            }
            Component::CurDir => {}
            Component::Normal(name) => {
                let next = real.join(name);
                match fs::symlink_metadata(&next) {
                    Ok(stat) if stat.is_symlink() => {
                        real = resolve_links(&real.join(fs::read_link(&next)?), depth + 1)?;
                    }
                    Ok(_) => real = next,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => real = next,
                    Err(err) => return Err(err),
                }
            }
            root => real.push(root),
        }
    }
    Ok(real)
}

/// Return true for shell, interpreter or notebook source suffixes.
pub(super) fn script_suffix(path: &Path) -> bool {
    pg_policy::blocked_suffix(path)
        || path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|suffix| {
                matches!(
                    suffix.to_ascii_lowercase().as_str(),
                    "zsh"
                        | "ksh"
                        | "fish"
                        | "pl"
                        | "rb"
                        | "lua"
                        | "r"
                        | "ps1"
                        | "bat"
                        | "cmd"
                        | "ipynb"
                )
            })
}

/// Classify by suffix, execute bits, or the first two bytes of a regular file.
pub fn is_script(path: &Path) -> io::Result<bool> {
    if script_suffix(path) {
        return Ok(true);
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    if executable(&metadata) {
        return Ok(true);
    }
    let mut prefix = [0; 2];
    match File::open(path)?.read_exact(&mut prefix) {
        Ok(()) => Ok(prefix == *b"#!"),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Permission classification is available for the Unix hosts that run this hook.
fn executable(metadata: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        false
    }
}
