//! Exercise the candidate native writer permissions with two disposable reads.
use super::{bwrap_start_failure, credential_policy::Policy, writer_git_dirs};
use crate::{host_command, run::record_file::open_record};
use same_file::Handle;
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub const CHILD: &str = "--child-read-denial";
const VERIFIED: &[u8] = b"plangraph sandbox read denial verified\n";
const MARKER: &[u8] = b"plangraph disposable read-denial marker\n";
const CONTROL: &[u8] = b"public stand-in\n";
const MARKER_CHANGED: &str = "credential probe marker was removed, unreadable or replaced";
const DENIAL_FAILED: &str = "Codex did not refuse the credential read denial probe";

/// Run the explicit, model-free readiness check without creating a readiness receipt.
pub fn run(args: impl Iterator<Item = String>, out: &mut dyn Write) -> io::Result<()> {
    let mut project = env::current_dir()?;
    let mut codex = PathBuf::from("codex");
    let mut scratch = env::temp_dir();
    let mut args = args.peekable();
    while let Some(flag) = args.next() {
        let option = match flag.as_str() {
            "--project" => &mut project,
            "--codex" => &mut codex,
            "--scratch-root" => &mut scratch,
            "--json" => {
                return Err(io::Error::other(
                    "--json cannot be combined with --credential-probe",
                ))
            }
            _ => return Err(io::Error::other("unsupported credential probe option")),
        };
        let value = args
            .next_if(|value| !value.starts_with("--"))
            .ok_or_else(|| io::Error::other("missing credential probe option value"))?;
        *option = value.into();
    }
    if env::var("PLANGRAPH_NATIVE_WRITER_READ_DENIAL").as_deref() != Ok("1") {
        return Err(io::Error::other(
            "credential probe requires PLANGRAPH_NATIVE_WRITER_READ_DENIAL=1",
        ));
    }
    let project = project
        .canonicalize()
        .map_err(|_| io::Error::other("credential probe project unavailable"))?;
    let policy = Policy::load(&project)?;
    let identity = synthetic_identity(&policy.marker, MARKER)
        .map_err(|_| io::Error::other("credential probe requires the disposable marker"))?;
    let fixture = scratch
        .canonicalize()
        .and_then(tempfile::tempdir_in)
        .map_err(|_| io::Error::other("credential probe scratch unavailable"))?;
    let control = fixture.path().join("control");
    fs::write(&control, CONTROL)
        .map_err(|_| io::Error::other("credential probe could not create readable control"))?;
    let roots = writer_git_dirs(&project, None)
        .map_err(|_| io::Error::other("credential probe requires a Git checkout"))?;
    let mut command = Command::new(codex);
    command
        .current_dir(project)
        .env("CODEX_HOME", &policy.codex_home)
        .arg("sandbox")
        .args(policy.args(&roots)?)
        .args(["-c", "approval_policy=never", "--"])
        .arg(env::current_exe()?)
        .arg(CHILD)
        .arg(&control)
        .arg(&policy.marker)
        .stdin(Stdio::null());
    let output = host_command::capture(&mut command, Duration::from_secs(30));
    if !synthetic_identity(&policy.marker, MARKER).is_ok_and(|current| current == identity) {
        return Err(io::Error::other(MARKER_CHANGED));
    }
    let output = output.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("credential sandbox probe failed: {}", error.kind()),
        )
    })?;
    if output.status.success() && output.stdout == VERIFIED {
        return out.write_all(b"CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n");
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = if stderr.contains(DENIAL_FAILED) {
        DENIAL_FAILED
    } else if bwrap_start_failure(&stderr).is_some() {
        "Codex bwrap sandbox could not start"
    } else {
        "Codex could not prove credential denial and readable control"
    };
    Err(io::Error::other(reason))
}

/// Require exact synthetic content and keep the file identity open across the probe.
fn synthetic_identity(path: &Path, expected: &[u8]) -> io::Result<Handle> {
    let file = open_record(path)?;
    let mut contents = Vec::new();
    (&file)
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut contents)?;
    if contents != expected {
        return Err(io::Error::other("invalid synthetic credential probe input"));
    }
    Handle::from_file(file)
}

/// Write the witness only after reading the control and observing a refused marker open.
pub fn child(args: impl Iterator<Item = String>, out: &mut dyn Write) -> io::Result<()> {
    let args: Vec<_> = args.collect();
    let [control, marker] = args.as_slice() else {
        return Err(io::Error::other("invalid credential probe arguments"));
    };
    synthetic_identity(Path::new(control), CONTROL)
        .map_err(|_| io::Error::other("credential probe could not read control"))?;
    use io::ErrorKind::{NotFound, PermissionDenied};
    match open_record(Path::new(marker)) {
        Err(error) if matches!(error.kind(), NotFound | PermissionDenied) => {
            out.write_all(VERIFIED)
        }
        _ => Err(io::Error::other(DENIAL_FAILED)),
    }
}
