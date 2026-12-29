//! Native Codex readiness probes and writer clone preparation.
use super::{
    bwrap_start_failure, codex_sandbox::ReadBans, writer_git_dirs, writer_sandbox_args, Probe,
    Runner, WRITER_SANDBOX,
};
use crate::{host_command, workspace_resolver::git_command};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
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
                    return probe_read_ban(&mut cmd, scratch);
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

/// Require the installed Codex to read a control and refuse a private stand-in file.
pub fn probe_read_ban(command: &mut Command, cwd: &Path) -> io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let banned = fixture.path().join("private");
    fs::create_dir(&banned)?;
    let denied = tempfile::NamedTempFile::new_in(&banned)?;
    let control = fixture.path().join("control");
    let marker = b"plangraph sandbox read control\n";
    fs::write(&control, marker)?;
    let mut bans = ReadBans::current()?;
    bans.add(&banned);
    let output = host_command::capture(
        command
            .current_dir(cwd)
            .env("LC_ALL", "C")
            .arg("sandbox")
            .args(bans.args(Some(&[]))?)
            .args(["--", "cat", "--"])
            .arg(control)
            .arg(denied.path()),
        Duration::from_secs(30),
    )?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(1)
        && output.stdout == marker
        && (stderr.contains("Permission denied") || stderr.contains("No such file or directory"))
    {
        return Ok(());
    }
    let reason = if output.stdout.starts_with(marker) {
        "Codex did not refuse the credential read ban probe"
    } else if stderr.contains("app-server socket directory") {
        "Codex app-server socket directory must be user-owned and mode 0700"
    } else {
        bwrap_start_failure(&stderr).unwrap_or("Codex could not run the credential read ban probe")
    };
    Err(io::Error::other(reason))
}
