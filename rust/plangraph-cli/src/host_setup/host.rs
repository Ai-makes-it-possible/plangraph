//! The seam between host setup and the machine, and the context every step works in.
use super::site::{self, Values};
use crate::{atomic, env, runner::steps};
use pg_worker_core::cargo_build_target::{BuildMountProbe, MountProbe};
use pg_worker_core::host_command;
use std::fs::Metadata;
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
    /// The mount points the release build target judges.
    fn mount_points(&self) -> io::Result<Vec<PathBuf>>;
    /// Device and inode of a path, without following a link.
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)>;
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
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        BuildMountProbe.mount_points()
    }
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        BuildMountProbe.identity(path)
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
    pub gid: u32,
    pub home: String,
}

/// What a step sees: the host, the resolved answers and this run's own arguments.
pub struct Ctx<'a> {
    pub host: &'a mut dyn Host,
    pub values: Values,
    pub(crate) wsl: bool,
    pub(crate) user: Option<User>,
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
        let output = self
            .host
            .capture(argv[0], &args)
            .map_err(|error| format!("{} did not run: {error}", argv[0]))?;
        // A killed probe has no answer; no failure code may be read into it.
        if output.status.code().is_none() {
            return Err(format!("{} was stopped before it answered", argv[0]));
        }
        Ok(output)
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
            let text = match look(&self.path(&file), &file)? {
                None => String::new(),
                Some(_) => {
                    let mut read = line.clone();
                    read.extend(["cat", "--", &file].map(String::from));
                    let read: Vec<&str> = read.iter().map(String::as_str).collect();
                    self.answer(&read)?
                        .ok_or_else(|| format!("{file} cannot be read"))?
                }
            };
            self.user_env = Some(command_env(&user, &text)?);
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

    /// Replace a root-owned file that every user may read.
    pub(crate) fn publish(&self, logical: &str, text: &str) -> Result<(), String> {
        publish(&self.path(logical), text)
    }

    /// Record what a change replaces, before the change is made.
    pub(crate) fn undo(&mut self, step: &str, previous: &str) -> Result<(), String> {
        log(self, step, "undo", previous)
    }

    /// Write the answers, so that an interrupted run keeps what it learned.
    pub(crate) fn save(&self) -> Result<(), String> {
        site::save(self.host.root(), &self.values)
    }
}

/// What a user-scope command inherits: these names and no other.
fn command_env(user: &User, file: &str) -> Result<Vec<String>, String> {
    // The empty path reads nothing; `load` adds its defaults to the file's values.
    let mut values = env::load(Path::new(""), env::parse(file)?)?;
    let url = values.remove("PG_URL").unwrap_or_default();
    if !site::http_address(&url) {
        return Err(
            "PG_URL in the environment file must be a plain http address: no sign-in data, \
             query or fragment"
                .into(),
        );
    }
    let home = &user.home;
    let system = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/bin".into();
    let path = values.remove("PATH").unwrap_or(system);
    let runtime = values
        .remove("XDG_RUNTIME_DIR")
        .unwrap_or_else(|| format!("/run/user/{}", user.uid));
    Ok(vec![
        format!("HOME={home}"),
        format!("PATH={home}/.local/bin:{home}/.cargo/bin:{home}/.opencode/bin:{path}"),
        format!("PG_URL={url}"),
        format!("XDG_RUNTIME_DIR={runtime}"),
    ])
}

/// Whether something is at `path`. Only "not found" means no; any other failure refuses.
pub(crate) fn look(path: &Path, shown: &str) -> Result<Option<Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{shown}: {}", e.kind())),
    }
}

pub(crate) fn publish(path: &Path, text: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let write = || -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        atomic::regular(path)?;
        atomic::stage_replacement(path, |file| {
            file.write_all(text.as_bytes())?;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
        })
    };
    write().map_err(|error| format!("write {}: {error}", path.display()))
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
    let found = ctx.capture(&["getent", "passwd", &name])?;
    let entry = match found.status.code() {
        Some(0) => String::from_utf8_lossy(&found.stdout).trim().to_string(),
        Some(2) => return Ok((name, None)),
        _ => return Err(format!("the account {name} cannot be looked up")),
    };
    let fields: Vec<&str> = entry.split(':').collect();
    let user = (|| {
        Some(User {
            name: name.clone(),
            uid: fields.get(2)?.parse().ok()?,
            gid: fields.get(3)?.parse().ok()?,
            home: fields.get(5)?.to_string(),
        })
    })();
    Ok((name, user))
}

/// A host set up by hand names its work root; a second work disk must not appear beside it.
pub(crate) fn refuse_hand_built(ctx: &mut Ctx) -> Result<(), String> {
    let env = format!("{}/.config/plangraph/plangraph.env", ctx.user()?.home);
    match look(&ctx.path(&env), &env)? {
        None => Ok(()),
        Some(_) => Err("this host was set up by hand: give --work-root".into()),
    }
}

/// On bare Ubuntu another administrator, by the `sudo` group as member or as primary group,
/// makes the computer shared.
pub(crate) fn others_administer(ctx: &mut Ctx) -> Result<bool, String> {
    let group = ctx
        .answer(&["getent", "group", "sudo"])?
        .ok_or("cannot read the sudo group")?;
    let accounts = ctx
        .answer(&["getent", "passwd"])?
        .ok_or("cannot read the accounts")?;
    let mut fields = group.split(':').skip(2);
    let (gid, members) = (fields.next(), fields.next().unwrap_or(""));
    let gid = gid.ok_or("the sudo group has no id")?;
    let primary = accounts.lines().filter_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        (fields.get(3) == Some(&gid)).then(|| fields[0])
    });
    let own = ctx.host.invoker().unwrap_or_else(|| "root".into());
    Ok(members
        .split(',')
        .chain(primary)
        .any(|name| !name.is_empty() && name != own && name != "root"))
}

/// One line for each step `apply` evaluates.
pub(crate) fn log(ctx: &mut Ctx, step: &str, word: &str, detail: &str) -> Result<(), String> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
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
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(text.as_bytes())
    };
    write().map_err(|e| format!("write the log: {e}"))
}
