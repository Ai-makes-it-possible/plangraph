use pg_worker_core::host_command::capture;
use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::ffi::c_long;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

const FILE_CAP: u64 = 8 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug)]
pub(super) struct Metadata {
    pub id: (u64, u64),
    pub modified: i64,
    pub len: u64,
    pub file: bool,
}

#[derive(Clone, Debug)]
pub(super) struct FileRead {
    pub meta: Metadata,
    pub start: u64,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Disk {
    pub free: u64,
    pub total: u64,
}

#[derive(Debug)]
pub(super) struct CommandOutput {
    pub code: Option<i32>,
    pub stdout: String,
}

pub(super) trait Probe: Send + Sync {
    /// Read one effective configuration setting.
    fn setting(&self, _: &str) -> Option<&str> {
        None
    }

    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> io::Result<Option<FileRead>>;
    /// Read metadata for a signal path.
    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String>;
    /// List the entries of a signal directory.
    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String>;
    /// Capture a read-only observation command that must end within `limit`.
    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<CommandOutput, String>;
    /// Capture a bounded read-only observation command.
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        self.run_within(program, args, COMMAND_TIMEOUT)
    }
    /// Read line-oriented command output without enforcing the small capture budget.
    fn lines(
        &self,
        program: &str,
        args: &[&str],
        visit: &mut dyn FnMut(&str) -> io::Result<()>,
    ) -> Result<(), String> {
        let output = self.run(program, args)?;
        if output.code != Some(0) {
            return Err(format!("{program} failed"));
        }
        for line in output.stdout.lines() {
            visit(line).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
    /// Read free and total filesystem bytes.
    fn statvfs(&self, path: &Path) -> Result<Disk, String>;
    /// Read the raw I/O priority of a process; `None` when it cannot be read.
    #[cfg(target_os = "linux")]
    fn io_priority(&self, _: u32) -> Option<c_long> {
        None
    }

    /// Read a bounded keeper response.
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String>;

    /// Send one request without a token and return the status with the body.
    fn http_status(&self, _method: &str, _path: &str) -> Result<(u16, String), String> {
        Err("this probe reads no HTTP status".into())
    }

    /// Read an authenticated keeper view that must answer within `limit`.
    fn keeper_view(&self, path: &str, limit: Duration) -> Result<Vec<u8>, String>;

    /// Read a complete signal file within the probe limit.
    fn read_file(&self, path: &Path) -> Result<Option<Vec<u8>>, String> {
        self.read_file_bounded(path, FILE_CAP)
    }

    /// Read a whole publication up to its own limit, rejecting a change of file during the read.
    fn read_file_bounded(&self, path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
        let Some(first) = self.file_chunk(path, None, 0).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        let meta = first.meta;
        if meta.len > limit {
            return Err("signal file exceeds the read limit".into());
        }
        let mut bytes = first.bytes;
        while (bytes.len() as u64) < meta.len {
            let offset = bytes.len() as u64;
            let next = self
                .file_chunk(path, Some(meta.id), offset)
                .map_err(|e| e.to_string())?
                .ok_or("signal file disappeared during read")?;
            if next.start != offset
                || next.meta.id != meta.id
                || next.meta.len != meta.len
                || next.meta.modified != meta.modified
                || next.bytes.is_empty()
            {
                return Err("signal file changed during read".into());
            }
            bytes.extend(next.bytes);
        }
        if bytes.len() as u64 != meta.len {
            return Err("signal file changed during read".into());
        }
        Ok(Some(bytes))
    }
}

pub(super) struct SystemProbe {
    pub env: BTreeMap<String, String>,
}

fn metadata(meta: &fs::Metadata) -> Metadata {
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let id = (0, 0);
    Metadata {
        id,
        modified: meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |time| time.as_secs() as i64),
        len: meta.len(),
        file: meta.is_file(),
    }
}

fn missing<T>(result: io::Result<T>) -> Result<Option<T>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

impl Probe for SystemProbe {
    /// Read one effective configuration setting.
    fn setting(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str)
    }

    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> io::Result<Option<FileRead>> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let meta = metadata(&file.metadata()?);
        if !meta.file {
            return Err(io::Error::other("signal path is not a regular file"));
        }
        let start = if expected == Some(meta.id) && offset <= meta.len {
            offset
        } else {
            0
        };
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(FILE_CAP).read_to_end(&mut bytes)?;
        Ok(Some(FileRead { meta, start, bytes }))
    }

    /// Read metadata for a signal path.
    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        missing(fs::symlink_metadata(path)).map(|meta| meta.as_ref().map(metadata))
    }

    /// List the entries of a signal directory.
    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        let Some(dir) = missing(fs::read_dir(path))? else {
            return Ok(Vec::new());
        };
        dir.map(|entry| entry.map(|entry| entry.path()).map_err(|e| e.to_string()))
            .collect()
    }

    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<CommandOutput, String> {
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(&self.env)
            .env("LC_ALL", "C")
            .env("TZ", "UTC");
        let out = capture(&mut command, limit).map_err(|e| format!("{program}: {e}"))?;
        let stdout =
            String::from_utf8(out.stdout).map_err(|_| format!("{program} returned non-UTF8"))?;
        Ok(CommandOutput {
            code: out.status.code(),
            stdout,
        })
    }

    /// Read completed command output line by line from its bounded-time spool.
    fn lines(
        &self,
        program: &str,
        args: &[&str],
        visit: &mut dyn FnMut(&str) -> io::Result<()>,
    ) -> Result<(), String> {
        use std::io::{BufRead, BufReader};
        let mut command = Command::new(program);
        command
            .args(args)
            .envs(&self.env)
            .env("LC_ALL", "C")
            .env("TZ", "UTC");
        pg_worker_core::host_command::output_file(&mut command, COMMAND_TIMEOUT, |file| {
            for line in BufReader::new(file).lines() {
                visit(&line?)?;
            }
            Ok(())
        })
        .map_err(|error| format!("{program}: {error}"))
    }

    /// Read free and total filesystem bytes.
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        statvfs(path)
    }

    #[cfg(target_os = "linux")]
    fn io_priority(&self, pid: u32) -> Option<c_long> {
        pg_worker_core::priority::io_priority(pid)
    }

    fn keeper_view(&self, path: &str, limit: Duration) -> Result<Vec<u8>, String> {
        let client = crate::keeper_events::Client::new(&self.env)?;
        let value: serde_json::Value = client.get_within(path, limit)?;
        serde_json::to_vec(&value).map_err(|e| e.to_string())
    }

    fn http_status(&self, method: &str, path: &str) -> Result<(u16, String), String> {
        let url = self.env.get("PG_URL").ok_or("PG_URL required")?;
        let url = format!("{}/{path}", url.trim_end_matches('/'));
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(COMMAND_TIMEOUT))
            .build()
            .into();
        let sent = match method {
            "GET" => agent.get(url).call(),
            "POST" => agent.post(url).send_empty(),
            _ => return Err(format!("no probe sends {method}")),
        };
        let mut response = sent.map_err(|_| "keeper request failed")?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(FILE_CAP)
            .read_to_string()
            .map_err(|_| "cannot read keeper response body")?;
        Ok((status, body))
    }

    /// Read a bounded keeper response.
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        if authenticated {
            return self.keeper_view(path, crate::keeper_events::CLIENT_LIMIT);
        }
        let url = self.env.get("PG_URL").ok_or("PG_URL required")?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(COMMAND_TIMEOUT))
            .build()
            .into();
        let mut response = agent
            .get(format!("{}/{path}", url.trim_end_matches('/')))
            .call()
            .map_err(|error| match error {
                ureq::Error::StatusCode(code) => format!("keeper returned HTTP {code}"),
                _ => "keeper request failed".into(),
            })?;
        response
            .body_mut()
            .with_config()
            .limit(FILE_CAP)
            .read_to_vec()
            .map_err(|_| "cannot read keeper response body".into())
    }
}

#[cfg(unix)]
/// Read free and total filesystem bytes.
fn statvfs(path: &Path) -> Result<Disk, String> {
    let info = pg_worker_core::disk_runtime::disk_space(path).map_err(|e| e.to_string())?;
    Ok(Disk {
        free: info.free,
        total: info.total,
    })
}

#[cfg(not(unix))]
/// Read free and total filesystem bytes.
fn statvfs(_: &Path) -> Result<Disk, String> {
    Err("statvfs requires Unix".into())
}

#[cfg(all(test, unix))]
#[path = "probe_tests.rs"]
mod tests;
