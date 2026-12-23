use super::probe::{CommandOutput, Disk, FileRead, Metadata, Probe};
use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::ffi::c_long;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct FakeProbe {
    pub files: BTreeMap<PathBuf, (Metadata, Vec<u8>)>,
    pub commands: BTreeMap<String, (i32, String)>,
    pub reads_fail: bool,
    pub disk: Option<Disk>,
    #[cfg(target_os = "linux")]
    pub io: BTreeMap<u32, c_long>,
}

impl FakeProbe {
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

    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        let query = format!("{program} {}", args.join(" "));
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

    fn http_get(&self, _: &str, _: bool) -> Result<Vec<u8>, String> {
        Err("HTTP request has no fixture".into())
    }
}
