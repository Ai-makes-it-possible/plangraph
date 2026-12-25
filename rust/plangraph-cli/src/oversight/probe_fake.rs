use super::probe::{CommandOutput, Disk, FileRead, Metadata, Probe};
use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::ffi::c_long;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub(super) struct FakeProbe {
    pub files: BTreeMap<PathBuf, (Metadata, Vec<u8>)>,
    pub commands: BTreeMap<String, (i32, String)>,
    pub reads_fail: bool,
    pub disk: Option<Disk>,
    #[cfg(target_os = "linux")]
    pub io: BTreeMap<u32, c_long>,
    pub http: BTreeMap<String, Vec<u8>>,
    /// Replies by `METHOD path`, for requests whose status matters.
    pub statuses: BTreeMap<String, (u16, String)>,
    /// Commands that answer only after this long.
    pub slow: BTreeMap<String, Duration>,
    /// Each command and keeper view asked for, with the time limit it was given.
    pub limits: Mutex<Vec<(String, Duration)>>,
    /// A directory put in place once a command runs, so that no file can be written there.
    pub obstruct: Option<PathBuf>,
}

impl FakeProbe {
    fn limit(&self, asked: &str, limit: Duration) {
        self.limits.lock().unwrap().push((asked.into(), limit));
    }

    pub fn file(&mut self, path: impl Into<PathBuf>, inode: u64, at: i64, data: impl AsRef<[u8]>) {
        let bytes = data.as_ref().to_vec();
        let meta = Metadata {
            id: (1, inode),
            modified: at,
            len: bytes.len() as u64,
            file: true,
        };
        self.files.insert(path.into(), (meta, bytes));
    }
}

impl Probe for FakeProbe {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> io::Result<Option<FileRead>> {
        if self.reads_fail {
            return Err(io::Error::other("signal unreadable"));
        }
        Ok(self.files.get(path).map(|(meta, bytes)| {
            let start = if expected == Some(meta.id) && offset <= meta.len {
                offset
            } else {
                0
            };
            FileRead {
                meta: meta.clone(),
                start,
                bytes: bytes[start as usize..].to_vec(),
            }
        }))
    }

    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        Ok(self.files.get(path).map(|(meta, _)| meta.clone()))
    }

    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        Ok(self
            .files
            .keys()
            .filter(|file| file.parent() == Some(path))
            .cloned()
            .collect())
    }

    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<CommandOutput, String> {
        let query = format!("{program} {}", args.join(" "));
        self.limit(&query, limit);
        if let Some(path) = &self.obstruct {
            std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
        }
        if let Some(delay) = self.slow.get(&query) {
            std::thread::sleep((*delay).min(limit));
            if *delay > limit {
                return Err(format!("{program}: timed out"));
            }
        }
        let (code, stdout) = self.commands.get(&query).ok_or("command has no fixture")?;
        Ok(CommandOutput {
            code: Some(*code),
            stdout: stdout.clone(),
        })
    }

    fn statvfs(&self, _: &Path) -> Result<Disk, String> {
        self.disk.ok_or_else(|| "disk has no fixture".into())
    }

    #[cfg(target_os = "linux")]
    fn io_priority(&self, pid: u32) -> Option<c_long> {
        self.io.get(&pid).copied()
    }

    fn keeper_view(&self, path: &str, limit: Duration) -> Result<Vec<u8>, String> {
        self.limit(path, limit);
        self.http_get(path, true)
    }

    fn http_status(&self, method: &str, path: &str) -> Result<(u16, String), String> {
        let asked = format!("{method} {path}");
        let found = self.statuses.get(&asked).cloned();
        found.ok_or_else(|| "HTTP request has no fixture".into())
    }

    fn http_get(&self, path: &str, _: bool) -> Result<Vec<u8>, String> {
        let body = self.http.get(path).cloned();
        body.ok_or_else(|| "HTTP request has no fixture".into())
    }
}
