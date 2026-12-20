//! Claude project directories: the project slug each belongs to and its memory files.
use crate::memory_file::{slugify, INDEX_FILE, MAX_FILE_BYTES};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

/// Transcript lines read per file and transcripts tried per directory while
/// looking for the launch directory; bounded so a scan never reads whole logs.
const LINES_PER_TRANSCRIPT: usize = 200;
const TRANSCRIPTS_TRIED: usize = 20;
const MAX_LINE: u64 = 1024 * 1024;

/// Claude names a project directory after its launch path, with every character
/// other than an ASCII letter or digit replaced by `-`.
pub fn encode(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn trim_separators(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
}

/// Slug of a launch directory: `global` for the home directory, else its last
/// path component. Separators compare equal, so a Windows home may be given
/// with forward slashes (a backslash is awkward in a systemd environment file).
pub fn slug_for(cwd: &str, home: &str) -> Option<String> {
    let cwd = trim_separators(cwd);
    let same = |a: &str, b: &str| {
        a.replace('\\', "/")
            .eq_ignore_ascii_case(&b.replace('\\', "/"))
    };
    if !home.is_empty() && same(cwd, trim_separators(home)) {
        return Some("global".into());
    }
    let base = cwd.rsplit(['/', '\\']).find(|s| !s.is_empty())?;
    Some(slugify(base)).filter(|s| !s.is_empty())
}

fn first_cwd(transcript: &Path) -> Option<String> {
    let mut reader = BufReader::new(fs::File::open(transcript).ok()?);
    for _ in 0..LINES_PER_TRANSCRIPT {
        let mut line = Vec::new();
        let read = (&mut reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .ok()?;
        if read == 0 || (read as u64 == MAX_LINE && line.last() != Some(&b'\n')) {
            return None;
        }
        let value: serde_json::Value = match serde_json::from_slice(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(cwd) = value.get("cwd").and_then(|v| v.as_str()) {
            return Some(cwd.to_owned());
        }
    }
    None
}

/// Project slug of one Claude project directory, from the launch `cwd` its
/// transcripts record. Only a cwd that encodes back to the directory name counts
/// (a session may move into a worktree later); without one the answer is None,
/// never a guess from the name, because the encoding is not reversible.
pub fn project_slug(dir: &Path, home: &str) -> Option<String> {
    let name = dir.file_name()?.to_str()?;
    let mut transcripts: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    transcripts.sort();
    transcripts
        .iter()
        .take(TRANSCRIPTS_TRIED)
        .filter_map(|t| first_cwd(t))
        .find(|cwd| encode(cwd) == name)
        .and_then(|cwd| slug_for(&cwd, home))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryDir {
    /// The Claude project directory name (provenance in each record's source path).
    pub dir_name: String,
    pub path: PathBuf,
    pub project: Option<String>,
}

/// Every `<root>/<project dir>/memory` directory, sorted by project directory name.
/// A symlinked project directory or `memory` directory is never traversed.
pub fn memory_dirs(root: &Path, home: &str) -> io::Result<Vec<MemoryDir>> {
    let inventory = discover_memory_dirs(root, home)?;
    match inventory.unreadable.into_values().next() {
        Some(error) => Err(error),
        None => Ok(inventory.dirs),
    }
}

/// Discovery records unreadable project entries separately from absent memory directories.
#[derive(Default)]
pub(crate) struct MemoryInventory {
    pub dirs: Vec<MemoryDir>,
    pub unreadable: BTreeMap<String, io::Error>,
}

/// Inventory known projects while reporting errors scoped to each discoverable entry.
pub(crate) fn discover_memory_dirs(root: &Path, home: &str) -> io::Result<MemoryInventory> {
    let mut inventory = MemoryInventory::default();
    for entry in fs::read_dir(root)? {
        let project_dir = entry?.path();
        let Some(dir_name) = project_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let memory = project_dir.join("memory");
        match is_directory(&project_dir).and_then(|present| {
            if present {
                is_directory(&memory)
            } else {
                Ok(false)
            }
        }) {
            Ok(true) => inventory.dirs.push(MemoryDir {
                dir_name: dir_name.to_owned(),
                project: project_slug(&project_dir, home),
                path: memory,
            }),
            Ok(false) => {}
            Err(error) => {
                inventory.unreadable.insert(dir_name.to_owned(), error);
            }
        }
    }
    inventory.dirs.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
    Ok(inventory)
}

/// A real directory exists if its metadata is available without following a symlink.
pub(crate) fn is_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub type Files = (Vec<(String, Vec<u8>)>, Vec<String>);

/// Memory files of one directory: `(name, bytes)` for every regular `*.md` file
/// except the index, sorted by name, and the names of everything else (excluded).
/// A symlink is excluded by name and never opened, so its target is not read.
/// Bytes are read up to one byte past the import limit, so a huge file still
/// reports TooLarge without being read whole.
pub fn memory_files(dir: &Path) -> io::Result<Files> {
    let mut files = Vec::new();
    let mut excluded = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                excluded.push(name);
                continue;
            }
            Err(error) => return Err(error),
        };
        if name == INDEX_FILE
            || !name.ends_with(".md")
            || !metadata.is_file()
            || metadata.file_type().is_symlink()
        {
            excluded.push(name);
            continue;
        }
        let mut bytes = Vec::new();
        match fs::File::open(&path) {
            Ok(file) => {
                file.take(MAX_FILE_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                excluded.push(name);
                continue;
            }
            Err(error) => return Err(error),
        }
        files.push((name, bytes));
    }
    files.sort();
    excluded.sort();
    Ok((files, excluded))
}

#[cfg(test)]
#[path = "claude_dir_tests.rs"]
pub(crate) mod tests;
