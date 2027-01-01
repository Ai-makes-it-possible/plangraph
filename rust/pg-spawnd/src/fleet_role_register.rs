//! Publish the activity attested by a long-lived Linux coordinator launcher.
use pg_worker_core::{
    lockfile::lock_private,
    run::{
        group_unix::parse_stat,
        record_io::{atomic_write_private_in_existing_dir, ensure_private_dir},
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "Usage: pg-spawnd fleet-role-register --state DIR --run-lock FILE --provider codex|claude --public-label LABEL";
const MAX_LINE: usize = 256;
const RENEW: Duration = Duration::from_secs(5);
const LEASE_SECONDS: u64 = 15;
const STARTUP: Duration = Duration::from_secs(5);

struct Holder {
    pid: u32,
    start: u64,
    boot: String,
    lock: PathBuf,
    device: u64,
    inode: u64,
}

impl Holder {
    /// Bind this child to the actual parent's locked descriptor and Linux process identity.
    fn parent(lock: &Path) -> Result<Self, &'static str> {
        let pid = parent_pid();
        let start = live_start(pid).ok_or("launcher identity unavailable")?;
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map_err(|_| "boot identity unavailable")?;
        let boot = boot.trim();
        if boot.is_empty() {
            return Err("boot identity unavailable");
        }
        let metadata = fs::symlink_metadata(lock).map_err(|_| "launcher lock unavailable")?;
        if !metadata.is_file() {
            return Err("launcher lock must be a regular file");
        }
        let holder = Self {
            pid,
            start,
            boot: boot.into(),
            lock: lock.into(),
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        if fs::metadata("/proc/self/fd/9").is_ok_and(|meta| holder.same_inode(&meta)) {
            return Err("publisher inherited launcher fd 9");
        }
        holder.require_authority()?;
        Ok(holder)
    }

    /// Compare the supplied lock with the inode referenced by the parent descriptor.
    fn same_inode(&self, meta: &Metadata) -> bool {
        meta.is_file() && meta.dev() == self.device && meta.ino() == self.inode
    }

    /// Observe exclusive FLOCK on the parent's open description without opening its fd.
    fn require_authority(&self) -> Result<(), &'static str> {
        let proc = Path::new("/proc").join(self.pid.to_string());
        let live = || parent_pid() == self.pid && live_start(self.pid) == Some(self.start);
        let lock_matches =
            fs::symlink_metadata(&self.lock).is_ok_and(|meta| self.same_inode(&meta));
        let fd_matches = fs::metadata(proc.join("fd/9")).is_ok_and(|meta| self.same_inode(&meta));
        let locked = fs::read_to_string(proc.join("fdinfo/9")).is_ok_and(|info| {
            info.lines().any(|line| {
                let mut fields = line.split_ascii_whitespace();
                fields.next() == Some("lock:")
                    && fields.nth(1) == Some("FLOCK")
                    && fields.next() == Some("ADVISORY")
                    && fields.next() == Some("WRITE")
                    && fields
                        .nth(1)
                        .and_then(|id| id.rsplit_once(':'))
                        .and_then(|(_, inode)| inode.parse().ok())
                        == Some(self.inode)
            })
        });
        if lock_matches && fd_matches && locked && live() {
            Ok(())
        } else {
            Err("launcher no longer holds the exclusive run lock on fd 9")
        }
    }
}

/// The child can obtain its parent PID without trusting launcher-supplied arguments.
fn parent_pid() -> u32 {
    // SAFETY: getppid has no memory or descriptor arguments.
    unsafe { libc::getppid() as u32 }
}

/// Only a live process with a usable stat start tick can hold a role.
fn live_start(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (state, _, start) = parse_stat(&stat)?;
    matches!(state, 'R' | 'S' | 'D' | 'T' | 't' | 'I' | 'K' | 'W' | 'P')
        .then_some(start)
        .filter(|start| *start > 0)
}

enum Message {
    Line(String),
    Tick,
    Closed,
}

struct Pipe {
    file: File,
    pending: Vec<u8>,
}

impl Pipe {
    /// Read unbuffered from the inherited pipe so a renewal can never stall on a partial line.
    fn stdin() -> Result<Self, &'static str> {
        let file = File::from(
            io::stdin()
                .as_fd()
                .try_clone_to_owned()
                .map_err(|_| "launcher pipe unavailable")?,
        );
        if !file
            .metadata()
            .is_ok_and(|meta| meta.mode() & libc::S_IFMT == libc::S_IFIFO)
        {
            return Err("launcher input must be a pipe");
        }
        Ok(Self {
            file,
            pending: Vec::new(),
        })
    }

    /// Wait at most one second before returning a message or yielding to the lease checks.
    fn next(&mut self) -> Result<Message, &'static str> {
        if self.pending.contains(&b'\n') {
            return self.buffered();
        }
        let mut event = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: event is initialized and lives for the duration of poll.
        let ready = unsafe { libc::poll(&mut event, 1, 1_000) };
        if ready == 0
            || (ready < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted)
        {
            return Ok(Message::Tick);
        }
        if ready < 0 || event.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return Err("launcher pipe poll failed");
        }
        if event.revents & libc::POLLHUP != 0 {
            return Ok(Message::Closed);
        }
        let mut bytes = [0; MAX_LINE + 1];
        let size = self
            .file
            .read(&mut bytes)
            .map_err(|_| "launcher pipe read failed")?;
        if size == 0 {
            return Ok(Message::Closed);
        }
        self.pending.extend_from_slice(&bytes[..size]);
        self.buffered()
    }

    /// Consume one complete bounded line, leaving any following message for the next check.
    fn buffered(&mut self) -> Result<Message, &'static str> {
        let end = self.pending.iter().position(|byte| *byte == b'\n');
        if end.unwrap_or(self.pending.len()) > MAX_LINE {
            return Err("launcher message too long");
        }
        let Some(end) = end else {
            return Ok(Message::Tick);
        };
        let mut line: Vec<_> = self.pending.drain(..=end).collect();
        line.pop();
        String::from_utf8(line)
            .map(Message::Line)
            .map_err(|_| "invalid launcher message")
    }

    /// Read the explicit private role key within the launcher's startup budget.
    fn role_key(&mut self, holder: &Holder) -> Result<String, &'static str> {
        let deadline = Instant::now() + STARTUP;
        while Instant::now() < deadline {
            holder.require_authority()?;
            match self.next()? {
                Message::Line(key)
                    if !key.trim().is_empty() && !key.chars().any(char::is_control) =>
                {
                    return Ok(key)
                }
                Message::Line(_) => return Err("invalid stable role key"),
                Message::Closed => return Err("launcher pipe closed during registration"),
                Message::Tick => {}
            }
        }
        Err("launcher did not send a stable role key")
    }
}

/// Read the previous generation under the role lock; a damaged record cannot be replaced.
fn next_generation(path: &Path, key: &str) -> Result<u64, &'static str> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(1),
        Err(_) => return Err("previous role record unavailable"),
    };
    // SAFETY: geteuid does not reference caller memory.
    let uid = unsafe { libc::geteuid() };
    if !file.metadata().is_ok_and(|meta| {
        meta.is_file() && meta.uid() == uid && meta.mode() & 0o077 == 0 && meta.nlink() == 1
    }) {
        return Err("previous role record is not private");
    }
    let record: Value =
        serde_json::from_reader(file.take(4096)).map_err(|_| "previous role record invalid")?;
    if record["name"] != key || record["fleet_role"]["version"] != 1 {
        return Err("previous role record does not match the registration");
    }
    record["seq"]
        .as_u64()
        .filter(|seq| *seq > 0)
        .and_then(|seq| seq.checked_add(1))
        .ok_or("previous role generation invalid or exhausted")
}

/// Read the lease clock with the same Unix epoch as the inventory.
fn now() -> Result<u64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .map_err(|_| "lease clock unavailable")
}

struct Registration {
    path: PathBuf,
    record: Value,
}

impl Registration {
    /// Atomically replace the same private record, retaining its generation at retirement.
    fn publish(&mut self, activity: &str, expiry: u64) -> Result<(), &'static str> {
        self.record["fleet_role"]["activity"] = json!(activity);
        self.record["fleet_role"]["lease_expires_ts"] = json!(expiry);
        atomic_write_private_in_existing_dir(&self.path, self.record.to_string().as_bytes())
            .map_err(|_| "role registration write failed")
    }

    /// Renew only while the parent still holds the original exclusive lock.
    fn serve(
        &mut self,
        holder: &Holder,
        pipe: &mut Pipe,
        out: &mut dyn Write,
    ) -> Result<(), &'static str> {
        let mut activity = "unknown".to_owned();
        acknowledge(out)?;
        let mut last = Instant::now();
        loop {
            let message = pipe.next()?;
            match message {
                Message::Closed => return Ok(()),
                Message::Line(line) => {
                    if !matches!(line.as_str(), "turn" | "event_wait" | "unknown") {
                        return Err("invalid launcher activity");
                    }
                    activity = line;
                    self.renew(holder, &activity)?;
                    last = Instant::now();
                    acknowledge(out)?;
                }
                Message::Tick if last.elapsed() >= RENEW => {
                    self.renew(holder, &activity)?;
                    last = Instant::now();
                }
                Message::Tick => holder.require_authority()?,
            }
        }
    }

    /// Bound every lease from its renewal time and retain the observed activity.
    fn renew(&mut self, holder: &Holder, activity: &str) -> Result<(), &'static str> {
        holder.require_authority()?;
        self.publish(activity, now()?.saturating_add(LEASE_SECONDS))
    }
}

/// Acknowledge a completed publication without echoing private launcher input.
fn acknowledge(out: &mut dyn Write) -> Result<(), &'static str> {
    writeln!(out, "ok")
        .and_then(|()| out.flush())
        .map_err(|_| "launcher acknowledgment failed")
}

/// Take one host-local registration lock for the explicit key and serve until authority ends.
fn run(
    state: &Path,
    holder: Holder,
    provider: &str,
    label: &str,
    out: &mut dyn Write,
) -> Result<(), &'static str> {
    let mut pipe = Pipe::stdin()?;
    let key = pipe.role_key(&holder)?;
    let sessions = state.join("sessions");
    ensure_private_dir(&sessions).map_err(|_| "session registry unavailable")?;
    // SAFETY: geteuid does not reference caller memory.
    let uid = unsafe { libc::geteuid() };
    if !fs::symlink_metadata(&sessions)
        .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0)
    {
        return Err(
            "session registry is not owned by the launcher account or is writable by others",
        );
    }

    let stem = format!("fleet-role-{:x}", Sha256::digest(key.as_bytes()));
    let _guard = lock_private(
        &sessions.join(format!("{stem}.lock")),
        Duration::from_secs(2),
    )
    .map_err(|_| "role registration lock unavailable")?;
    holder.require_authority()?;
    let path = sessions.join(format!("{stem}.json"));
    let seq = next_generation(&path, &key)?;
    let mut registration = Registration {
        path,
        record: json!({
            "name": key,
            "seq": seq,
            "ts": now()?,
            "fleet_role": {
                "version": 1,
                "provider": provider,
                "public_label": label,
                "holder": {"pid": holder.pid, "start_time": holder.start, "boot_id": holder.boot},
            },
        }),
    };
    registration.renew(&holder, "unknown")?;
    // Keep the tombstone under the role lock so takeover cannot race the old publisher's exit.
    let result = registration.serve(&holder, &mut pipe, out);
    let retired = registration.publish("unknown", 0);
    result.and(retired)
}

/// Register one explicit role from a launcher holding its exclusive run lock on fd 9.
pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    if matches!(args, [flag] if matches!(flag.as_str(), "--help" | "-h")) {
        return writeln!(out, "{USAGE}").map_err(|_| "usage output failed".into());
    }
    let [state_flag, state, lock_flag, lock, provider_flag, provider, label_flag, label] = args
    else {
        return Err(USAGE.into());
    };
    if state_flag != "--state"
        || state.is_empty()
        || lock_flag != "--run-lock"
        || lock.is_empty()
        || provider_flag != "--provider"
        || !matches!(provider.as_str(), "codex" | "claude")
        || label_flag != "--public-label"
        || label.len() > 48
        || !label.bytes().any(|byte| byte.is_ascii_alphanumeric())
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-'))
    {
        return Err(USAGE.into());
    }
    let holder = Holder::parent(Path::new(lock))?;
    run(Path::new(state), holder, provider, label, out)
        .map_err(|error| format!("fleet-role-register: {error}"))
}
