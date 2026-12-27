//! Owner-bound chain copies carried by lifecycle pages.
use super::*;

/// Read bounded chain JSON and preserve the transport provenance.
fn read_value(state: &Path, run: &str, name: &str) -> io::Result<Option<Value>> {
    use std::io::Read;
    let path = directory(state, run)?.join(name);
    let file = match record_file::open_record(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("chain record exceeds size limit"));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

/// Decode and validate the same wire record for local readers and transport.
fn decode<T: Step>(value: &Value, run: &str) -> io::Result<Receipt<T>> {
    let row: Receipt<T> = serde_json::from_value(value.clone())?;
    validate(&row, run)?;
    Ok(row)
}

/// Read a step and the authenticated host from which the daemon fetched it, if any.
pub fn read_with_source<T: Step>(
    state: &Path,
    run: &str,
) -> io::Result<Option<(Receipt<T>, Option<String>)>> {
    read_copy(state, run, T::FILE)
}

/// Decode a named receipt using the same provenance check for shared and per-host files.
fn read_copy<T: Step>(
    state: &Path,
    run: &str,
    name: &str,
) -> io::Result<Option<(Receipt<T>, Option<String>)>> {
    let Some(value) = read_value(state, run, name)? else {
        return Ok(None);
    };
    let source = value
        .get("fetched_from")
        .map(|owner| {
            owner
                .as_str()
                .filter(|owner| nonblank(owner))
                .map(str::to_owned)
                .ok_or_else(|| io::Error::other("invalid fetched chain provenance"))
        })
        .transpose()?;
    Ok(Some((decode(&value, run)?, source)))
}

/// The local install and the daemon's directly authenticated copies for a writer run.
#[derive(Default, PartialEq)]
pub struct InstallReceipts {
    local: Option<Receipt<Install>>,
    fetched: BTreeMap<String, Receipt<Install>>,
}

impl InstallReceipts {
    /// Select evidence only for its authenticated computer.
    pub fn get(&self, computer: &str, local: Option<&str>) -> Option<&Receipt<Install>> {
        if local == Some(computer) {
            self.local
                .as_ref()
                .filter(|row| row.detail.computer() == local)
        } else {
            self.fetched.get(computer)
        }
    }

    /// Name the controller-side receipt for an already authenticated observation.
    pub fn filename(&self, computer: &str) -> String {
        if self.fetched.contains_key(computer) {
            fetched_install_file(computer)
        } else {
            Install::FILE.into()
        }
    }
}

/// Give each authenticated installer its own file in the existing writer chain.
fn fetched_install_file(computer: &str) -> String {
    format!("install.{computer}.json")
}

/// Read all protected install copies and verify their filenames and authenticated host bindings.
pub fn read_installs(state: &Path, run: &str) -> io::Result<InstallReceipts> {
    let mut copies = InstallReceipts::default();
    let entries = match fs::read_dir(directory(state, run)?) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(copies),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        let host = name
            .strip_prefix("install.")
            .and_then(|name| name.strip_suffix(".json"));
        if name != Install::FILE && host.is_none() {
            continue;
        }
        let Some((row, source)) = read_copy::<Install>(state, run, name)? else {
            continue;
        };
        if host != source.as_deref() || host.is_some_and(|host| row.detail.computer() != Some(host))
        {
            return Err(io::Error::other("invalid install provenance"));
        }
        if let Some(host) = host {
            copies.fetched.insert(host.into(), row);
        } else {
            copies.local = Some(row);
        }
    }
    Ok(copies)
}

/// Add a local step to a page. Imported steps are never served as local evidence.
fn add<T: Step>(rows: &mut serde_json::Map<String, Value>, state: &Path, run: &str) {
    if let Ok(Some(value)) = read_value(state, run, T::FILE) {
        if value.get("fetched_from").is_none() && decode::<T>(&value, run).is_ok() {
            rows.insert(T::FILE.into(), value);
        }
    }
}

/// Read a release step announced without a writer-run snapshot.
pub(in crate::run) fn announced(state: &Path, notice: &Value) -> serde_json::Map<String, Value> {
    let mut rows = serde_json::Map::new();
    if let Some(run) = notice["run_id"]
        .as_str()
        .filter(|id| record::valid_run_id(id))
    {
        match notice["chain_step"].as_str() {
            Some(Install::FILE) => add::<Install>(&mut rows, state, run),
            Some(LandingQueue::FILE) => add::<LandingQueue>(&mut rows, state, run),
            _ => {}
        }
    }
    rows
}

/// Read only the chain steps owned by the host serving this row.
pub fn owned(state: &Path, run: &str, controller: bool) -> serde_json::Map<String, Value> {
    let mut rows = serde_json::Map::new();
    if directory(state, run).is_ok_and(|dir| dir.is_dir()) {
        if controller {
            add::<LandingQueue>(&mut rows, state, run);
            add::<Outcome>(&mut rows, state, run);
        } else {
            add::<Pick>(&mut rows, state, run);
            add::<Admission>(&mut rows, state, run);
            add::<Write>(&mut rows, state, run);
            add::<Vote>(&mut rows, state, run);
            add::<Landing>(&mut rows, state, run);
            add::<Install>(&mut rows, state, run);
        }
    }
    rows
}

/// Store a step from a transport whose caller has authenticated the owning host.
/// A fetched attempt can move forward across missed snapshots, but never replace a local step.
pub fn import(
    state: &Path,
    run: &str,
    owner: &str,
    file: &str,
    value: &Value,
    controller: bool,
) -> io::Result<()> {
    if !nonblank(owner) || value.get("fetched_from").is_some() {
        return Err(io::Error::other("invalid fetched chain provenance"));
    }
    /// Preserve a local step and advance each authenticated stream independently.
    fn store<T: Step>(
        writer: &Writer<'_>,
        owner: &str,
        name: &str,
        value: &Value,
        row: &Receipt<T>,
    ) -> io::Result<()> {
        if let Some((last, source)) = read_copy::<T>(writer.state, writer.run, name)? {
            if source.as_deref() != Some(owner) {
                return Ok(());
            }
            if !same_batch(&last.common, &row.common) {
                return Err(io::Error::other("fetched chain identity changed"));
            }
            if last.common.attempt >= row.common.attempt {
                return Ok(());
            }
        }
        let mut value = value.clone();
        value["fetched_from"] = serde_json::json!(owner);
        writer.publish_value(name, &value)
    }
    macro_rules! store_step {
        ($step:ty, $writer:expr) => {
            store($writer, owner, file, value, &decode::<$step>(value, run)?)
        };
    }
    let writer = Writer::lock(state, run)?;
    match (controller, file) {
        (false, Pick::FILE) => store_step!(Pick, &writer),
        (false, Admission::FILE) => store_step!(Admission, &writer),
        (false, Write::FILE) => store_step!(Write, &writer),
        (false, Vote::FILE) => store_step!(Vote, &writer),
        (false, Landing::FILE) => store_step!(Landing, &writer),
        (false, Install::FILE) => {
            let row = decode::<Install>(value, run)?;
            if row.detail.computer() != Some(owner) {
                return Err(io::Error::other("install receipt names another computer"));
            }
            store(&writer, owner, &fetched_install_file(owner), value, &row)
        }
        (true, LandingQueue::FILE) => store_step!(LandingQueue, &writer),
        (true, Outcome::FILE) => store_step!(Outcome, &writer),
        _ => Err(io::Error::other(
            "chain file does not belong to the serving host",
        )),
    }
}

impl Writer<'_> {
    /// Persist a complete local or authenticated receipt through the same atomic writer.
    pub(super) fn publish<T: Step>(&self, value: &Value) -> io::Result<()> {
        self.publish_value(T::FILE, value)
    }

    /// Apply the shared receipt size limit and atomic replacement to a protected filename.
    fn publish_value(&self, name: &str, value: &Value) -> io::Result<()> {
        let bytes = serde_json::to_vec(value)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("chain record exceeds size limit"));
        }
        record_io::atomic_write_private_in_existing_dir(&self.dir.join(name), &bytes)?;
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}
