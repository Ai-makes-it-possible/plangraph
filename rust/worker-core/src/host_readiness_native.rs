//! Native Codex readiness probes and writer clone preparation.
use super::{
    bwrap_start_failure, codex_sandbox::quote, writer_git_dirs, writer_sandbox_args, Probe, Runner,
    WRITER_SANDBOX,
};
use crate::{host_command, workspace_resolver::git_command};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Prepare a local writer checkout with its own Git objects and pack indexes.
pub fn clone_writer_checkout(source: &Path, destination: &Path) -> io::Result<()> {
    let source = source.canonicalize()?;
    let destination = std::path::absolute(destination)?;
    // Transport the reachable objects even when the source itself uses alternates.
    host_command::output(
        git_command(&source)
            .args(["clone", "--no-local", "--"])
            .arg(&source)
            .arg(destination),
        Duration::from_secs(120),
    )
    .map(|_| ())
}

pub struct Native {
    pub codex: PathBuf,
    pub executable: PathBuf,
    pub tool_path: Option<String>,
}
/// Run Git against the scratch checkout using an explicit probe identity.
fn git(dir: &Path, args: &[&std::ffi::OsStr]) -> io::Result<()> {
    host_command::output(
        git_command(dir)
            .args([
                "-c",
                "user.name=Readiness",
                "-c",
                "user.email=readiness@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args),
        Duration::from_secs(15),
    )
    .map(|_| ())
}
/// Write, stage and commit one file inside the sandbox's scratch checkout.
pub fn commit_child(worktree: &Path) -> io::Result<()> {
    fs::write(worktree.join("ready.txt"), "ready\n")?;
    git(worktree, &["add".as_ref(), "ready.txt".as_ref()])?;
    git(
        worktree,
        &[
            "commit".as_ref(),
            "--allow-empty".as_ref(),
            "-qm".as_ref(),
            "readiness probe".as_ref(),
        ],
    )
}
/// Match the writer profile and set writable Git directories for the chosen checkout.
fn configure_sandbox(
    command: &mut Command,
    cwd: &Path,
    sandbox: &str,
    roots: &[PathBuf],
) -> io::Result<()> {
    command.current_dir(cwd).arg("sandbox");
    if sandbox == WRITER_SANDBOX {
        command.args(writer_sandbox_args(roots, None)?);
    } else {
        command.args(["-c", &format!("sandbox_mode=\"{sandbox}\"")]);
    }
    Ok(())
}

impl Runner for Native {
    /// Probe the installed CLI, or exercise Git writes inside the writer sandbox.
    fn probe(&mut self, probe: Probe, scratch: &Path, sandbox: &str) -> io::Result<()> {
        let mut cmd = Command::new(&self.codex);
        if let Some(path) = &self.tool_path {
            cmd.env("PATH", path);
        }
        match probe {
            Probe::Version => {
                cmd.arg("--version");
            }
            Probe::Login => {
                cmd.args(["login", "status"]);
            }
            Probe::Sandbox => {
                if sandbox == WRITER_SANDBOX {
                    let probe = ReadBanProbe::new(scratch)?;
                    let rules = writer_sandbox_args(&[], None)?;
                    return probe_read_ban(
                        cmd.current_dir(scratch)
                            .args(probe.args(&rules, &self.executable)?),
                    );
                }
                configure_sandbox(&mut cmd, scratch, sandbox, &[])?;
                let out = host_command::capture(
                    cmd.arg("--").arg(&self.executable).arg("--child-start"),
                    Duration::from_secs(30),
                )?;
                if out.status.success() {
                    return Ok(());
                }
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                return Err(io::Error::other(
                    bwrap_start_failure(&stderr)
                        .or_else(|| bwrap_start_failure(&stdout))
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            format!("Codex sandbox startup failed ({})", out.status)
                        }),
                ));
            }
            Probe::Commit => {
                return self.probe_checkouts(scratch, sandbox);
            }
        }
        host_command::output(&mut cmd, Duration::from_secs(30)).map(|_| ())
    }
}

impl Native {
    /// Exercise both linked and independent, packed checkouts before admitting writers.
    fn probe_checkouts(&self, scratch: &Path, sandbox: &str) -> io::Result<()> {
        let attempt = tempfile::tempdir_in(scratch)?;
        let scratch = attempt.path();
        let repo = scratch.join("repository");
        let worktree = scratch.join("worktree");
        let clone = scratch.join("clone");
        fs::create_dir_all(&repo)?;
        git(
            &repo,
            &["init".as_ref(), "-q".as_ref(), "--template=".as_ref()],
        )?;
        git(
            &repo,
            &[
                "commit".as_ref(),
                "--allow-empty".as_ref(),
                "-qm".as_ref(),
                "initial".as_ref(),
            ],
        )?;
        git(&repo, &["repack".as_ref(), "-ad".as_ref()])?;
        git(
            &repo,
            &[
                "worktree".as_ref(),
                "add".as_ref(),
                "--detach".as_ref(),
                worktree.as_os_str(),
            ],
        )?;
        clone_writer_checkout(&repo, &clone)?;
        for checkout in [worktree, clone] {
            let mut cmd = Command::new(&self.codex);
            if let Some(path) = &self.tool_path {
                cmd.env("PATH", path);
            }
            let mut roots = if sandbox == WRITER_SANDBOX {
                writer_git_dirs(&checkout, self.tool_path.as_deref())?
            } else {
                Vec::new()
            };
            roots.dedup();
            configure_sandbox(&mut cmd, &checkout, sandbox, &roots)?;
            cmd.arg("--").arg(&self.executable).arg("--child-commit");
            host_command::output(&mut cmd, Duration::from_secs(30))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn round_two_probe_can_retry_after_the_sandbox_fails() {
    let scratch = tempfile::tempdir().unwrap();
    let runner = Native {
        codex: scratch.path().join("missing-executable"),
        executable: scratch.path().join("missing-child"),
        tool_path: None,
    };
    for _ in 0..2 {
        let error = runner
            .probe_checkouts(scratch.path(), "fixture")
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    }
}

/// Scratch directories left by an interrupted setup cannot block later probes.
#[cfg(test)]
#[test]
fn alpha_regression_readiness_recovers_from_partial_checkouts() {
    let scratch = tempfile::tempdir().unwrap();
    for name in ["worktree", "clone"] {
        std::fs::create_dir(scratch.path().join(name)).unwrap();
    }
    let runner = Native {
        codex: scratch.path().join("missing-executable"),
        executable: scratch.path().join("missing-child"),
        tool_path: None,
    };
    assert_eq!(
        runner
            .probe_checkouts(scratch.path(), WRITER_SANDBOX)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
}

pub const READ_BAN_OK: &[u8] = b"plangraph sandbox read denial verified\n";
const READ_BAN_CONTROL: &[u8] = b"public stand-in\n";

/// Own the stand-ins until the portable child finishes proving its sandbox rules.
pub struct ReadBanProbe {
    fixture: tempfile::TempDir,
    denied: tempfile::NamedTempFile,
}

impl ReadBanProbe {
    /// Create the control and private file under a directory the outer launch can access.
    pub fn new(root: &Path) -> io::Result<Self> {
        let fixture = tempfile::tempdir_in(root)?;
        let banned = fixture.path().join("private");
        fs::create_dir(&banned)?;
        let denied = tempfile::NamedTempFile::new_in(banned)?;
        fs::write(fixture.path().join("control"), READ_BAN_CONTROL)?;
        Ok(Self { fixture, denied })
    }

    /// Reuse the turn's resolved filesystem rules and add the fixture to that same table.
    pub fn args(&self, rules: &[String], executable: &Path) -> io::Result<Vec<OsString>> {
        let mut rules = rules.to_vec();
        let mut tables = rules
            .iter_mut()
            .filter(|arg| arg.starts_with("permissions.writer.filesystem={"));
        let table = tables
            .next()
            .ok_or_else(|| io::Error::other("writer filesystem profile is missing"))?;
        if tables.next().is_some() || !table.ends_with('}') {
            return Err(io::Error::other("writer filesystem profile is ambiguous"));
        }
        let banned = self.fixture.path().join("private");
        table.pop();
        let canonical = banned.canonicalize()?;
        for path in [banned, canonical]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
        {
            table.push_str(&format!(",{}=\"none\"", quote(&path)?));
        }
        table.push('}');
        let mut args = vec!["sandbox".into()];
        args.extend(rules.into_iter().map(OsString::from));
        args.extend([
            "-c".into(),
            "approval_policy=never".into(),
            "--".into(),
            executable.as_os_str().into(),
            "--child-start".into(),
            self.fixture.path().join("control").into(),
            self.denied.path().as_os_str().into(),
        ]);
        Ok(args)
    }
}

/// Use the installed readiness entry point to prove the control read and private refusal.
pub fn child_start(args: &[String], out: &mut dyn io::Write) -> io::Result<()> {
    let (control, denied) = match args {
        [] => return Ok(()),
        [control, denied] => (control, denied),
        _ => return Err(io::Error::other("invalid sandbox probe arguments")),
    };
    if fs::read(control)? != READ_BAN_CONTROL {
        return Err(io::Error::other("invalid sandbox read control"));
    }
    match fs::File::open(denied) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
            ) =>
        {
            out.write_all(READ_BAN_OK)
        }
        _ => Err(io::Error::other(
            "Codex did not refuse the credential read ban probe",
        )),
    }
}

/// Require the child proof, keeping the same environment and wrapper as the writer.
pub fn probe_read_ban(command: &mut Command) -> io::Result<()> {
    let output = host_command::capture_with_environment_until(
        command.stdin(Stdio::null()),
        Instant::now() + Duration::from_secs(30),
    )?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() && output.stdout == READ_BAN_OK {
        return Ok(());
    }
    let reason = if stderr.contains("did not refuse the credential read ban probe") {
        "Codex did not refuse the credential read ban probe"
    } else if stderr.contains("app-server socket directory") {
        "Codex app-server socket directory must be user-owned and mode 0700"
    } else {
        bwrap_start_failure(&stderr).unwrap_or("Codex could not run the credential read ban probe")
    };
    Err(io::Error::other(reason))
}

/// The same readiness child protocol works when the installed executable is on Windows.
#[cfg(test)]
#[test]
fn windows_read_ban_probe_uses_the_installed_readiness_executable() {
    let scratch = tempfile::tempdir().unwrap();
    let fixture = ReadBanProbe::new(scratch.path()).unwrap();
    let executable = Path::new(r"C:\Tools\pg-host-readiness.exe");
    let profile = vec![
        "-c".into(),
        "permissions.writer.filesystem={\":root\"=\"read\"}".into(),
    ];
    let args = fixture.args(&profile, executable).unwrap();
    let child = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(args[child + 1], executable.as_os_str());
    assert_eq!(args[child + 2], "--child-start");
    let files = args[child + 3..]
        .iter()
        .map(|arg| arg.to_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let mut proof = Vec::new();
    assert!(child_start(&files, &mut proof).is_err());
    assert!(proof.is_empty());
    drop(fixture.denied);
    child_start(&files, &mut proof).unwrap();
    assert_eq!(proof, READ_BAN_OK);
}
