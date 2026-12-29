//! Owner-bound chain copies carried by lifecycle pages.
use super::*;

/// Read one bounded receipt. An invalid file never counts as a missing or complete step.
pub fn read<T: Step>(state: &Path, run: &str) -> io::Result<Option<Receipt<T>>> {
    read_receipt(state, run, None)
}

/// Read a copy only if the owner transport marked it as fetched from this host.
pub fn read_fetched<T: Step>(
    state: &Path,
    run: &str,
    owner: &str,
) -> io::Result<Option<Receipt<T>>> {
    read_receipt(state, run, Some(owner))
}

/// Use the same bounded read and validation for local receipts and authenticated copies.
fn read_receipt<T: Step>(
    state: &Path,
    run: &str,
    owner: Option<&str>,
) -> io::Result<Option<Receipt<T>>> {
    use std::io::Read;
    let chain = directory(state, run)?;
    let run_path = chain.parent().expect("chain directory has a run parent");
    match fs::symlink_metadata(run_path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(io::Error::other("run path is not a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let path = chain.join(T::FILE);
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
    let row = if let Some(owner) = owner {
        #[derive(Deserialize)]
        struct Fetched<T> {
            fetched_from: String,
            #[serde(flatten)]
            receipt: Receipt<T>,
        }
        let fetched: Fetched<T> = serde_json::from_slice(&bytes)?;
        if fetched.fetched_from != owner {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "chain copy does not come from the writer",
            ));
        }
        fetched.receipt
    } else {
        serde_json::from_slice(&bytes)?
    };
    validate(&row, run)?;
    Ok(Some(row))
}

/// Read only the chain steps owned by the host serving this row.
pub fn owned(state: &Path, run: &str, controller: bool) -> serde_json::Map<String, Value> {
    fn add<T: Step>(rows: &mut serde_json::Map<String, Value>, state: &Path, run: &str) {
        let path = record::run_dir(state, run)
            .ok()
            .map(|dir| dir.join("chain").join(T::FILE));
        // A host never serves an imported step as its own evidence.
        if let Some(value) = path
            .and_then(|path| record_file::read_json(&path).ok())
            .filter(|value| value.get("fetched_from").is_none())
        {
            if let Ok(row) = serde_json::from_value::<Receipt<T>>(value.clone()) {
                if validate(&row, run).is_ok() {
                    rows.insert(T::FILE.into(), value);
                }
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
    fn store<T: Step>(state: &Path, run: &str, owner: &str, value: &Value) -> io::Result<()> {
        let row: Receipt<T> = serde_json::from_value(value.clone())?;
        validate(&row, run)?;
        let dir = directory(state, run)?;
        record_io::ensure_private_dir(&dir)?;
        let _lock = crate::lockfile::lock_for(&dir.join("lock"), Duration::from_secs(3))
            .map_err(io::Error::other)?;
        let path = dir.join(T::FILE);
        match record_file::read_json(&path) {
            Ok(prior) if prior["fetched_from"] != owner => return Ok(()),
            Ok(prior) => {
                let last: Receipt<T> = serde_json::from_value(prior)?;
                validate(&last, run)?;
                if last.common.batch_id != row.common.batch_id
                    || last.common.items != row.common.items
                    || last.common.repository != row.common.repository
                {
                    return Err(io::Error::other("fetched chain identity changed"));
                }
                if last.common.attempt >= row.common.attempt {
                    return Ok(());
                }
            }
            Err(record_file::ReadError::Missing) => {}
            Err(record_file::ReadError::Invalid) => {
                return Err(io::Error::other("local chain copy unreadable"))
            }
        }
        let mut value = value.clone();
        value["fetched_from"] = serde_json::json!(owner);
        let bytes = serde_json::to_vec(&value)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("chain record exceeds size limit"));
        }
        record_io::atomic_write_private_in_existing_dir(&path, &bytes)?;
        #[cfg(unix)]
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    }
    match (controller, file) {
        (false, Pick::FILE) => store::<Pick>(state, run, owner, value),
        (false, Admission::FILE) => store::<Admission>(state, run, owner, value),
        (false, Write::FILE) => store::<Write>(state, run, owner, value),
        (false, Vote::FILE) => store::<Vote>(state, run, owner, value),
        (false, Landing::FILE) => store::<Landing>(state, run, owner, value),
        (false, Install::FILE) => store::<Install>(state, run, owner, value),
        (true, LandingQueue::FILE) => store::<LandingQueue>(state, run, owner, value),
        (true, Outcome::FILE) => store::<Outcome>(state, run, owner, value),
        _ => Err(io::Error::other(
            "chain file does not belong to the serving host",
        )),
    }
}
