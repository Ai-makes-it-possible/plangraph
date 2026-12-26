//! Count host inventory and the last completed hour without treating unreadable data as clear.
use pg_hook::script_gate::{
    is_script, now, process_script,
    register::{hash, landing_count, Snapshot},
    Config,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Count {
    pub host: String,
    pub hour: i64,
    pub script_files: u64,
    pub changed_since_yesterday: u64,
    pub unlisted_running: Option<u64>,
    pub units_outside_manifest: Option<u64>,
    pub gate_alive: bool,
    pub refusals: u64,
    pub overrides: u64,
    pub register_len: usize,
    pub past_limit: usize,
    pub functions: BTreeMap<String, Share>,
    pub unreadable: u64,
    pub inventory_complete: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Share {
    pub native: u64,
    pub total: u64,
}

impl Count {
    /// Observe one resolved directory once even when configured roots overlap.
    fn scan(&mut self, roots: &[PathBuf], clones: &[PathBuf], tick: i64) {
        let mut pending = roots.to_vec();
        let mut visited = BTreeSet::new();
        while let Some(path) = pending.pop() {
            let Ok(path) = path.canonicalize() else {
                self.unreadable += 1;
                continue;
            };
            if clones.iter().any(|clone| path.starts_with(clone)) || !visited.insert(path.clone()) {
                continue;
            }
            match path.metadata() {
                Ok(stat) if stat.is_dir() => match path.read_dir() {
                    Ok(children) => {
                        for child in children {
                            match child {
                                Ok(child) => pending.push(child.path()),
                                Err(_) => self.unreadable += 1,
                            }
                        }
                    }
                    Err(_) => self.unreadable += 1,
                },
                Ok(stat) if stat.is_file() => match is_script(&path) {
                    Ok(true) => {
                        self.script_files += 1;
                        match stat
                            .modified()
                            .ok()
                            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                        {
                            Some(at) if at.as_secs() as i64 >= tick - 86400 => {
                                self.changed_since_yesterday += 1
                            }
                            Some(_) => {}
                            None => self.unreadable += 1,
                        }
                    }
                    Ok(false) => {}
                    Err(_) => self.unreadable += 1,
                },
                Ok(_) => {}
                Err(_) => self.unreadable += 1,
            }
        }
    }

    /// Fold only this hour's event rows; a corrupt row makes the sample incomplete.
    fn events(&mut self, state: &Path, tick: i64) {
        let Ok(events) = fs::File::open(state.join("events.jsonl")) else {
            self.unreadable += 1;
            return;
        };
        for line in BufReader::new(events).lines() {
            let Ok(event) = line.and_then(|line| {
                serde_json::from_str::<Value>(&line).map_err(std::io::Error::other)
            }) else {
                self.unreadable += 1;
                continue;
            };
            let Some(at) = event["at"].as_i64() else {
                self.unreadable += 1;
                continue;
            };
            if at < tick - 3600 || at > tick {
                continue;
            }
            if event["decision"] == "alarm" {
                self.gate_alive = false;
                continue;
            }
            self.gate_alive = true;
            self.refusals += u64::from(event["decision"] == "refuse");
            self.overrides += u64::from(event["decision"] == "override");
            if let Some(function) = event["function"].as_str() {
                let share = self.functions.entry(function.into()).or_default();
                share.total += 1;
                share.native += u64::from(event["native"] == true);
            }
        }
    }
}

/// Prepare an hourly per-host count from the configured inventory and Keeper snapshot.
pub(super) fn snapshot(config: &Config, state: &Path) -> Result<Count, String> {
    let register = Snapshot::load(state, &config.host).map_err(|_| "register unavailable")?;
    let at = now();
    let past_limit = register
        .rows
        .iter()
        .filter(|row| {
            !row.retired
                && row
                    .expiry(at, || {
                        landing_count(&config.main_checkout, &row.main_at_registration)
                    })
                    .is_some()
        })
        .count();
    let mut report = Count {
        host: config.host.clone(),
        hour: at / 3600,
        script_files: 0,
        changed_since_yesterday: 0,
        unlisted_running: None,
        units_outside_manifest: None,
        gate_alive: false,
        refusals: 0,
        overrides: 0,
        register_len: register.rows.len(),
        past_limit,
        functions: BTreeMap::new(),
        unreadable: 0,
        inventory_complete: false,
    };
    let clones: Vec<_> = config
        .clones
        .iter()
        .filter_map(|path| match path.canonicalize() {
            Ok(path) if path.join(".git").exists() => Some(path),
            _ => {
                report.unreadable += 1;
                None
            }
        })
        .collect();
    report.scan(&config.watch_roots, &clones, at);
    report.inventory_complete = report.unreadable == 0;
    report.events(state, at);
    report.unlisted_running = running(&config.watch_roots, &register, &config.main_checkout);
    report.units_outside_manifest = outside_units(config);
    report.unreadable += u64::from(report.unlisted_running.is_none())
        + u64::from(report.units_outside_manifest.is_none());
    Ok(report)
}

/// Count unregistered watched files referenced by active processes on a procfs host.
fn running(roots: &[PathBuf], register: &Snapshot, checkout: &Path) -> Option<u64> {
    let processes = fs::read_dir("/proc").ok()?;
    let mut total = 0;
    for entry in processes {
        let entry = entry.ok()?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.parse::<u32>().is_ok())
        {
            continue;
        }
        let process = entry.path();
        let invocation = match fs::read(process.join("cmdline")) {
            Ok(invocation) => invocation,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        if invocation.is_empty() {
            continue;
        }
        let executable = read_process_link(&process.join("exe")).ok()?;
        let cwd = read_process_link(&process.join("cwd")).ok()?;
        let argv: Vec<_> = invocation
            .strip_suffix(&[0])
            .unwrap_or(&invocation)
            .split(|byte| *byte == 0)
            .map(std::str::from_utf8)
            .collect::<Result<_, _>>()
            .ok()?;
        let watched = executable
            .as_deref()
            .zip(cwd.as_deref())
            .and_then(|(exe, cwd)| process_script(exe, &argv, cwd))
            .filter(|path| roots.iter().any(|root| path.starts_with(root)))
            .is_some_and(|path| {
                hash(&path).map_or(true, |digest| register.reason(&digest, checkout).is_some())
            });
        total += u64::from(watched);
    }
    Some(total)
}

/// A process can exit during collection. Any other read failure leaves a gap.
fn read_process_link(path: &Path) -> std::io::Result<Option<PathBuf>> {
    match fs::read_link(path) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Count user units outside the release manifest names configured on this host.
fn outside_units(config: &Config) -> Option<u64> {
    let directory = config.unit_directory.as_ref()?;
    let names = fs::read_dir(directory).ok()?;
    let mut total = 0;
    for entry in names {
        let name = entry.ok()?.file_name();
        let name = name.to_str()?;
        if name.ends_with(".service")
            || name.ends_with(".timer")
            || name.ends_with(".path")
            || name.ends_with(".socket")
        {
            total += u64::from(!config.manifest_units.contains(name));
        }
    }
    Some(total)
}
