//! Run the same model-free read check from writer preflight and installed readiness.
use super::{quote, ReadBans};
use crate::{host_command, host_readiness::bwrap_start_failure, run::record_file::open_record};
use same_file::Handle;
use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const READ_DENIAL_CHILD: &str = "--child-read-denial";
const PASSED: &[u8] = b"plangraph sandbox read denial verified\n";
const CONTROL: &[u8] = b"public stand-in\n";
const MARKER: &[u8] = b"plangraph disposable read-denial marker\n";
const MARKER_CHANGED: &str = "credential probe marker was removed, unreadable or replaced";
const DENIAL_FAILED: &str = "Codex did not refuse the credential read denial probe";

/// Keep the fixture local and disposable for the lifetime of one probe.
pub struct ReadDenialProbe(tempfile::TempDir, PathBuf, Handle);

impl ReadDenialProbe {
    /// Open the configured marker or create a private stand-in beside a separate control.
    pub fn new(root: &Path, marker: Option<PathBuf>) -> io::Result<Self> {
        let fixture = tempfile::tempdir_in(root.canonicalize()?)?;
        let scratch_marker = fixture.path().join("keeper.json");
        let marker = marker.unwrap_or_else(|| scratch_marker.clone());
        if marker == scratch_marker {
            fs::write(&marker, MARKER)?;
        }
        fs::write(fixture.path().join("control"), CONTROL)?;
        let identity = marker_identity(&marker)?;
        Ok(Self(fixture, marker, identity))
    }
    /// Retain the verified launch profile, mirroring denial only for the scratch marker.
    pub fn args(&self, bans: &ReadBans, rules: &[String], exe: &Path) -> io::Result<Vec<OsString>> {
        let profile = bans.checked_rules(rules)?;
        let denied = &self.1;
        let mut args = vec![OsString::from("sandbox")];
        args.extend(rules.iter().map(OsString::from));
        if denied.starts_with(self.0.path()) {
            args[6] = format!("{profile},{}=\"none\"}}", quote(denied)?).into();
        }
        args.extend([
            "-c".into(),
            "approval_policy=never".into(),
            "--".into(),
            exe.into(),
            READ_DENIAL_CHILD.into(),
            self.0.path().join("control").into(),
            denied.into(),
        ]);
        Ok(args)
    }
    /// Require the child to report success for both reads.
    pub fn check(&self, command: &mut Command, timeout: Duration) -> io::Result<()> {
        let unchanged = || marker_identity(&self.1).is_ok_and(|marker| marker == self.2);
        let deadline = Instant::now() + timeout;
        let output = unchanged()
            .then(|| {
                host_command::capture_with_environment_until(command.stdin(Stdio::null()), deadline)
            })
            .filter(|_| unchanged())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, MARKER_CHANGED))??;
        if output.status.success() && output.stdout == PASSED {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = if stderr.contains(DENIAL_FAILED) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, DENIAL_FAILED));
        } else if stderr.contains("app-server socket directory") {
            "Codex app-server socket directory must be user-owned and mode 0700"
        } else {
            bwrap_start_failure(&stderr)
                .unwrap_or("Codex could not prove credential denial and readable control")
        };
        Err(io::Error::other(reason))
    }
}
/// Keep an open file identity and require the exact synthetic contents.
fn marker_identity(path: &Path) -> io::Result<Handle> {
    let file = open_record(path)?;
    let mut contents = Vec::new();
    (&file)
        .take(MARKER.len() as u64 + 1)
        .read_to_end(&mut contents)?;
    if contents != MARKER {
        return Err(io::Error::other("invalid disposable probe marker"));
    }
    Handle::from_file(file)
}
/// Report success from inside the sandbox only after observing both outcomes.
pub fn read_denial_child(args: &[String], out: &mut dyn io::Write) -> io::Result<()> {
    let [control, denied, shell @ ..] = args else {
        return Err(io::Error::other("invalid credential probe arguments"));
    };
    if let Some((program, flags)) = shell.split_first() {
        let out = Command::new(program).args(flags).output()?;
        let lines = String::from_utf8_lossy(&out.stdout);
        if !out.status.success()
            || !lines
                .lines()
                .map(str::trim_end)
                .eq(["plangraph-ready", "commit"])
        {
            return Err(io::Error::other(
                "preflight_shell: shell or Git HEAD probe failed",
            ));
        }
    }
    if fs::read(control)? != CONTROL {
        return Err(io::Error::other("invalid sandbox read control"));
    }
    use io::ErrorKind::{NotFound, PermissionDenied};
    match fs::File::open(denied) {
        Err(e) if matches!(e.kind(), NotFound | PermissionDenied) => out.write_all(PASSED),
        Err(e) => Err(e),
        Ok(_) => Err(io::Error::other(DENIAL_FAILED)),
    }
}
