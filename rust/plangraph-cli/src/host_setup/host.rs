//! The seam between host setup and the machine, and the context every step works in.
use super::site::{self, Values};
use crate::{atomic, env, runner::steps};
use pg_worker_core::host_command;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

const LOG: &str = "var/log/plangraph/host-setup.log";

/// One bounded download; `pin` is the expected SHA-256 and size when they are known.
pub struct Download<'a> {
    pub url: &'a str,
    pub dest: &'a Path,
    pub pin: Option<(&'a str, Option<u64>)>,
    pub max_bytes: u64,
    pub deadline: Duration,
}

/// Every program, path and terminal line host setup touches. Tests pass a recording fake.
pub trait Host {
    /// Run an observation and return its output.
    fn capture(&mut self, program: &str, args: &[String]) -> io::Result<Output>;
    /// Run a command that talks to the owner's terminal; true when it succeeded.
    fn interactive(&mut self, program: &str, args: &[String]) -> io::Result<bool>;
    /// Make one change.
    fn apply(&mut self, step: &steps::Step) -> Result<(), String>;
    /// One line typed by the owner; `None` without a terminal.
    fn read_line(&mut self) -> Option<String>;
    /// The folder every absolute path is read and written under.
    fn root(&self) -> &Path;
    fn uid(&self) -> u32;
    /// The account that ran `sudo`, when one did.
    fn invoker(&self) -> Option<String>;
    fn download(&mut self, request: &Download) -> Result<(), String>;
}

/// The production host: fixed commands below `/`.
pub struct System;

impl Host for System {
    fn capture(&mut self, program: &str, args: &[String]) -> io::Result<Output> {
        let mut command = Command::new(program);
        command.args(args).env("LC_ALL", "C");
        host_command::capture(&mut command, Duration::from_secs(120))
    }
    fn interactive(&mut self, program: &str, args: &[String]) -> io::Result<bool> {
        Ok(Command::new(program).args(args).status()?.success())
    }
    fn apply(&mut self, step: &steps::Step) -> Result<(), String> {
        steps::execute(step)
    }
    fn read_line(&mut self) -> Option<String> {
        let mut line = String::new();
        if !io::stdin().is_terminal() || io::stdin().read_line(&mut line).ok()? == 0 {
            return None;
        }
        Some(line.trim_end_matches(['\r', '\n']).to_string())
    }
    fn root(&self) -> &Path {
        Path::new("/")
    }
    fn uid(&self) -> u32 {
        // SAFETY: geteuid is a read-only identity query.
        unsafe { libc::geteuid() }
    }
    fn invoker(&self) -> Option<String> {
        std::env::var("SUDO_USER").ok()
    }
    fn download(&mut self, _: &Download) -> Result<(), String> {
        // No step of this build downloads; an unbounded fetch must not stand in.
        Err("bounded download is not part of this build".into())
    }
}

/// The fleet user the steps act for.
#[derive(Clone, Debug)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub home: String,
}

/// What a step sees: the host, the resolved answers and this run's own arguments.
pub struct Ctx<'a> {
    pub host: &'a mut dyn Host,
    pub values: Values,
    pub(crate) wsl: bool,
    pub(crate) user: Option<User>,
    /// `--work-device` as this run gave it; the saved source is in `values`.
    pub(crate) given_device: Option<String>,
    pub(crate) image_gb: Option<u64>,
    pub(crate) out: &'a mut dyn Write,
    pub(crate) user_env: Option<Vec<String>>,
}

impl Ctx<'_> {
    pub(crate) fn path(&self, logical: &str) -> PathBuf {
        self.host.root().join(logical.trim_start_matches('/'))
    }

    pub(crate) fn user(&self) -> Result<User, String> {
        self.user.clone().ok_or_else(|| "user not found".into())
    }

    /// Run an observation; `Err` means it could not run at all.
    pub(crate) fn capture(&mut self, argv: &[&str]) -> Result<Output, String> {
        let args: Vec<String> = argv[1..].iter().map(|a| a.to_string()).collect();
        self.host
            .capture(argv[0], &args)
            .map_err(|error| format!("{} did not run: {error}", argv[0]))
    }

    /// The trimmed output of a successful observation; `None` when it answered with a failure.
    pub(crate) fn answer(&mut self, argv: &[&str]) -> Result<Option<String>, String> {
        let output = self.capture(argv)?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    pub(crate) fn change(&mut self, argv: &[&str], env: &[(&str, &str)]) -> Result<(), String> {
        self.host.apply(&steps::Step::Cmd {
            program: argv[0].into(),
            args: argv[1..].iter().map(|a| a.to_string()).collect(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            cwd: None,
        })
    }

    /// The command line that runs `argv` as the fleet user with that user's environment.
    pub(crate) fn as_user(&mut self, argv: &[&str]) -> Result<Vec<String>, String> {
        let user = self.user()?;
        let mut line: Vec<String> = if self.host.uid() == 0 {
            ["runuser", "-u", &user.name, "--"]
                .map(String::from)
                .to_vec()
        } else if self.host.uid() == user.uid {
            Vec::new()
        } else {
            return Err("acting for another user needs root".into());
        };
        if self.user_env.is_none() {
            let file = format!("{}/.config/plangraph/plangraph.env", user.home);
            let mut read = line.clone();
            read.extend(["cat", "--", &file].map(String::from));
            let read: Vec<&str> = read.iter().map(String::as_str).collect();
            let text = self.answer(&read)?.unwrap_or_default();
            // The empty path reads nothing; `load` adds its defaults to the file's values.
            let mut values = env::load(Path::new(""), env::parse(&text)?)?;
            let path = values
                .remove("PATH")
                .unwrap_or_else(|| "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin".into());
            let home = &user.home;
            values.insert(
                "PATH".into(),
                format!("{home}/.local/bin:{home}/.cargo/bin:{home}/.opencode/bin:{path}"),
            );
            values.insert("HOME".into(), home.clone());
            values
                .entry("XDG_RUNTIME_DIR".into())
                .or_insert_with(|| format!("/run/user/{}", user.uid));
            self.user_env = Some(values.iter().map(|(k, v)| format!("{k}={v}")).collect());
        }
        line.push("env".into());
        line.extend(self.user_env.iter().flatten().cloned());
        line.extend(argv.iter().map(|a| a.to_string()));
        Ok(line)
    }

    pub(crate) fn user_capture(&mut self, argv: &[&str]) -> Result<Output, String> {
        let line = self.as_user(argv)?;
        self.capture(&line.iter().map(String::as_str).collect::<Vec<_>>())
    }

    pub(crate) fn user_change(&mut self, argv: &[&str]) -> Result<(), String> {
        let line = self.as_user(argv)?;
        self.change(&line.iter().map(String::as_str).collect::<Vec<_>>(), &[])
    }

    /// Replace a root-owned file atomically with a fixed mode.
    pub(crate) fn publish(&self, logical: &str, text: &str, mode: u32) -> Result<(), String> {
        publish(&self.path(logical), text, mode)
    }

    /// Write the answers, so that an interrupted run keeps what it learned.
    pub(crate) fn save(&self) -> Result<(), String> {
        site::save(self.host.root(), &self.values)
    }
}

pub(crate) fn publish(path: &Path, text: &str, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let write = || -> io::Result<()> {
        if let Some(parent) = path.parent() {
            make_dir(parent)?;
        }
        atomic::regular(path)?;
        atomic::stage_replacement(path, |file| {
            file.write_all(text.as_bytes())?;
            file.set_permissions(std::fs::Permissions::from_mode(mode))
        })
    };
    write().map_err(|error| format!("write {}: {error}", path.display()))
}

/// Create missing folders as 0755, whatever the caller's umask says.
pub(crate) fn make_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        make_dir(parent)?;
    }
    std::fs::create_dir(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// The fleet user's name, and its account when the computer has it.
pub(crate) fn target(ctx: &mut Ctx) -> Result<(String, Option<User>), String> {
    let name = match ctx.values.user.clone() {
        Some(name) => name,
        None if ctx.host.uid() != 0 => ctx
            .answer(&["id", "-un"])?
            .ok_or("the current user is unknown")?,
        None => return Err("--user is required for root".into()),
    };
    if name == "root" {
        return Err("the fleet user cannot be root".into());
    }
    let entry = ctx.answer(&["getent", "passwd", &name]).unwrap_or(None);
    let user = entry.and_then(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        Some(User {
            name: name.clone(),
            uid: fields.get(2)?.parse().ok()?,
            home: fields.get(5)?.to_string(),
        })
    });
    Ok((name, user))
}

/// A host set up by hand names its work root; a second work disk must not appear beside it.
pub(crate) fn refuse_hand_built(ctx: &mut Ctx) -> Result<(), String> {
    let env = format!("{}/.config/plangraph/plangraph.env", ctx.user()?.home);
    match ctx.user_capture(&["test", "-e", &env])?.status.code() {
        Some(1) => Ok(()),
        Some(0) => Err("this host was set up by hand: give --work-root".into()),
        _ => Err("cannot tell whether this host was set up by hand".into()),
    }
}

/// On bare Ubuntu another account in the `sudo` group makes the computer shared.
pub(crate) fn others_administer(ctx: &mut Ctx) -> Result<bool, String> {
    let group = ctx
        .answer(&["getent", "group", "sudo"])?
        .ok_or("cannot read the sudo group")?;
    let own = ctx.host.invoker().unwrap_or_else(|| "root".into());
    let members = group.rsplit(':').next().unwrap_or("");
    Ok(members
        .split(',')
        .any(|m| !m.is_empty() && m != own && m != "root"))
}

/// One line for each step `apply` evaluates.
pub(crate) fn log(ctx: &mut Ctx, step: &str, word: &str, detail: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let path = if ctx.host.uid() == 0 {
        ctx.path(LOG)
    } else {
        ctx.path(&format!(
            "{}/.local/state/plangraph/host-setup.log",
            ctx.user()?.home
        ))
    };
    let time = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    let detail = detail.replace(char::is_control, " ");
    let text = format!("{time} {step} {word} {detail}\n");
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            make_dir(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        file.write_all(text.as_bytes())
    };
    write().map_err(|e| format!("write the log: {e}"))
}
