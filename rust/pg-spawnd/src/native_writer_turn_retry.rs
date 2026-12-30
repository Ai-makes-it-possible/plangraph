//! The durable, single-use continuation of one named native write.
use super::turn_result::{turn_result_at, Failure};
use pg_spawnd::record_file::{open_record, read_bytes, ReadError};
use pg_worker_core::{
    lockfile::{self, LockGuard},
    run::{
        record::valid_run_id,
        record_io::{atomic_write_private_in_existing_dir, ensure_private_dir},
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::Duration,
};

/// The named batch supplies these from its live claim and immutable write inputs.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::native_writer_host) struct WriteIdentity {
    pub run_id: String,
    pub model: String,
    pub claim: String,
    pub selection: String,
    pub checkpoint: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::native_writer_host) struct Binding {
    pub write: WriteIdentity,
    pub worktree: String,
}

pub(in crate::native_writer_host) struct NamedTurn<'a> {
    pub recover: bool,
    pub verify: &'a mut dyn FnMut() -> Result<Binding, String>,
}

pub(super) fn wait_reason(retry_at: i64) -> String {
    format!("writer_allowance_parked: retry at epoch {retry_at}")
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Binding {
    fn validate(&self, run_id: &str) -> Result<(), String> {
        let write = &self.write;
        let digests = [
            &write.claim,
            &write.selection,
            &write.checkpoint,
            &self.worktree,
        ];
        if write.run_id != run_id
            || write.model != super::super::WRITER_MODEL
            || !digests.into_iter().all(|value| digest(value))
        {
            return Err("invalid named writer retry binding".into());
        }
        Ok(())
    }
}

pub(super) fn valid_session(session: &str) -> bool {
    session.len() == 36
        && session.bytes().enumerate().all(|(idx, byte)| {
            if matches!(idx, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Park {
    binding: Binding,
    session: String,
    retry_at: i64,
    log_bytes: u64,
}

impl Park {
    fn validate(&self, run_id: &str) -> Result<(), String> {
        self.binding.validate(run_id)?;
        if !valid_session(&self.session)
            || self.retry_at <= 0
            || chrono::DateTime::from_timestamp(self.retry_at, 0).is_none()
            || self.log_bytes == 0
        {
            return Err("invalid parked writer turn".into());
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum State {
    Reserved { binding: Binding },
    Parked(Park),
    Spent(Park),
}

fn save(path: &Path, state: &State) -> Result<(), String> {
    let bytes = serde_json::to_vec(state).map_err(|err| err.to_string())?;
    atomic_write_private_in_existing_dir(path, &bytes)
        .and_then(|()| sync_parent(path))
        .map_err(|err| format!("save writer retry: {err}"))
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(path.parent().expect("retry path has a parent"))?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(super) struct Retry {
    path: PathBuf,
    run_id: String,
    snapshot: Option<Vec<u8>>,
    parked: Option<Park>,
}

/// The writer can write the public run log. Classify and retain the host-owned process stream.
pub(super) struct Capture {
    file: tempfile::NamedTempFile,
    mirrored: u64,
    observations: Vec<(u64, i64)>,
}

impl Capture {
    pub(super) fn writer(&self) -> io::Result<File> {
        self.file.reopen()
    }

    pub(super) fn mirror(&mut self, log: &mut File) -> io::Result<()> {
        let source = self.file.as_file_mut();
        source.seek(SeekFrom::Start(self.mirrored))?;
        let meta = source.metadata()?;
        let available = meta.len().saturating_sub(self.mirrored);
        if available != 0 {
            self.observations.push((
                meta.len(),
                chrono::DateTime::<chrono::Utc>::from(meta.modified()?).timestamp(),
            ));
            self.mirrored += io::copy(&mut source.take(available), log)?;
        }
        Ok(())
    }

    pub(super) fn result(
        &mut self,
        status: ExitStatus,
        session: Option<&str>,
    ) -> Result<String, Failure> {
        let file = self.file.as_file_mut();
        file.rewind().map_err(|error| error.to_string())?;
        let observed = |offset| {
            self.observations[self.observations.partition_point(|(end, _)| *end < offset)].1
        };
        turn_result_at(
            BufReader::new(file.take(self.mirrored)),
            status,
            session,
            Some(observed),
        )
    }

    pub(super) fn reconcile(self, error: &str) -> String {
        match self.file.keep() {
            Ok((file, path)) => {
                let sync = file.sync_all().and_then(|()| sync_parent(&path));
                format!("{error}; retained {} (sync: {sync:?})", path.display())
            }
            Err(keep) => format!("{error}; retain private writer output: {keep}"),
        }
    }
}

impl Retry {
    pub(super) fn read(
        directory: &Path,
        run_id: &str,
        recover: bool,
        now: i64,
    ) -> Result<Self, String> {
        if !valid_run_id(run_id) || !directory.ends_with(Path::new("runs").join(run_id)) {
            return Err("writer retry requires the owning named run directory".into());
        }
        let root = directory.ancestors().nth(2).unwrap_or(Path::new("."));
        let path = root
            .canonicalize()
            .map_err(|err| err.to_string())?
            .join("writer-retries")
            .join(format!("{run_id}.writer-turn-v1.json"));
        let (snapshot, parked) = match read_bytes(&path) {
            Err(ReadError::Missing) if !recover => (None, None),
            Err(ReadError::Missing) => return Err("no parked writer turn to recover".into()),
            Err(ReadError::Invalid) => return Err("invalid writer retry state".into()),
            Ok(bytes) => {
                let State::Parked(park) =
                    serde_json::from_slice(&bytes).map_err(|_| "invalid writer retry state")?
                else {
                    return Err("writer launch reserved; reconcile the existing turn".into());
                };
                park.validate(run_id)?;
                if !recover || now < park.retry_at {
                    return Err(wait_reason(park.retry_at));
                }
                let log = open_record(&path.with_extension("log"))
                    .and_then(|file| file.metadata())
                    .map_err(|error| format!("parked writer log unavailable: {error}"))?;
                if log.len() != park.log_bytes {
                    return Err("parked writer log length changed".into());
                }
                (Some(bytes), Some(park))
            }
        };
        Ok(Self {
            path,
            run_id: run_id.into(),
            snapshot,
            parked,
        })
    }

    pub(super) fn session(&self) -> Option<&str> {
        self.parked.as_ref().map(|park| park.session.as_str())
    }

    pub(super) fn lock(&self, command: &Command, cwd: &Path) -> Result<LockGuard, String> {
        let parent = self.path.parent().expect("retry directory");
        match parent.symlink_metadata() {
            Ok(meta) if meta.is_dir() => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            _ => return Err("named writer retry directory is invalid".into()),
        }
        let prefix = "sandbox_workspace_write.writable_roots=";
        let mut roots: Vec<PathBuf> = command
            .get_args()
            .find_map(|arg| arg.to_str()?.strip_prefix(prefix))
            .and_then(|setting| serde_json::from_str(setting).ok())
            .ok_or("named writer requires valid explicit writable roots")?;
        roots.extend([cwd.to_owned(), std::env::temp_dir()]);
        #[cfg(unix)]
        roots.push(PathBuf::from("/tmp"));
        for root in roots {
            match root.canonicalize() {
                Ok(root) if parent.starts_with(&root) => {
                    return Err("named writer can write its retry authority".into());
                }
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(format!("verify named writer writable root: {error}"));
                }
                _ => {}
            }
        }
        ensure_private_dir(parent)
            .and_then(|()| sync_parent(parent))
            .map_err(|err| err.to_string())?;
        let lock = lockfile::lock_private(&self.path.with_extension("lock"), Duration::ZERO)
            .map_err(|err| format!("writer retry lock: {err}"))?;
        let current = read_bytes(&self.path);
        if current.as_deref() != self.snapshot.as_deref().ok_or(&ReadError::Missing) {
            return Err("writer retry state changed while preparing the command".into());
        }
        Ok(lock)
    }

    pub(super) fn capture(&self) -> Result<Capture, String> {
        let parent = self.path.parent().ok_or("writer has no run state root")?;
        let file = tempfile::Builder::new()
            .prefix(&format!("{}.writer-turn-", self.run_id))
            .tempfile_in(parent)
            .map_err(|err| format!("capture named writer turn: {err}"))?;
        Ok(Capture {
            file,
            mirrored: 0,
            observations: Vec::new(),
        })
    }

    pub(super) fn arm(
        self,
        lock: LockGuard,
        verify: impl FnOnce() -> Result<Binding, String>,
        before_launch: impl FnOnce() -> Result<(), String>,
    ) -> Result<Armed, String> {
        let current = verify()?;
        current.validate(&self.run_id)?;
        let original = self.parked.is_none().then(|| current.write.clone());
        let state = match self.parked {
            Some(park) if park.binding != current => {
                return Err("parked writer binding changed".into())
            }
            Some(park) => State::Spent(park),
            None => State::Reserved { binding: current },
        };
        before_launch()?;
        save(&self.path, &state)?;
        Ok(Armed {
            path: self.path,
            _lock: lock,
            original,
        })
    }
}

pub(super) struct Armed {
    path: PathBuf,
    _lock: LockGuard,
    original: Option<WriteIdentity>,
}

impl Armed {
    pub(super) fn park(
        self,
        verify: impl FnOnce() -> Result<Binding, String>,
        session: String,
        retry_at: i64,
        capture: Capture,
    ) -> Result<bool, String> {
        let Some(original) = self.original else {
            return Ok(false);
        };
        (|| {
            let binding = verify()?;
            if binding.write != original {
                return Err("interrupted writer's original binding changed".into());
            }
            let file = capture.file.as_file();
            let log_bytes = file.metadata().map_err(|err| err.to_string())?.len();
            let park = Park {
                binding,
                session,
                retry_at,
                log_bytes,
            };
            park.validate(&original.run_id)?;
            file.sync_all().map_err(|err| err.to_string())?;
            fs::hard_link(capture.file.path(), self.path.with_extension("log"))
                .map_err(|err| format!("preserve parked writer log: {err}"))?;
            save(&self.path, &State::Parked(park))?;
            Ok(true)
        })()
        .map_err(|error: String| capture.reconcile(&error))
    }
}

pub(super) fn poll(child: &mut std::process::Child, named: bool) -> io::Result<Option<ExitStatus>> {
    #[cfg(unix)]
    let pid = child.id() as i32;
    #[cfg(target_os = "linux")]
    if named {
        if !pg_worker_core::run::group_unix::leader_exited(child)? {
            return Ok(None);
        }
        // The unreaped leader pins the process-group ID until the signal is sent.
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
        }
    }
    let status = child.try_wait()?;
    #[cfg(unix)]
    if named && status.is_some() {
        let absent = unsafe { libc::killpg(pid, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if !absent {
            return Err(io::Error::other("named writer process group did not stop"));
        }
    }
    #[cfg(not(unix))]
    let _ = named;
    Ok(status)
}
