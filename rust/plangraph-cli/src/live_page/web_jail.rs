//! The bubblewrap jail in which npm installs, builds and checks the interface.

use pg_worker_core::{host_command, host_readiness};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Why there is no build.
pub(super) enum Failure {
    /// The build of this source failed; it is tried again only later.
    Build(String),
    /// The jail cannot be made on this host. It is not recorded as a failed build, so every
    /// publication tries again and a repaired host builds on the next one.
    Host(String),
}

/// The npm on PATH, and the node installation that holds it unless it is a system package.
pub(super) struct Tool {
    pub program: PathBuf,
    install: Option<PathBuf>,
}

/// The first program of this name on PATH, with its links resolved.
fn on_path(path: &OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|program| {
            fs::metadata(program)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .and_then(|program| fs::canonicalize(program).ok())
}

/// Find npm and what the jail needs of its installation. An installation that holds one of
/// the `private` folders is never bound, and `node` must come from it or from the system.
pub(super) fn find(path: &OsStr, private: &[&Path]) -> Result<Tool, Failure> {
    let program = on_path(path, "npm")
        .ok_or_else(|| Failure::Build("npm is not installed or not on PATH".into()))?;
    let install = if program.starts_with("/usr") {
        None
    } else {
        Some(installation(&program, private)?)
    };
    let outside = on_path(path, "node").is_some_and(|node| {
        !node.starts_with("/usr")
            && !install
                .as_ref()
                .is_some_and(|install| node.starts_with(install))
    });
    if outside {
        return Err(Failure::Host(
            "node on PATH lies outside the node installation of npm and outside /usr".into(),
        ));
    }
    Ok(Tool { program, install })
}

/// The node installation that holds `program`, when the jail may bind it.
fn installation(program: &Path, private: &[&Path]) -> Result<PathBuf, Failure> {
    let install = program.ancestors().nth(5).filter(|prefix| {
        program
            .strip_prefix(prefix)
            .is_ok_and(|rest| rest.starts_with("lib/node_modules/npm/bin"))
    });
    let Some(install) = install else {
        return Err(Failure::Host(
            "npm on PATH is neither a system package nor part of a node installation".into(),
        ));
    };
    let exposed = private
        .iter()
        .any(|folder| fs::canonicalize(folder).is_ok_and(|folder| folder.starts_with(install)));
    if exposed {
        return Err(Failure::Host(
            "the node installation holds the home or state folder, so it is not bound".into(),
        ));
    }
    Ok(install.to_path_buf())
}

/// What a step gets beyond the build's own folders; a build gets nothing.
#[derive(Default)]
pub(super) struct Extra {
    /// Read-only where it is there.
    pub readable: Vec<PathBuf>,
    pub writable: Vec<PathBuf>,
    pub env: Vec<(&'static str, OsString)>,
}

/// One build's jail: the only folders npm can write, and what it gets from the service.
pub(super) struct Jail<'a> {
    pub bwrap: &'a Path,
    pub tool: &'a Tool,
    pub work: PathBuf,
    pub home: PathBuf,
    pub packages: PathBuf,
    pub path: &'a OsStr,
    pub sha: &'a str,
    pub extra: Extra,
}

/// The start of every jail: nothing of the host is there but the system, read-only, and what
/// the caller binds. A writable folder may lie inside a readable one, so it is bound later.
fn argv(
    network: bool,
    install: Option<&Path>,
    readable: &[PathBuf],
    writable: &[&Path],
) -> Vec<OsString> {
    let mut argv = Vec::new();
    let mut add = |words: &[&dyn AsRef<OsStr>]| {
        argv.extend(words.iter().map(|word| word.as_ref().to_owned()));
    };
    add(&[&"--unshare-user", &"--unshare-pid", &"--unshare-ipc"]);
    add(&[&"--die-with-parent", &"--new-session", &"--clearenv"]);
    if !network {
        add(&[&"--unshare-net"]);
    }
    for path in ["/usr", "/bin", "/lib"] {
        add(&[&"--ro-bind", &path, &path]);
    }
    for path in [
        "/lib64",
        "/etc/hosts",
        "/etc/nsswitch.conf",
        "/etc/ssl",
        "/etc/ca-certificates",
        "/etc/passwd",
    ] {
        add(&[&"--ro-bind-try", &path, &path]);
    }
    // Often a link into /run, so the file it names is bound under the usual name.
    if let Ok(resolver) = fs::canonicalize("/etc/resolv.conf") {
        add(&[&"--ro-bind", &resolver, &"/etc/resolv.conf"]);
    }
    add(&[&"--proc", &"/proc", &"--dev", &"/dev"]);
    // Before the binds: a bound folder may lie below one of these.
    for path in ["/tmp", "/home", "/root", "/run"] {
        add(&[&"--tmpfs", &path]);
    }
    if let Some(install) = install {
        add(&[&"--ro-bind", &install, &install]);
    }
    for path in readable {
        add(&[&"--ro-bind-try", path, path]);
    }
    for folder in writable {
        add(&[&"--bind", folder, folder]);
    }
    argv
}

/// bwrap with these arguments; it gets no environment itself.
fn bare(bwrap: &Path, argv: Vec<OsString>) -> Command {
    let mut command = Command::new(bwrap);
    command.args(argv).env_clear().stdin(Stdio::null());
    command
}

/// The command that gives the owner his rights on `folder` back. Only that folder is there to
/// write, so that a link put into it leads nowhere.
pub(super) fn give_back(bwrap: &Path, folder: &Path) -> Command {
    let mut argv = argv(false, None, &[], &[folder]);
    argv.extend(["--chdir", "/", "--", "/bin/chmod", "-R", "u+rwX"].map(OsString::from));
    argv.push(folder.into());
    bare(bwrap, argv)
}

/// Run a command of the jail; when it does not end well, say in short why.
pub(super) fn outcome(command: &mut Command, what: &str, limit: Duration) -> Result<(), String> {
    match host_command::capture_task(command, limit) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(host_readiness::bwrap_start_failure(&stderr)
                .or_else(|| stderr.lines().map(str::trim).find(|line| !line.is_empty()))
                .map_or_else(
                    || format!("{what} ended with {} in the jail", output.status),
                    str::to_owned,
                ))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(format!(
            "{} is not installed",
            Path::new(command.get_program()).display()
        )),
        Err(error) => Err(format!("bwrap could not run ({})", error.kind())),
    }
}

impl Jail<'_> {
    /// The command of one npm step: the build's folders are writable and npm starts in the
    /// sources.
    pub(super) fn command(&self, network: bool, program: &Path, args: &[&str]) -> Command {
        let mut folders = vec![&*self.work, &*self.home, &*self.packages];
        folders.extend(self.extra.writable.iter().map(PathBuf::as_path));
        let readable = &self.extra.readable;
        self.start(network, (readable, &folders), &self.work, program, args)
    }

    /// Run `program` in `folder` of the jail with what npm gets from the service.
    fn start(
        &self,
        network: bool,
        (readable, writable): (&[PathBuf], &[&Path]),
        folder: &Path,
        program: &Path,
        args: &[&str],
    ) -> Command {
        let install = self.tool.install.as_deref();
        let mut argv = argv(network, install, readable, writable);
        let mut add = |words: &[&dyn AsRef<OsStr>]| {
            argv.extend(words.iter().map(|word| word.as_ref().to_owned()));
        };
        let mut path = OsString::new();
        if let Some(install) = install {
            path.push(install.join("bin"));
            path.push(":");
        }
        path.push(self.path);
        // Files that are not there: no user or machine setting reaches the build. npm
        // refuses one path for both.
        let user = self.home.join("no-user-npmrc");
        let global = self.home.join("no-global-npmrc");
        let env: [(&str, &OsStr); 6] = [
            ("PATH", &path),
            ("HOME", self.home.as_os_str()),
            ("npm_config_cache", self.packages.as_os_str()),
            ("npm_config_userconfig", user.as_os_str()),
            ("npm_config_globalconfig", global.as_os_str()),
            // Not a secret: the archive has no Git data to take the build stamp from.
            ("PLANGRAPH_BUILD_SHA", OsStr::new(self.sha)),
        ];
        for (name, value) in env {
            add(&[&"--setenv", &name, &value]);
        }
        for (name, value) in &self.extra.env {
            add(&[&"--setenv", name, value]);
        }
        add(&[&"--chdir", &folder, &"--", &program]);
        for arg in args {
            add(&[arg]);
        }
        bare(self.bwrap, argv)
    }

    /// Start `node --version` in the jail, so that a fault of the jail or of its node is never
    /// taken for a fault of the source. It binds and enters nothing a build can change.
    pub(super) fn probe(&self, limit: Duration) -> Result<(), Failure> {
        let root = Path::new("/");
        let node = Path::new("node");
        let mut command = self.start(false, (&[], &[]), root, node, &["--version"]);
        outcome(&mut command, "node --version", limit)
            .map_err(|reason| Failure::Host(host_readiness::sandbox_unavailable(&reason)))
    }
}
