//! Linux repository registration and the root-installed Actions listener service.
use super::{
    config::{Config, Registration},
    queue, require_root,
};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[path = "repository_lifecycle.rs"]
mod lifecycle;

#[cfg(test)]
#[path = "repository_tests.rs"]
mod tests;

/// Consume the one-use file before validating configuration or contacting GitHub.
pub(super) fn run(home: &Path, remove: bool, args: &[String]) -> Result<i32, String> {
    let [flag, path, rest @ ..] = args else {
        return Err("expected --token-file FILE [--config FILE]".into());
    };
    if flag != "--token-file" {
        return Err("expected --token-file FILE as the first option".into());
    }
    let token = take_token(Path::new(path))?;
    let config = match rest {
        [] => home.join(".config/plangraph/ci-runners.toml"),
        [flag, file] if flag == "--config" => file.into(),
        _ => return Err("expected --token-file FILE [--config FILE]".into()),
    };
    let cfg = Config::load(&config)?;
    let runner = cfg
        .repository_runner
        .as_ref()
        .ok_or("missing [repository_runner]")?;
    require_root()?;
    let host = Host::new(&cfg, runner)?;
    let _lock = crate::atomic::lock(&host.unit).map_err(|e| format!("runner service lock: {e}"))?;
    let verb = if remove { "unregister" } else { "register" };
    let started = chrono::Utc::now();
    let result = host.apply(remove, &token, systemctl);
    println!(
        "{}",
        serde_json::json!({
            "item": queue::ITEM, "operation": verb, "repository": runner.repository,
            "label": runner.label, "started_at": started, "finished_at": chrono::Utc::now(),
            "success": result.is_ok(), "error": result.as_ref().err(),
        })
    );
    result.map(|()| 0)
}

/// Open without following links or blocking on special files, then unlink before use.
fn take_token(path: &Path) -> Result<String, String> {
    let opened = open_regular(path).and_then(|file| {
        let m = file.metadata().map_err(|_| "cannot inspect token file")?;
        if m.mode() & 0o7777 != 0o600 || m.nlink() != 1 {
            return Err("token file must be a regular file with mode 0600 and one link".into());
        }
        Ok(file)
    });
    if let Err(e) = fs::remove_file(path) {
        if e.kind() != ErrorKind::NotFound {
            return Err("could not remove token file".into());
        }
    }
    let mut token = String::new();
    opened?
        .take(1025)
        .read_to_string(&mut token)
        .map_err(|_| "cannot read token file")?;
    let value = token.trim();
    if token.len() > 1024
        || value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("token file does not contain one registration or removal token".into());
    }
    Ok(value.into())
}

/// Read an untrusted path only through a regular, non-symlink file descriptor.
fn open_regular(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("expected a regular file".into());
    }
    Ok(file)
}

struct Host<'a> {
    cfg: &'a Config,
    runner: &'a Registration,
    user: String,
    home: PathBuf,
    root: PathBuf,
    unit: PathBuf,
    unit_text: String,
    url: String,
}

impl<'a> Host<'a> {
    /// Locate the service by its configured per-runner label and local account.
    fn new(cfg: &'a Config, runner: &'a Registration) -> Result<Self, String> {
        let user = format!("{}{}", cfg.user_prefix, runner.user_index);
        let home = cfg.home(&user);
        let root = home.join("repository-runner");
        let unit = Path::new("/etc/systemd/system")
            .join(format!("plangraph-runner-{}.service", runner.label));
        let unit_text = unit_contents(&user, &root, &home)?;
        Ok(Self {
            cfg,
            runner,
            user,
            home,
            root,
            unit,
            unit_text,
            url: format!("https://github.com/{}", runner.repository),
        })
    }

    /// Check the account and process isolation before giving the runner a credential.
    fn ensure_prepared(&self) -> Result<(), String> {
        let uid = Command::new("/usr/bin/id")
            .args(["-u", &self.user])
            .output()
            .map_err(|_| "cannot identify the prepared runner account")?;
        let uid = std::str::from_utf8(&uid.stdout)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        if !uid.is_some_and(|n| n > 0)
            || super::observe::passwd_home(&self.user).as_deref() != Some(&self.home)
        {
            return Err(
                "runner account must be prepared, non-root, and have the configured home".into(),
            );
        }
        if !super::observe::hidepid_active(&fs::read_to_string("/proc/mounts").unwrap_or_default())
        {
            return Err("runner registration requires the prepared hidepid=2 /proc mount".into());
        }
        Ok(())
    }

    /// A failed service setup can resume only with the existing persistent identity.
    fn registered(&self) -> Result<bool, String> {
        let path = self.root.join(".runner");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("cannot inspect runner registration: {e}")),
            Ok(_) => {}
        }
        let mut body = String::new();
        open_regular(&path)?
            .take(16384)
            .read_to_string(&mut body)
            .map_err(|_| "cannot read runner registration")?;
        let json = body.strip_prefix('\u{feff}').unwrap_or(&body);
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|_| "invalid runner registration")?;
        if !value["agentId"].as_u64().is_some_and(|id| id > 0)
            || value["agentName"] != self.runner.label
            || !value["gitHubUrl"]
                .as_str()
                .is_some_and(|url| url.eq_ignore_ascii_case(&self.url))
            || value["workFolder"] != "_work"
            || !matches!(
                value["ephemeral"],
                serde_json::Value::Null | serde_json::Value::Bool(false)
            )
        {
            return Err(
                "existing registration does not match the configured persistent repository runner"
                    .into(),
            );
        }
        Ok(true)
    }

    /// A registered runner needs both executable launcher files before it can start or unregister.
    fn launcher_needs_repair(&self) -> bool {
        ["config.sh", "runsvc.sh"].into_iter().any(|name| {
            !fs::symlink_metadata(self.root.join(name))
                .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o100 != 0)
        })
    }

    /// Restore the pinned distribution, preserving registration and work state on repair.
    fn prepare(&self, fresh: bool) -> Result<(), String> {
        let archive = verified_archive(
            &super::plan::cache_file(super::plan::DL_RUNNER),
            &self.cfg.actions_runner.sha256,
        )?;
        if fresh {
            checked(
                self.as_user("/usr/bin/rm")
                    .args(["-rf", "--"])
                    .arg(&self.root),
                "clear unregistered runner directory",
            )?;
            checked(
                self.as_user("/usr/bin/mkdir")
                    .args(["-m", "0700", "--"])
                    .arg(&self.root),
                "create runner directory",
            )?;
        } else {
            checked(
                self.as_user("/usr/bin/rm")
                    .current_dir(&self.root)
                    .args(["-f", "--", "runsvc.sh"]),
                "clear incomplete runner launcher",
            )?;
        }
        let mut tar = self.as_user("/usr/bin/tar");
        tar.current_dir(&self.root);
        unpack(&mut tar, archive)?;
        checked(
            self.as_user("/usr/bin/install")
                .current_dir(&self.root)
                .args(["-m", "0700", "--", "bin/runsvc.sh", "runsvc.sh"]),
            "prepare runner service launcher",
        )
    }

    /// GitHub's input environment avoids exposing the registration credential in argv.
    fn configure(&self, args: &[&str], token: &str) -> Result<(), String> {
        let mut cmd = self.as_user("./config.sh");
        cmd.current_dir(&self.root)
            .args(args)
            .env("ACTIONS_RUNNER_INPUT_TOKEN", token);
        checked(&mut cmd, "GitHub runner configuration")
    }

    /// Drop to the prepared account for every operation inside the runner home.
    fn as_user(&self, program: &str) -> Command {
        let mut cmd = Command::new("/usr/sbin/runuser");
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .args(["-u", &self.user, "--", program])
            .current_dir(&self.home);
        cmd
    }
}

/// Restrict interpolated paths to literal systemd path characters.
fn unit_contents(user: &str, root: &Path, home: &Path) -> Result<String, String> {
    for path in [root, home] {
        if !path.to_str().is_some_and(|v| {
            v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
        }) {
            return Err("runner service paths must use ASCII letters, digits, slash, dot, underscore or hyphen".into());
        }
    }
    let root = root.display();
    let home = home.display();
    Ok(format!(
        "[Unit]\nDescription=Plangraph repository Actions runner\nWants=network-online.target\nAfter=network-online.target\n\n\
         [Service]\nUser={user}\nWorkingDirectory={root}\nExecStart={root}/runsvc.sh\n\
         Environment=RUNNER_TOOL_CACHE={home}/hostedtoolcache AGENT_TOOLSDIRECTORY={home}/hostedtoolcache\n\
         NoNewPrivileges=true\nUMask=0077\nKillMode=mixed\nTimeoutStopSec=5min\nRestart=on-failure\n\n\
         [Install]\nWantedBy=multi-user.target\n"
    ))
}

/// Confirm the existing host cache matches the same pin checked by runner install.
fn verified_archive(path: &Path, pin: &str) -> Result<File, String> {
    let mut archive = open_regular(path)?;
    let digest = super::download::sha256_reader(&mut archive)
        .map_err(|e| format!("verify runner tarball: {e}"))?;
    if digest != pin {
        return Err("runner tarball does not match the configured SHA-256".into());
    }
    archive
        .rewind()
        .map_err(|e| format!("rewind runner tarball: {e}"))?;
    Ok(archive)
}

/// Feed the verified archive through an already unprivileged extractor.
fn unpack(cmd: &mut Command, archive: File) -> Result<(), String> {
    cmd.args(["-xzf", "-"])
        .stdin(archive)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    status(cmd, "unpack runner tarball")
}

/// Run a root systemd operation using the installed tool.
fn systemctl(args: &[&str]) -> Result<(), String> {
    checked(
        Command::new("/usr/bin/systemctl").args(args),
        &format!("systemctl {}", args[0]),
    )
}

/// Suppress runner output and keep the command and its environment out of diagnostics.
fn checked(cmd: &mut Command, label: &str) -> Result<(), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    status(cmd, label)
}

/// Report status without serializing the command, token, or subprocess output.
fn status(cmd: &mut Command, label: &str) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{label}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label}: {status}"))
    }
}
