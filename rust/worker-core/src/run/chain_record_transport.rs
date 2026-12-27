//! Owner-bound chain copies carried by lifecycle pages.
use super::*;

/// Read bounded chain JSON and preserve the transport provenance.
fn read_value<T: Step>(state: &Path, run: &str) -> io::Result<Option<Value>> {
    use std::io::Read;
    let path = directory(state, run)?.join(T::FILE);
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
    let Some(value) = read_value::<T>(state, run)? else {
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

/// Read only the chain steps owned by the host serving this row.
pub fn owned(state: &Path, run: &str, controller: bool) -> serde_json::Map<String, Value> {
    fn add<T: Step>(rows: &mut serde_json::Map<String, Value>, state: &Path, run: &str) {
        // A host never serves an imported step as its own evidence.
        if let Ok(Some(value)) = read_value::<T>(state, run) {
            if value.get("fetched_from").is_none() && decode::<T>(&value, run).is_ok() {
                rows.insert(T::FILE.into(), value);
            }
        }
    }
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
    fn store<T: Step>(writer: &Writer<'_>, owner: &str, value: &Value) -> io::Result<()> {
        let row = decode::<T>(value, writer.run)?;
        if let Some((last, source)) = read_with_source::<T>(writer.state, writer.run)? {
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
        writer.publish::<T>(&value)
    }
    let writer = Writer::lock(state, run)?;
    match (controller, file) {
        (false, Pick::FILE) => store::<Pick>(&writer, owner, value),
        (false, Admission::FILE) => store::<Admission>(&writer, owner, value),
        (false, Write::FILE) => store::<Write>(&writer, owner, value),
        (false, Vote::FILE) => store::<Vote>(&writer, owner, value),
        (false, Landing::FILE) => store::<Landing>(&writer, owner, value),
        (false, Install::FILE) => store::<Install>(&writer, owner, value),
        (true, LandingQueue::FILE) => store::<LandingQueue>(&writer, owner, value),
        (true, Outcome::FILE) => store::<Outcome>(&writer, owner, value),
        _ => Err(io::Error::other(
            "chain file does not belong to the serving host",
        )),
    }
}

impl Writer<'_> {
    /// Persist a complete local or authenticated receipt through the same atomic writer.
    pub(super) fn publish<T: Step>(&self, value: &Value) -> io::Result<()> {
        let bytes = serde_json::to_vec(value)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("chain record exceeds size limit"));
        }
        record_io::atomic_write_private_in_existing_dir(&self.dir.join(T::FILE), &bytes)?;
        #[cfg(unix)]
        fs::File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}
