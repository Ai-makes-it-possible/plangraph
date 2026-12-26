//! Read the routing log from a pinned and current origin/main commit.

use super::{live, Scope};
use pg_worker_core::host_command;
#[cfg(unix)]
use serde::Deserialize;
#[cfg(unix)]
use std::env;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const ORIGIN: &str = "refs/remotes/origin/main";
const MAIN: &str = "refs/heads/main";
const LOG: &str = "router/docs/decisions-log.md";
const DEADLINE: Duration = Duration::from_secs(5);

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    schema_version: u32,
    data_repo: Option<PathBuf>,
    remote_url: String,
    project: String,
}

pub(super) struct Authority {
    pub(super) repo: PathBuf,
    pub(super) remote: String,
    pub(super) project: String,
}

impl Authority {
    /// Read routing authority from an installation-owned file, never from the inspected command.
    #[cfg(unix)]
    pub(super) fn load() -> Option<Self> {
        let config: Config = trusted_toml(Path::new("/etc/plangraph/push-grant.toml"))?;
        let repo = config.data_repo.or_else(|| {
            env::var_os("PG_DATA_DIR")
                .or_else(|| env::var_os("PLANGRAPH_DATA_REPO"))
                .map(PathBuf::from)
        })?;
        if config.schema_version != 1
            || !repo.is_absolute()
            || config.remote_url.is_empty()
            || config.remote_url.starts_with('-')
            || config.project.is_empty()
        {
            return None;
        }
        Some(Self {
            repo,
            remote: config.remote_url,
            project: config.project,
        })
    }

    /// There is no trusted configuration provider for non-Unix hosts.
    #[cfg(not(unix))]
    pub(super) fn load() -> Option<Self> {
        None
    }

    /// Resolve one grant against the same immutable routing snapshot for either caller.
    pub(super) fn lookup(
        &self,
        owner: &str,
        scope: Scope<'_>,
        item: Option<&str>,
    ) -> Option<String> {
        let end = Instant::now() + DEADLINE;
        let log = self.log(end)?;
        let grant = live(&log, &self.project, owner, scope)?;
        if item.is_some_and(|expected| grant.item != expected) {
            return None;
        }
        git(&self.repo, &["check-ref-format", grant.reference], end)?;
        Some(grant.reference.to_owned())
    }

    /// Compare the installed origin with live main and read the committed decision blob.
    fn log(&self, end: Instant) -> Option<String> {
        let origin = git(
            &self.repo,
            &["config", "--local", "--get-all", "remote.origin.url"],
            end,
        )?;
        if origin.trim_end() != self.remote {
            return None;
        }
        let tip = git(&self.repo, &["rev-parse", "--verify", ORIGIN], end)?;
        let tip = tip.trim_end();
        if !matches!(tip.len(), 40 | 64) || !tip.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        // Outside the checkout, repository configuration cannot rewrite the pinned URL.
        let outside = Path::new(if cfg!(windows) { "C:\\" } else { "/" });
        let remote = git(
            outside,
            &[
                "ls-remote",
                "--exit-code",
                "--refs",
                "--",
                &self.remote,
                MAIN,
            ],
            end,
        )?;
        if remote.trim_end().split_once('\t') != Some((tip, MAIN)) {
            return None;
        }
        let blob = git(
            &self.repo,
            &["cat-file", "blob", &format!("{tip}:{LOG}")],
            end,
        )?;
        let readback = git(&self.repo, &["rev-parse", "--verify", ORIGIN], end)?;
        (readback.trim_end() == tip).then_some(blob)
    }
}

/// Accept bounded TOML from a root-owned regular file with a protected ancestor chain.
#[cfg(unix)]
pub(super) fn trusted_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    use std::{
        fs::{self, File},
        io::Read,
        os::unix::fs::MetadataExt,
    };

    const MAX_CONFIG: usize = 32 * 1024;
    for directory in path.ancestors().skip(1) {
        let metadata = fs::symlink_metadata(directory).ok()?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
            return None;
        }
    }
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take((MAX_CONFIG + 1) as u64)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > MAX_CONFIG {
        return None;
    }
    toml::from_str(&text).ok()
}

/// Read Git without inheriting repository overrides, URL rewrites or replacement objects.
fn git(cwd: &Path, args: &[&str], end: Instant) -> Option<String> {
    let mut command = Command::new("git");
    host_command::isolate_git(&mut command);
    command
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1");
    let remaining = end.checked_duration_since(Instant::now())?;
    let output = host_command::capture_with_environment(&mut command, remaining).ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}
