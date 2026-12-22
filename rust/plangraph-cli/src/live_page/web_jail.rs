//! The bubblewrap jail in which npm installs and builds the interface.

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

/// Find npm and what the jail needs of its installation. An installation that holds one of
/// the `private` folders is never bound.
pub(super) fn find(path: &OsStr, private: &[&Path]) -> Result<Tool, Failure> {
    let program = std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("npm"))
        .find(|npm| {
            fs::metadata(npm)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .and_then(|npm| fs::canonicalize(npm).ok())
        .ok_or_else(|| Failure::Build("npm is not installed or not on PATH".into()))?;
    if program.starts_with("/usr") {
        return Ok(Tool {
            program,
            install: None,
        });
    }
    let install = program.ancestors().nth(5).filter(|prefix| {
        program
            .strip_prefix(prefix)
            .is_ok_and(|rest| rest.starts_with("lib/node_modules/npm/bin"))
    });
    let Some(install) = install.map(Path::to_path_buf) else {
        return Err(Failure::Host(
            "npm on PATH is neither a system package nor part of a node installation".into(),
        ));
    };
    let exposed = private
        .iter()
        .any(|folder| fs::canonicalize(folder).is_ok_and(|folder| folder.starts_with(&install)));
    if exposed {
        return Err(Failure::Host(
            "the node installation holds the home or state folder, so it is not bound".into(),
        ));
    }
    Ok(Tool {
        program,
        install: Some(install),
    })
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
}

impl Jail<'_> {
    /// The arguments of bwrap that run `program` in the jail. Nothing of the host is there
    /// but what is bound here.
    fn argv(&self, network: bool, program: &Path, args: &[&str]) -> Vec<OsString> {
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
        let mut path = OsString::new();
        if let Some(install) = &self.tool.install {
            add(&[&"--ro-bind", install, install]);
            path.push(install.join("bin"));
            path.push(":");
        }
        path.push(self.path);
        for folder in [&self.work, &self.home, &self.packages] {
            add(&[&"--bind", folder, folder]);
        }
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
        add(&[&"--chdir", &self.work, &"--", &program]);
        for arg in args {
            add(&[arg]);
        }
        argv
    }

    /// The command that runs `program` in the jail; bwrap itself gets no environment.
    pub(super) fn command(&self, network: bool, program: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(self.bwrap);
        command
            .args(self.argv(network, program, args))
            .env_clear()
            .stdin(Stdio::null());
        command
    }

    /// Start the jail around a program that does nothing, so that a fault of the jail is
    /// never taken for a fault of the source.
    pub(super) fn probe(&self, limit: Duration) -> Result<(), Failure> {
        let mut command = self.command(false, Path::new("/usr/bin/true"), &[]);
        let reason = match host_command::capture_task(&mut command, limit) {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                host_readiness::bwrap_start_failure(&stderr)
                    .or_else(|| stderr.lines().map(str::trim).find(|line| !line.is_empty()))
                    .map_or_else(
                        || format!("bwrap ended with {}", output.status),
                        str::to_owned,
                    )
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                format!("{} is not installed", self.bwrap.display())
            }
            Err(error) => format!("bwrap could not run ({})", error.kind()),
        };
        Err(Failure::Host(host_readiness::sandbox_unavailable(&reason)))
    }
}
