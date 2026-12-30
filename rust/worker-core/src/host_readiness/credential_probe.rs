//! Exercise candidate native writer permissions with disposable marker and control reads.
use super::{bwrap_start_failure, credential_policy::Policy, writer_git_dirs};
use crate::{host_command, run::record_file::open_record, sandbox_env};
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
const CONFIG_READABLE: &str = "Codex did not refuse the config marker read";
const SUPPLEMENTAL_READABLE: &str = "Codex did not refuse the supplemental marker read";
const CONFIG_UNSUPPORTED: &str = "config marker denial evidence unsupported";
const SUPPLEMENTAL_UNSUPPORTED: &str = "supplemental marker denial evidence unsupported";
const CONTROL_FAILED: &str = "credential probe could not read control";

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
    let markers = [
        ("config", Some(policy.config_marker.as_path())),
        ("supplemental", policy.supplemental_marker.as_deref()),
    ];
    let identities = markers
        .into_iter()
        .filter_map(|(boundary, path)| path.map(|path| (boundary, path)))
        .map(|(boundary, path)| {
            synthetic_identity(path, MARKER)
                .map(|identity| (boundary, path, identity))
                .map_err(|_| {
                    io::Error::other(format!(
                        "credential probe requires the disposable {boundary} marker"
                    ))
                })
        })
        .collect::<io::Result<Vec<_>>>()?;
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
    sandbox_env::confine_check(&mut command, &policy.account_home);
    #[cfg(windows)]
    if let Some(root) = env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    command
        .current_dir(project)
        .env("CODEX_HOME", &policy.codex_home)
        .arg("sandbox")
        .args(policy.args(&roots)?)
        .args(["-c", "approval_policy=never", "--"])
        .arg(env::current_exe()?)
        .arg(CHILD)
        .arg(&control)
        .args(identities.iter().map(|(_, path, _)| path))
        .stdin(Stdio::null());
    let output = host_command::capture(&mut command, Duration::from_secs(30));
    for (boundary, path, identity) in &identities {
        if !synthetic_identity(path, MARKER).is_ok_and(|current| &current == identity) {
            return Err(io::Error::other(format!(
                "credential probe {boundary} marker was removed, unreadable or replaced"
            )));
        }
    }
    let output = output.map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("credential sandbox probe failed: {}", error.kind()),
        )
    })?;
    if output.status.success() && output.stdout == VERIFIED {
        out.write_all(b"CONFIG-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n")?;
        if policy.supplemental_marker.is_some() {
            out.write_all(b"SUPPLEMENTAL-MARKER-DENIED CONTROL-READABLE MARKER-UNCHANGED\n")?;
        }
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = [
        CONFIG_READABLE,
        SUPPLEMENTAL_READABLE,
        CONFIG_UNSUPPORTED,
        SUPPLEMENTAL_UNSUPPORTED,
        CONTROL_FAILED,
    ]
    .into_iter()
    .find(|&message| stderr.contains(message))
    .unwrap_or_else(|| {
        if bwrap_start_failure(&stderr).is_some() {
            "Codex bwrap sandbox could not start"
        } else {
            "credential sandbox evidence unavailable"
        }
    });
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

/// Write the witness after reading the control and observing every required permission denial.
pub fn child(args: impl Iterator<Item = String>, out: &mut dyn Write) -> io::Result<()> {
    let args: Vec<_> = args.collect();
    let (control, config, supplemental) = match args.as_slice() {
        [control, config] => (control, config, None),
        [control, config, supplemental] => (control, config, Some(supplemental)),
        _ => return Err(io::Error::other("invalid credential probe arguments")),
    };
    synthetic_identity(Path::new(control), CONTROL)
        .map_err(|_| io::Error::other(CONTROL_FAILED))?;
    check_denial(config, CONFIG_READABLE, CONFIG_UNSUPPORTED)?;
    if let Some(marker) = supplemental {
        check_denial(marker, SUPPLEMENTAL_READABLE, SUPPLEMENTAL_UNSUPPORTED)?;
    }
    out.write_all(VERIFIED)
}

/// Require an explicit OS permission denial for a marker.
fn check_denial(marker: &str, readable: &str, unsupported: &str) -> io::Result<()> {
    match open_record(Path::new(marker)) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(()),
        Ok(_) => Err(io::Error::other(readable)),
        Err(_) => Err(io::Error::other(unsupported)),
    }
}
