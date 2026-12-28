//! Locate the owner of a named batch review and read its record and artifact together.
use pg_worker_core::run::{
    chain_record::{batch_vote, batch_vote_entries, BatchVote},
    record::valid_run_id,
    record_file::MAX_RECORD_BYTES,
    review_signal::is_origin_copy,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
pub(crate) struct Sources {
    pub(crate) local_runs: Option<PathBuf>,
    pub(crate) local_host: Option<String>,
    pub(crate) mirror: Option<PathBuf>,
    pub(crate) uid: u32,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Writer {
    host: String,
    id: String,
    seat: String,
    repository: String,
    items: Vec<String>,
}

pub(crate) type Index = BTreeMap<String, Vec<Writer>>;

pub(crate) struct Owner {
    directory: File,
    pub(crate) record: Value,
    uid: u32,
}

impl Owner {
    pub(crate) fn artifact(&self, attempt: u64) -> Option<Vec<u8>> {
        owned_bytes(
            &self.directory,
            &format!("checked-review-{attempt}.json"),
            self.uid,
        )
        .ok()
    }
}

impl Sources {
    /// Use the Keeper service configuration and the same environment fallbacks as its adapter.
    pub(crate) fn configured(home: &Path, env: &BTreeMap<String, String>) -> Self {
        let path = env.get("PG_CONFIG").map_or_else(
            || home.join(".local/share/plangraph/keeper.json"),
            PathBuf::from,
        );
        let config = keeper_config(&path).unwrap_or_default();
        let expand = |value: &Value| {
            let path = value.as_str().filter(|path| !path.is_empty())?;
            Some(
                path.strip_prefix("~/")
                    .map_or_else(|| path.into(), |rel| home.join(rel)),
            )
        };
        let local_runs = expand(&config["runs_dir"]).unwrap_or_else(|| {
            let state = env
                .get("PLANGRAPH_SPAWN_STATE")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    env.get("XDG_STATE_HOME")
                        .filter(|path| !path.is_empty())
                        .map_or_else(|| home.join(".local/state"), PathBuf::from)
                        .join("plangraph")
                });
            state.join("runs")
        });
        Self {
            local_runs: Some(local_runs),
            local_host: ["PLANGRAPH_HOST", "PLANGRAPH_HOST_NAME"]
                .iter()
                .find_map(|key| env.get(*key).filter(|host| !host.is_empty()).cloned())
                .or_else(hostname),
            mirror: config["spawner_records_dir"]
                .as_str()
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
            uid: local_uid(),
        }
    }

    fn roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        if let Some((host, local)) = self.local_host.as_ref().zip(self.local_runs.as_ref()) {
            roots.push((host.clone(), local.clone()));
        }
        if let Some(mirror) = self
            .mirror
            .as_ref()
            .and_then(|root| root.canonicalize().ok())
        {
            roots.extend(directories(&mirror));
        }
        roots
    }

    /// Index writer receipts once for a queue tick or automatic close pass. A named
    /// close can look up its cited writer IDs without listing other runs.
    pub(crate) fn index(&self, cited: Option<&[String]>) -> Index {
        let mut index: Index = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        for (host, path) in self.roots() {
            let ids: Box<dyn Iterator<Item = String>> = match cited {
                Some(cited) => Box::new(cited.iter().cloned()),
                None => Box::new(directories(&path).map(|(id, _)| id)),
            };
            for id in ids.filter(|id| valid_run_id(id)) {
                if !seen.insert((host.clone(), id.clone())) {
                    continue;
                }
                let Some(writer) = self
                    .read(&host, &id)
                    .filter(|row| row.record["role"] == "implement")
                else {
                    continue;
                };
                for (seat, row) in batch_vote_entries(&writer.record) {
                    let Some(head) = row["head"].as_str() else {
                        continue;
                    };
                    if let Some(vote) = batch_vote(&writer.record, seat, head) {
                        index.entry(head.into()).or_default().push(Writer {
                            host: host.clone(),
                            id: id.clone(),
                            seat: seat.into(),
                            repository: vote.binding.repository,
                            items: vote.binding.item_keys,
                        });
                    }
                }
            }
        }
        index
    }

    /// An index entry is only a locator. Re-read and validate the writer and its named seat.
    pub(crate) fn with_vote<T>(
        &self,
        writer: &Writer,
        repository: &str,
        head: &str,
        item: Option<&str>,
        use_vote: impl FnOnce(&BatchVote<'_>, &Owner) -> Option<T>,
    ) -> Option<T> {
        if !writer.repository.eq_ignore_ascii_case(repository)
            || item.is_some_and(|key| !writer.items.iter().any(|item| item == key))
        {
            return None;
        }
        let current = self.unique(&writer.host, &writer.id)?;
        let vote = batch_vote(&current.record, &writer.seat, head)?;
        if !vote.binding.repository.eq_ignore_ascii_case(repository)
            || item.is_some_and(|key| !vote.binding.item_keys.iter().any(|item| item == key))
        {
            return None;
        }
        let seat = self.unique(vote.owner()?, &writer.seat)?;
        use_vote(&vote, &seat)
    }

    /// Recheck the owner snapshot after the ordinary Keeper witness read.
    pub(crate) fn same_owner(&self, owner: &Owner) -> bool {
        let record = &owner.record;
        record["host"]
            .as_str()
            .zip(record["run_id"].as_str())
            .and_then(|(host, id)| self.unique(host, id))
            .is_some_and(|current| current.record == *record)
    }

    /// A second owner or an unreadable competing record means the run cannot give evidence.
    fn unique(&self, host: &str, id: &str) -> Option<Owner> {
        let owner = self.read(host, id)?;
        for (other, path) in self.roots() {
            if other != host && fs::symlink_metadata(path.join(id).join("record.json")).is_ok() {
                match self.open(&other, id) {
                    Ok(row) if is_origin_copy(&row.record) => {}
                    _ => return None,
                }
            }
        }
        Some(owner)
    }

    fn read(&self, host: &str, id: &str) -> Option<Owner> {
        let row = self.open(host, id).ok()?;
        (row.record["host"] == host && row.record["run_id"] == id && !is_origin_copy(&row.record))
            .then_some(row)
    }

    fn open(&self, host: &str, id: &str) -> io::Result<Owner> {
        if !component(host) || !valid_run_id(id) {
            return Err(io::Error::other("invalid run placement"));
        }
        let open = |root: &Path, components: &[&str]| {
            let directory = owned_dir(root, components, self.uid)?;
            let bytes = owned_bytes(&directory, "record.json", self.uid)?;
            let record: Value = serde_json::from_slice(&bytes)?;
            if !record.is_object() {
                return Err(io::Error::other("invalid run record"));
            }
            Ok(Owner {
                directory,
                record,
                uid: self.uid,
            })
        };
        if let Some(root) = self
            .local_runs
            .as_ref()
            .filter(|_| self.local_host.as_deref() == Some(host))
        {
            let name = root
                .file_name()
                .ok_or_else(|| io::Error::other("missing runs directory"))?;
            let parent = root
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            match parent
                .canonicalize()
                .and_then(|parent| open(&parent.join(name), &[id]))
            {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => return result,
            }
        }
        let root = self
            .mirror
            .as_ref()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
            .canonicalize()?;
        open(&root, &[host, id])
    }
}

fn component(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn directories(root: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            (component(&name) && entry.file_type().ok()?.is_dir()).then(|| (name, entry.path()))
        })
}

#[cfg(unix)]
fn owned_dir(root: &Path, components: &[&str], uid: u32) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut dir = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(root)?;
    for name in components {
        dir = open_at(&dir, name, libc::O_DIRECTORY)?;
        check_owner(&dir, uid)?;
    }
    Ok(dir)
}

#[cfg(unix)]
fn open_at(parent: &File, name: &str, flags: i32) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::fd::{AsRawFd, FromRawFd},
    };
    let name = CString::new(name)?;
    // SAFETY: the descriptor and nul-terminated component live through the call.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | flags,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat transfers this new descriptor to the caller.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(unix)]
fn check_owner(file: &File, uid: u32) -> io::Result<fs::Metadata> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    if meta.uid() != uid || meta.mode() & 0o022 != 0 {
        return Err(io::Error::other("untrusted owner record"));
    }
    Ok(meta)
}

#[cfg(unix)]
fn owned_bytes(dir: &File, name: &str, uid: u32) -> io::Result<Vec<u8>> {
    let file = open_at(dir, name, 0)?;
    let meta = check_owner(&file, uid)?;
    if !meta.is_file() || meta.len() > MAX_RECORD_BYTES {
        return Err(io::Error::other("invalid owner record file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(io::Error::other("owner record exceeds size limit"));
    }
    Ok(bytes)
}

#[cfg(unix)]
fn keeper_config(path: &Path) -> Option<Value> {
    use std::os::unix::fs::MetadataExt;
    let file = File::open(path).ok()?;
    (file.metadata().ok()?.mode() & 0o7777 == 0o600)
        .then(|| serde_json::from_reader(file).ok())
        .flatten()
}

#[cfg(unix)]
fn local_uid() -> u32 {
    // SAFETY: geteuid takes no arguments.
    unsafe { libc::geteuid() }
}

#[cfg(unix)]
fn hostname() -> Option<String> {
    let mut host = [0_u8; 256];
    // SAFETY: the buffer is writable for the length passed to gethostname.
    (unsafe { libc::gethostname(host.as_mut_ptr().cast(), host.len()) } == 0).then(|| {
        String::from_utf8_lossy(host.split(|byte| *byte == 0).next().unwrap_or_default())
            .into_owned()
    })
}

#[cfg(not(unix))]
fn owned_dir(_: &Path, _: &[&str], _: u32) -> io::Result<File> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
#[cfg(not(unix))]
fn owned_bytes(_: &File, _: &str, _: u32) -> io::Result<Vec<u8>> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
#[cfg(not(unix))]
fn keeper_config(_: &Path) -> Option<Value> {
    None
}
#[cfg(not(unix))]
fn local_uid() -> u32 {
    0
}
#[cfg(not(unix))]
fn hostname() -> Option<String> {
    None
}
