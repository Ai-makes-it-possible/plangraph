//! Evaluate due acceptance checks against the activated release of this computer.
use super::{binary_dir, executable, object_id, restart_plan, sha256_file, state_path};
use crate::close_proof::{source::Source, Item, LiveCommand, WatchLanding};
use pg_worker_core::{
    host_projection,
    hosts::HostRegistry,
    live_probe::{run_bound, Spec},
    run::chain_record::{self, Activation, Install, LandingQueue, Receipt, Writer},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const TICK_BUDGET: Duration = Duration::from_secs(60);

#[cfg(all(test, target_os = "linux"))]
#[path = "acceptance_tests.rs"]
pub(crate) mod tests;

struct Release<'a> {
    repo: &'a Path,
    repository: &'a str,
    computer: &'a str,
    revision: &'a str,
    activation: String,
    activated_at_ms: u64,
    binaries: &'a serde_json::Map<String, Value>,
    bin: PathBuf,
    deadline: Instant,
    clock: &'a dyn Fn() -> u64,
}

/// Use the same scheduler after a new activation and on a healthy ordinary tick.
pub(super) fn tick(
    home: &Path,
    repo: &Path,
    shared: &Path,
    repository: &str,
    computer: &str,
    receipt: &Value,
    selected: Option<&Item<'_>>,
) -> Result<usize, String> {
    let deadline = Instant::now() + TICK_BUDGET;
    let revision = receipt["activated_head"]
        .as_str()
        .filter(|sha| object_id(sha))
        .ok_or("release receipt has no activated revision")?;
    let binaries = receipt["binaries"]
        .as_object()
        .ok_or("release receipt has no binaries")?;
    let published = shared.join(format!("{revision}.{computer}.good"));
    let receipt_file = File::open(&published).map_err(|_| "release activation is not published")?;
    let published_at_ms = restart_plan::modified_ms(&receipt_file)
        .map_err(|_| "release activation time is unreadable")?;
    let installed_at_ms = receipt["installed_at_ms"]
        .as_u64()
        .ok_or("release receipt has no installation time")?;
    if fs::read_to_string(&published).ok().as_deref() != Some(revision) {
        return Err("release activation changed".into());
    }
    let state = state_path(home);
    let lock = File::open(state.join("release-install.lock"))
        .map_err(|_| "release install lock is unavailable")?;
    lock.try_lock_shared()
        .map_err(|_| "release installation is changing")?;
    #[cfg(target_os = "linux")]
    {
        let pending = super::live_services::pending(repo, home)?;
        if !pending.is_empty() {
            return Err(format!(
                "installed, not live: {}",
                pending.into_keys().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    let state = acceptance_state(home, computer, state)?;
    let release = Release {
        repo,
        repository,
        computer,
        revision,
        activated_at_ms: published_at_ms.max(installed_at_ms),
        binaries,
        activation: activation_id(published_at_ms, installed_at_ms),
        bin: binary_dir(home),
        deadline,
        clock: &now_ms,
    };
    release.run_due(&state, selected)
}

/// Put local watches in the same registered state directory the daemon's peer reads.
fn acceptance_state(home: &Path, computer: &str, fallback: PathBuf) -> Result<PathBuf, String> {
    let configured = std::env::var_os("PLANGRAPH_SPAWN_STATE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let registry = host_projection::config_dir(home).join("hosts.json");
    match HostRegistry::load(&registry) {
        Ok(registry) if registry.self_host().id == computer => {
            Ok(configured.unwrap_or_else(|| PathBuf::from(&registry.self_host().state_dir)))
        }
        Ok(_) => Err("host-sync computer differs from the local host registry".into()),
        Err(pg_worker_core::hosts::HostsError::Io(error))
            if error.kind() == io::ErrorKind::NotFound =>
        {
            Ok(configured.unwrap_or(fallback))
        }
        Err(_) => Err("host-sync host registry is unreadable".into()),
    }
}

/// Identify one published installation, including when its revision is reactivated.
pub(crate) fn activation_id(published: u64, installed: u64) -> String {
    format!("activation-{published}-{installed}")
}

impl Release<'_> {
    /// Run a single watch per item from its latest landing on this installation.
    fn run_due(&self, state: &Path, selected: Option<&Item<'_>>) -> Result<usize, String> {
        let dirs = match fs::read_dir(state.join("runs")) {
            Ok(dirs) => dirs,
            Err(error) if selected.is_none() && error.kind() == io::ErrorKind::NotFound => {
                return Ok(0)
            }
            Err(_) => return Err("writer run records are unavailable".into()),
        };
        let mut records = Vec::new();
        for dir in dirs {
            if Instant::now() >= self.deadline {
                return Err("landing lookup reached the host-sync acceptance deadline".into());
            }
            let Ok(dir) = dir else { continue };
            let writer = dir.file_name();
            let Some(writer) = writer.to_str() else {
                continue;
            };
            let Ok(Some(landing)) = chain_record::read::<LandingQueue>(state, writer) else {
                continue;
            };
            if !landing
                .common
                .repository
                .eq_ignore_ascii_case(self.repository)
                || landing.common.state != "merged"
                || selected.is_some_and(|selected| {
                    !landing
                        .common
                        .items
                        .iter()
                        .any(|item| item.key == selected.key)
                })
            {
                continue;
            }
            records.push(landing);
        }
        let source = Source {
            repo: self.repo,
            deadline: self.deadline,
        };
        let mut items = BTreeMap::<&str, Vec<WatchLanding<'_>>>::new();
        let mut unavailable = BTreeMap::new();
        for record in &records {
            let installed = WatchLanding::read(record).and_then(|landing| {
                source
                    .ancestry(landing.merge, self.revision)
                    .map(|contains| contains.then_some(landing))
            });
            for item in record
                .common
                .items
                .iter()
                .filter(|item| selected.is_none_or(|selected| selected.key == item.key))
            {
                match &installed {
                    Ok(Some(landing)) => items.entry(&item.key).or_default().push(*landing),
                    Ok(None) => {}
                    Err(error) => {
                        unavailable.insert(item.key.as_str(), error.clone());
                    }
                }
            }
        }
        for (key, error) in unavailable {
            if selected.is_some() {
                return Err(error);
            }
            items.remove(key);
            eprintln!(
                "WAIT host-sync acceptance: {key}: {}",
                pg_worker_core::redact::redact(&error)
            );
        }
        if selected.is_some() && items.is_empty() {
            return Err("waiting for the landing record on the current release".into());
        }
        let mut checks = 0;
        for (key, landings) in items {
            if Instant::now() >= self.deadline {
                break;
            }
            let result = (|| {
                let mut newest = landings[0];
                for landing in landings.iter().copied().skip(1) {
                    if landing.later_than(newest, &source)? {
                        newest = landing;
                    }
                }
                let merges: BTreeSet<_> = landings.iter().map(|landing| landing.merge).collect();
                let watch_secs = source.watch_seconds(merges)?;
                self.run_one(state, newest, key, watch_secs, selected)
            })();
            match result {
                Ok(ran) => checks += ran,
                Err(error) if selected.is_some() => return Err(error),
                Err(error) => eprintln!(
                    "WAIT host-sync acceptance: {key}: {}",
                    pg_worker_core::redact::redact(&error)
                ),
            }
        }
        Ok(checks)
    }

    /// Advance each watched item without substituting answers from a previous activation.
    fn run_one(
        &self,
        state: &Path,
        landing: WatchLanding<'_>,
        key: &str,
        watch_secs: u64,
        selected: Option<&Item<'_>>,
    ) -> Result<usize, String> {
        let WatchLanding {
            record: landing,
            merge,
            ..
        } = landing;
        let writer = Writer::lock(state, &landing.common.writer_run_id)
            .map_err(|error| error.to_string())?;
        let mut record = match writer.read::<Install>() {
            Ok(Some(record)) => record,
            Ok(None) => {
                let mut common = landing.common.clone();
                common.attempt = 0;
                Receipt {
                    common,
                    detail: Install {
                        entries: Vec::new(),
                    },
                }
            }
            Err(_) => return Err("install record is unreadable".into()),
        };
        if !chain_record::same_batch(&record.common, &landing.common) {
            return Err("install record belongs to another landing".into());
        }
        let source = Source {
            repo: self.repo,
            deadline: self.deadline,
        };
        let Some(plan) = source.plan(self.revision, key)? else {
            if selected.is_some() {
                return Err("item has no acceptance declaration on the installed revision".into());
            }
            return Ok(0);
        };
        if let Some(selected) = selected {
            plan.for_item(selected)?;
        }
        let live = plan.live_on(key, self.computer);
        plan.validate_sources(
            |test| source.has_test(self.revision, test),
            |program| {
                !live.iter().any(|(_, check)| check.command[0] == program)
                    || self.binaries.contains_key(&executable(program))
            },
        )?;
        if live.is_empty() {
            return Ok(0);
        }
        let index = record.detail.entries.iter().position(|entry| {
            entry.item_key() == Some(key)
                && entry.computer == self.computer
                && entry.activation == self.activation
                && entry.revision == self.revision
        });
        let mut entry = index
            .map(|index| record.detail.entries[index].clone())
            .filter(|entry| {
                entry.acceptance_digest == plan.digest() && entry.merge_commit() == Some(merge)
            })
            .unwrap_or_else(|| self.entry(key, merge, plan.digest()));
        let before = entry.clone();
        let checks = self.run_item(&mut entry, &live, watch_secs)?;
        let changed = entry != before;
        if changed {
            if let Some(index) = index {
                record.detail.entries[index] = entry;
            } else {
                record.detail.entries.push(entry);
            }
        }
        let previous_len = record.detail.entries.len();
        self.retain_activations(&mut record.detail, key);
        if !changed && record.detail.entries.len() == previous_len {
            return Ok(checks);
        }
        record.common.attempt = record
            .common
            .attempt
            .checked_add(1)
            .ok_or("install attempt overflow")?;
        record.common.time = chrono::Utc::now();
        record.common.state = "installed".into();
        record.common.reason = None;
        writer.write(&record).map_err(|error| error.to_string())?;
        Ok(checks)
    }

    /// Retain the current watch and the most recent completed watch for this item.
    fn retain_activations(&self, install: &mut Install, key: &str) {
        let same_item =
            |entry: &Activation| entry.item_key() == Some(key) && entry.computer == self.computer;
        let last_proven = install
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                same_item(entry)
                    && entry.activation != self.activation
                    && entry.watch_end_ms().is_some()
                    && !entry.failed()
            })
            .max_by_key(|(_, entry)| entry.activated_at_ms())
            .map(|(index, _)| index);
        let mut index = 0;
        install.entries.retain(|entry| {
            let keep = !same_item(entry)
                || entry.activation == self.activation
                || last_proven == Some(index);
            index += 1;
            keep
        });
    }

    /// Start a new, empty observation history at the published activation.
    fn entry(&self, key: &str, merge: &str, digest: &str) -> Activation {
        Activation::watched(
            key.into(),
            merge.into(),
            self.computer.into(),
            self.activation.clone(),
            self.revision.into(),
            self.activated_at_ms,
            digest.into(),
        )
    }

    /// Use the remaining tick time for direct, receipt-pinned commands.
    fn run_item(
        &self,
        entry: &mut Activation,
        live: &[(&str, &LiveCommand)],
        watch_secs: u64,
    ) -> Result<usize, String> {
        entry.extend_watch(watch_secs);
        let goals: Vec<_> = live.iter().map(|(point, _)| *point).collect();
        let due = entry.due(&goals, (self.clock)(), watch_secs);
        let mut count = 0;
        for (point, check) in live.iter().filter(|(point, _)| due.contains(point)) {
            let left = self
                .deadline
                .saturating_duration_since(Instant::now())
                .as_secs();
            if left == 0 {
                break;
            }
            let spec = self.command(check, left)?;
            let answer = run_bound(&spec);
            let first_failure = entry.observe(point, answer, (self.clock)(), &goals, watch_secs);
            count += 1;
            if first_failure {
                break;
            }
        }
        Ok(count)
    }

    /// Refuse commands outside the verified receipt and bind argv to the exact executable.
    fn command(&self, check: &LiveCommand, seconds: u64) -> Result<Spec, String> {
        let mut command = check.command.clone();
        let name = executable(&command[0]);
        let expected = self
            .binaries
            .get(&name)
            .and_then(Value::as_str)
            .ok_or("acceptance program is outside the current release receipt")?;
        let path = self.bin.join(name);
        if !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
            || !native_binary(&path)
            || sha256_file(&path).ok().as_deref() != Some(expected)
        {
            return Err("acceptance executable changed after release readback".into());
        }
        command[0] = path
            .to_str()
            .ok_or("acceptance executable path is not UTF-8")?
            .into();
        Ok(Spec {
            command,
            expected: check.expected.clone(),
            timeout_secs: check.timeout_secs.min(seconds),
        })
    }
}

/// Accept native executable formats and refuse interpreter scripts in the receipt.
fn native_binary(path: &Path) -> bool {
    let mut magic = [0; 4];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && match magic {
            [0x7f, b'E', b'L', b'F'] => cfg!(unix),
            [b'M', b'Z', _, _] => cfg!(windows),
            [0xfe, 0xed, 0xfa, 0xce | 0xcf]
            | [0xce | 0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe | 0xbf]
            | [0xbe | 0xbf, 0xba, 0xfe, 0xca] => cfg!(target_os = "macos"),
            _ => false,
        }
}

/// Record UTC wall time after a command has finished.
fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}
