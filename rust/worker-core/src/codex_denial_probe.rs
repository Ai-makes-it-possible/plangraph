//! Run the same model-free read check from writer preflight and installed readiness.
use super::{quote, ReadBans};
use crate::{host_command, host_readiness::bwrap_start_failure};
use std::{
    ffi::OsString,
    fs, io,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub const READ_DENIAL_CHILD: &str = "--child-read-denial";
const PASSED: &[u8] = b"plangraph sandbox read denial verified\n";
const CONTROL: &[u8] = b"public stand-in\n";
const DENIAL_FAILED: &str = "Codex did not refuse the credential read denial probe";

/// Keep the fixture local and disposable for the lifetime of one probe.
pub struct ReadDenialProbe(tempfile::TempDir);

impl ReadDenialProbe {
    /// Create an initially readable private stand-in and a separate readable control.
    pub fn new(root: &Path) -> io::Result<Self> {
        let fixture = tempfile::tempdir_in(root)?;
        fs::write(fixture.path().join("keeper.json"), b"private stand-in\n")?;
        fs::write(fixture.path().join("control"), CONTROL)?;
        Ok(Self(fixture))
    }

    /// Retain the verified launch profile and mirror its denial onto the stand-in.
    pub fn args(&self, bans: &ReadBans, rules: &[String], exe: &Path) -> io::Result<Vec<OsString>> {
        bans.checked_rules(rules)?;
        let denied = self.0.path().join("keeper.json");
        let canonical = denied.canonicalize()?;
        let mut table = rules[5]
            .trim_end()
            .strip_suffix('}')
            .ok_or_else(|| io::Error::other("invalid writer filesystem profile"))?
            .to_owned();
        table.push_str(&format!(",{}=\"none\"", quote(&denied)?));
        if canonical != denied {
            table.push_str(&format!(",{}=\"none\"", quote(&canonical)?));
        }
        table.push('}');
        let mut args = vec![OsString::from("sandbox")];
        args.extend(rules[..5].iter().map(|rule| OsString::from(rule.as_str())));
        args.extend([
            OsString::from(table),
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
    pub fn check(command: &mut Command) -> io::Result<()> {
        let output = host_command::capture_with_environment_until(
            command.stdin(Stdio::null()),
            Instant::now() + Duration::from_secs(30),
        )?;
        if output.status.success() && output.stdout == PASSED {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = if stderr.contains(DENIAL_FAILED) {
            DENIAL_FAILED
        } else if stderr.contains("app-server socket directory") {
            "Codex app-server socket directory must be user-owned and mode 0700"
        } else {
            bwrap_start_failure(&stderr)
                .unwrap_or("Codex could not prove credential denial and readable control")
        };
        Err(io::Error::other(reason))
    }
}

/// Report success from inside the sandbox only after observing both outcomes.
pub fn read_denial_child(args: &[String], out: &mut dyn io::Write) -> io::Result<()> {
    let [control, denied] = args else {
        return Err(io::Error::other(
            "invalid credential denial child arguments",
        ));
    };
    if fs::read(control)? != CONTROL {
        return Err(io::Error::other("invalid sandbox read control"));
    }
    use io::ErrorKind::{NotFound, PermissionDenied};
    if fs::File::open(denied).is_err_and(|err| matches!(err.kind(), NotFound | PermissionDenied)) {
        return out.write_all(PASSED);
    }
    Err(io::Error::other(DENIAL_FAILED))
}
