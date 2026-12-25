//! Copy-once import of the records AutoOS left, under a lock the namespace move shares.
use super::{lock, remove, unit_name, Result, State};
use chrono::DateTime;
use pg_worker_core::run::record_io::atomic_write_private;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MARKER: &str = ".autoos-imported";
/// Longer than the default deadline of a wrapped command that holds the shared side.
const IMPORT_WAIT: Duration = Duration::from_secs(150);

pub(super) struct Places {
    pub new: PathBuf,
    legacy: Vec<PathBuf>,
    lock: PathBuf,
}

pub(super) fn places() -> Result<Places> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state"));
    let base = match std::env::var_os("XDG_STATE_HOME") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => home.clone().ok_or("HOME is unset")?,
    };
    let mut legacy = vec![base.join("autoos/breaker")];
    // AutoOS may have written below the home directory whatever this environment says.
    if let Some(home) = home.filter(|home| *home != base) {
        legacy.push(home.join("autoos/breaker"));
    }
    Ok(Places {
        new: base.join("plangraph/breaker"),
        legacy,
        // `atomic::lock` of the CLI on `namespace-migration` takes this same file.
        lock: base.join("plangraph/namespace-migration.plangraph-lock"),
    })
}

impl Places {
    fn imported(&self) -> io::Result<bool> {
        self.new.join(MARKER).try_exists()
    }

    /// The legacy records stay in use until the import has completed.
    pub(super) fn current(&self) -> Result<PathBuf> {
        if !self.imported()? {
            for dir in &self.legacy {
                if dir.try_exists()? {
                    return Ok(dir.clone());
                }
            }
        }
        Ok(self.new.clone())
    }

    fn lock_file(&self) -> Result<File> {
        fs::create_dir_all(self.lock.parent().ok_or("lock has no parent")?)?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(options.open(&self.lock)?)
    }

    /// Held while a record is used, so no import runs under it.
    pub(super) fn shared(&self) -> Result<File> {
        let file = self.lock_file()?;
        file.try_lock_shared()
            .map_err(|e| format!("breaker busy: import: {e}"))?;
        Ok(file)
    }

    fn exclusive(&self) -> Result<File> {
        let file = self.lock_file()?;
        let end = Instant::now() + IMPORT_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::WouldBlock) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(e) => return Err(format!("breaker busy: {e}").into()),
            }
        }
    }
}

struct Unit {
    record: Option<(State, Vec<u8>)>,
    tripped: Option<Vec<u8>>,
    item: Option<Vec<u8>>,
}

#[derive(Default)]
struct Source {
    units: std::collections::BTreeMap<String, Unit>,
    locks: std::collections::BTreeSet<String>,
    records: usize,
}

fn regular(path: &Path) -> Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(format!("{} is not a regular file", path.display()).into());
    }
    Ok(fs::read(path)?)
}

/// Read every record before anything is written; one unreadable record fails the import.
fn read_source(dir: &Path, source: &mut Source) -> Result<()> {
    for (sub, is_item) in [(dir.to_path_buf(), false), (dir.join("needs-you"), true)] {
        if !sub.try_exists()? {
            continue;
        }
        for entry in fs::read_dir(&sub)? {
            let entry = entry?;
            let file = entry.file_name();
            let file = file.to_string_lossy();
            if !is_item && file == "needs-you" {
                continue;
            }
            let (unit, kind) = file.rsplit_once('.').unwrap_or((&file, ""));
            let known = match kind {
                "json" => true,
                "tripped" | "lock" => !is_item,
                _ => false,
            };
            if !known || unit_name(unit).is_err() {
                eprintln!("breaker migration: not a record, left in place: {file}");
                continue;
            }
            if kind == "lock" {
                source.locks.insert(unit.into());
                continue;
            }
            let bytes = regular(&entry.path())?;
            let slot = source.units.entry(unit.into()).or_insert(Unit {
                record: None,
                tripped: None,
                item: None,
            });
            if is_item {
                slot.item = Some(bytes);
            } else if kind == "tripped" {
                slot.tripped = Some(bytes);
            } else {
                let state = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                slot.record = Some((state, bytes));
            }
            source.records += 1;
        }
    }
    Ok(())
}

fn updated(state: &State) -> Option<DateTime<chrono::FixedOffset>> {
    DateTime::parse_from_rfc3339(&state.updated).ok()
}

/// Write one unit unless the destination holds a record at least as new.
fn import(new: &Path, unit: &str, from: &Unit) -> Result<()> {
    let record = new.join(format!("{unit}.json"));
    let companions = [
        (new.join(format!("{unit}.tripped")), &from.tripped),
        (
            new.join("needs-you").join(format!("{unit}.json")),
            &from.item,
        ),
    ];
    let Some((state, bytes)) = &from.record else {
        for (path, content) in companions {
            if let Some(content) = content {
                if !path.try_exists()? {
                    atomic_write_private(&path, content)?;
                }
            }
        }
        return Ok(());
    };
    if record.try_exists()? {
        let held: State = serde_json::from_slice(&regular(&record)?)?;
        if updated(&held) >= updated(state) {
            return Ok(());
        }
    }
    for (path, content) in companions {
        match content {
            Some(content) => atomic_write_private(&path, content)?,
            None => remove(&path)?,
        }
    }
    // The record last: a failure before it is repeated by the next attempt.
    atomic_write_private(&record, bytes)?;
    Ok(())
}

fn read_all(places: &Places) -> Result<(Vec<(PathBuf, Source)>, usize)> {
    let mut sources = Vec::new();
    for dir in &places.legacy {
        if dir.try_exists()? {
            let mut source = Source::default();
            read_source(dir, &mut source)?;
            sources.push((dir.clone(), source));
        }
    }
    let records = sources.iter().map(|(_, source)| source.records).sum();
    if !sources.is_empty() && records == 0 {
        return Err("legacy breaker directory holds no record; remove it if that is right".into());
    }
    Ok((sources, records))
}

pub(super) fn run(places: &Places, dry_run: bool) -> Result<()> {
    if places.imported()? {
        println!("breaker migration: already imported");
        return Ok(());
    }
    if dry_run {
        let (_, records) = read_all(places)?;
        println!("breaker migration preview: records={records}");
        return Ok(());
    }
    if !places.legacy.iter().any(|dir| dir.is_dir()) {
        println!("breaker migration: nothing to import");
        return Ok(());
    }
    let _import = places.exclusive()?;
    if places.imported()? {
        println!("breaker migration: already imported");
        return Ok(());
    }
    let (sources, records) = read_all(places)?;
    // Binaries without the import lock still take these; hold all of them to the marker.
    let mut held = Vec::new();
    for (dir, source) in &sources {
        for unit in source.locks.iter().chain(source.units.keys()) {
            if !held.iter().any(|(at, _)| at == &(dir, unit)) {
                held.push(((dir, unit), lock(dir, unit)?));
            }
        }
    }
    // Read again under the unit locks, so an outcome written meanwhile is not lost.
    let (sources, _) = read_all(places)?;
    for (_, source) in &sources {
        for (unit, from) in &source.units {
            import(&places.new, unit, from)?;
        }
    }
    atomic_write_private(
        &places.new.join(MARKER),
        &serde_json::to_vec(&serde_json::json!({"schema":1,"records":records}))?,
    )?;
    println!("breaker migration: records={records}");
    Ok(())
}
