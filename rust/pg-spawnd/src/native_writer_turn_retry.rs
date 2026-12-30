//! The durable, single-use continuation of one named native write.
use pg_spawnd::record_file::{open_record, read_bytes, ReadError};
use pg_worker_core::{
    lockfile::{self, LockGuard},
    run::{record::valid_run_id, record_io::atomic_write_private},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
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

/// Only the owning named write may ask to consume a parked turn. Verify under the worktree lock.
pub(in crate::native_writer_host) struct NamedTurn<'a> {
    pub recover: bool,
    pub verify: &'a mut dyn FnMut() -> Result<Binding, String>,
}

/// A persisted wait or a recovery request made before its due time.
pub(super) fn wait_reason(retry_at: i64) -> String {
    format!("writer_allowance_parked: retry at epoch {retry_at}")
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

impl Binding {
    fn validate(&self, run_id: &str) -> Result<(), String> {
        let write = &self.write;
        if write.run_id != run_id
            || write.model != super::super::WRITER_MODEL
            || ![
                &write.claim,
                &write.selection,
                &write.checkpoint,
                &self.worktree,
            ]
            .into_iter()
            .all(|value| digest(value))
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
    atomic_write_private(path, &bytes).map_err(|err| format!("save writer retry: {err}"))
}

fn state_parent<'a>(directory: &'a Path, run_id: &str) -> Result<&'a Path, String> {
    let parent = directory.parent().ok_or("writer has no run state root")?;
    if !valid_run_id(run_id) || directory.file_name().and_then(|part| part.to_str()) != Some(run_id)
    {
        return Err("writer retry requires the owning named run directory".into());
    }
    // The child can write its own run directory. Keep launch authority in its parent.
    Ok(parent)
}

pub(super) struct Retry {
    path: PathBuf,
    run_id: String,
    _lock: LockGuard,
    parked: Option<Park>,
}

/// The writer can write the public run log. Classify and retain the host-owned process stream.
pub(super) struct Capture {
    file: tempfile::NamedTempFile,
    mirrored: u64,
}

impl Capture {
    pub(super) fn writer(&self) -> io::Result<File> {
        self.file.reopen()
    }

    pub(super) fn mirror(&mut self, log: &mut File) -> io::Result<()> {
        let source = self.file.as_file_mut();
        source.seek(SeekFrom::Start(self.mirrored))?;
        let available = source.metadata()?.len().saturating_sub(self.mirrored);
        self.mirrored += io::copy(&mut source.take(available), log)?;
        Ok(())
    }

    pub(super) fn reader(&mut self) -> io::Result<BufReader<&mut File>> {
        self.file.as_file_mut().rewind()?;
        Ok(BufReader::new(self.file.as_file_mut()))
    }
}

impl Retry {
    /// Load the reservation under its lock. An absent or uncertain reservation cannot be recovered.
    pub(super) fn open(
        directory: &Path,
        run_id: &str,
        recover: bool,
        now: i64,
    ) -> Result<Self, String> {
        let parent = state_parent(directory, run_id)?;
        let path = parent.join(format!("{run_id}.writer-turn-v1.json"));
        let lock = lockfile::try_lock(&parent.join(format!("{run_id}.writer-turn-v1.lock")))
            .map_err(|err| format!("writer retry lock: {err}"))?
            .ok_or("writer retry is already owned")?;
        let parked = match read_bytes(&path) {
            Err(ReadError::Missing) if !recover => None,
            Err(ReadError::Missing) => return Err("no parked writer turn to recover".into()),
            Err(ReadError::Invalid) => return Err("invalid writer retry state".into()),
            Ok(bytes) => {
                match serde_json::from_slice(&bytes).map_err(|_| "invalid writer retry state")? {
                    State::Parked(park) => {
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
                        Some(park)
                    }
                    State::Reserved { .. } | State::Spent(_) => {
                        return Err("writer launch reserved; reconcile the existing turn".into());
                    }
                }
            }
        };
        Ok(Self {
            path,
            run_id: run_id.into(),
            _lock: lock,
            parked,
        })
    }

    pub(super) fn session(&self) -> Option<&str> {
        self.parked.as_ref().map(|park| park.session.as_str())
    }

    /// Refuse configurations where the writer can edit its own continuation authority.
    pub(super) fn verify_capture_scope(&self, command: &Command, cwd: &Path) -> Result<(), String> {
        let parent = self.path.parent().ok_or("writer has no run state root")?;
        let parent = parent.canonicalize().map_err(|error| error.to_string())?;
        let setting = command
            .get_args()
            .find_map(|arg| {
                arg.to_str()?
                    .strip_prefix("sandbox_workspace_write.writable_roots=")
            })
            .ok_or("named writer has no explicit writable roots")?;
        let mut roots: Vec<PathBuf> =
            serde_json::from_str(setting).map_err(|_| "named writer has invalid writable roots")?;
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
        Ok(())
    }

    pub(super) fn capture(&self) -> Result<Capture, String> {
        let parent = self.path.parent().ok_or("writer has no run state root")?;
        let file = tempfile::Builder::new()
            .prefix(&format!("{}.writer-turn-", self.run_id))
            .tempfile_in(parent)
            .map_err(|err| format!("capture named writer turn: {err}"))?;
        Ok(Capture { file, mirrored: 0 })
    }

    /// Consume launch authority before spawning. A lost reply cannot buy a second turn.
    pub(super) fn arm(
        self,
        verify: impl FnOnce() -> Result<Binding, String>,
    ) -> Result<Armed, String> {
        let current = verify()?;
        current.validate(&self.run_id)?;
        let (state, original) = match self.parked {
            Some(park) if park.binding != current => {
                return Err(
                    "parked writer claim, selection, checkpoint or worktree changed".into(),
                );
            }
            Some(park) => (State::Spent(park), None),
            None => (
                State::Reserved {
                    binding: current.clone(),
                },
                Some(current.write),
            ),
        };
        save(&self.path, &state)?;
        Ok(Armed {
            path: self.path,
            _lock: self._lock,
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
    /// Save the interrupted snapshot after the child exits. Recovery itself can never park again.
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
        capture
            .file
            .persist_noclobber(self.path.with_extension("log"))
            .map_err(|err| format!("preserve parked writer log: {err}"))?;
        save(&self.path, &State::Parked(park))?;
        Ok(true)
    }
}
