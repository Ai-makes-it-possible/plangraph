use super::probe::{CommandOutput, Disk, FileRead, Metadata, Probe};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct FakeProbe {
    pub files: BTreeMap<PathBuf, (Metadata, Vec<u8>)>,
    pub commands: BTreeMap<String, (i32, String)>,
    pub reads_fail: bool,
    pub disk: Option<Disk>,
    pub http: BTreeMap<String, Vec<u8>>,
    /// Commands that answer only after this long.
    pub slow: BTreeMap<String, std::time::Duration>,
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
    ) -> Result<Option<FileRead>, String> {
        if self.reads_fail {
            return Err("signal unreadable".into());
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
        if let Some(delay) = self.slow.get(&query) {
            std::thread::sleep(*delay);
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

    fn http_get(&self, path: &str, _: bool) -> Result<Vec<u8>, String> {
        let body = self.http.get(path).cloned();
        body.ok_or_else(|| "HTTP request has no fixture".into())
    }
}
