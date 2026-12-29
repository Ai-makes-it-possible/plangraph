//! Read process identities and command lines while preserving partially readable entries.
use crate::agent_view_programs::{classify, item_key, Agent};
use crate::agent_view_waits::{wait_of, Wait};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::Path,
};

/// The measurement beside the scan has the same limit.
/// Of a command line, a brief or a registry file, as much as is read.
const BYTES: u64 = 262_144;
pub(super) struct Process {
    pub(super) parent: u32,
    pub(super) start: u64,
    pub(super) agent: Option<Agent>,
    pub(super) item: Option<String>,
    /// What its command line says that an agent above it waits for.
    pub(super) wait: Option<Wait>,
}

/// The first bytes of a regular file or of a process table entry, as text.
pub(super) fn text(path: &Path) -> Option<String> {
    read_text(path).ok()
}

/// Read bounded process text, keeping the reason a live entry could not be read.
fn read_text(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(BYTES).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Parent and start time of one process; a process that has exited is none.
fn stat(line: &str) -> io::Result<Option<(u32, u64)>> {
    let parsed = || {
        let fields: Vec<_> = line.rsplit_once(')')?.1.split_ascii_whitespace().collect();
        if matches!(*fields.first()?, "Z" | "X") {
            return Some(None);
        }
        Some(Some((
            fields.get(1)?.parse().ok()?,
            fields.get(19)?.parse().ok()?,
        )))
    };
    parsed().ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(unix)]
pub(super) fn hidden_by_proc(error: &io::Error, owner: u32, collector: u32) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied && owner != collector
}

fn entry_error(folder: &Path, error: io::Error, incomplete: &mut Option<io::Error>) {
    let metadata = fs::metadata(folder);
    if metadata
        .as_ref()
        .is_err_and(|gone| gone.kind() == io::ErrorKind::NotFound)
    {
        return;
    }
    #[cfg(unix)]
    if let Ok(meta) = metadata {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid reads the collector's effective user ID.
        if hidden_by_proc(&error, meta.uid(), unsafe { libc::geteuid() }) {
            return;
        }
    }
    incomplete.get_or_insert(error);
}

/// The processes of the table and the first unreadable entry that did not disappear.
pub(super) fn table(proc: &Path) -> io::Result<(HashMap<u32, Process>, Option<io::Error>)> {
    let mut found = HashMap::new();
    let mut incomplete = None;
    for entry in fs::read_dir(proc)? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        let folder = entry.path();
        let (parent, start) = match read_text(&folder.join("stat")).and_then(|line| stat(&line)) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(error) => {
                entry_error(&folder, error, &mut incomplete);
                continue;
            }
        };
        let line = read_text(&folder.join("cmdline")).unwrap_or_else(|error| {
            entry_error(&folder, error, &mut incomplete);
            String::new()
        });
        let argv: Vec<_> = line.split_terminator('\0').map(str::to_owned).collect();
        let agent = classify(&argv);
        let item = agent
            .is_some()
            .then(|| {
                argv.iter()
                    .find_map(|word| item_key(word))
                    .map(str::to_owned)
            })
            .flatten();
        let process = Process {
            parent,
            start,
            wait: agent.is_none().then(|| wait_of(&argv)).flatten(),
            agent,
            item,
        };
        found.insert(pid, process);
    }
    Ok((found, incomplete))
}
