//! The computers of the host registry, and one bounded read-only question to another one of
//! them. A computer that does not answer leaves its evidence unknown, never dead.

use super::{evidence, Places};
use pg_worker_core::{
    host_command,
    hosts::{HostEntry, HostRegistry},
};
use std::{
    cell::RefCell,
    collections::HashSet,
    io::{Seek, Write},
    process::Stdio,
    time::{Duration, Instant},
};

/// The longest wait for one question to another computer.
const ASK: Duration = Duration::from_secs(15);

pub(super) struct Hosts {
    registry: Option<HostRegistry>,
    hostname: String,
    silent: RefCell<HashSet<String>>,
}

/// This computer's own name, lower case; empty when it cannot be read.
fn hostname() -> String {
    std::env::var("PLANGRAPH_HOST_NAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

/// The names a registry entry answers to.
fn names(host: &HostEntry) -> impl Iterator<Item = &String> {
    std::iter::once(&host.id).chain(&host.aliases)
}

impl Hosts {
    pub fn load(places: &Places) -> Self {
        Self {
            registry: HostRegistry::load(&places.config.join("hosts.json")).ok(),
            hostname: hostname(),
            silent: RefCell::default(),
        }
    }

    /// Whether `name` is this computer.
    pub fn is_local(&self, name: &str) -> bool {
        if name.is_empty() || name.eq_ignore_ascii_case("local") {
            return true;
        }
        if name.eq_ignore_ascii_case(&self.hostname) {
            return true;
        }
        self.registry.as_ref().is_some_and(|registry| {
            let own = registry.self_host();
            names(own).any(|own| own.eq_ignore_ascii_case(name))
        })
    }

    /// The first other computer of the registry that `line` names as a whole word.
    pub fn named_in(&self, line: &str) -> Option<String> {
        let words: HashSet<String> = line
            .split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c)))
            .map(|word| word.trim_matches('.').to_lowercase())
            .collect();
        self.registry
            .as_ref()?
            .hosts
            .iter()
            .filter(|host| !self.is_local(&host.id))
            .find(|host| names(host).any(|name| words.contains(&name.to_lowercase())))
            .map(|host| host.id.clone())
    }

    /// Run a shell script on another computer through standard input, so no hop has to quote
    /// it. None when the computer is unknown, has no route or does not answer in time; it is
    /// not asked again by this process.
    pub fn ask(&self, name: &str, script: &str) -> Option<String> {
        if self.silent.borrow().contains(name) {
            return None;
        }
        let answer = self.send(name, script);
        if answer.is_none() {
            self.silent.borrow_mut().insert(name.to_owned());
        }
        answer
    }

    fn send(&self, name: &str, script: &str) -> Option<String> {
        let host = self.registry.as_ref()?.resolve(name)?;
        let mut command = host_command::ssh(&host.ssh_route()?).ok()?;
        match &host.wsl_distro {
            Some(distro) => {
                command.args(host_command::wsl_exec(distro, None).ok()?);
                command.args(["sh", "-s"]);
            }
            None => {
                command.arg("sh -s");
            }
        }
        let mut input = tempfile::tempfile().ok()?;
        input.write_all(script.as_bytes()).ok()?;
        input.rewind().ok()?;
        command.stdin(Stdio::from(input));
        let output = host_command::capture_with_stdin(&mut command, Instant::now() + ASK).ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// What a file looked like on the computer that holds it.
pub(super) enum File {
    Missing,
    /// Secret-like, not a regular file or unreadable: it exists and is not judged.
    Unread,
    Tail(Vec<String>),
}

/// A path as one shell word; a leading `~/` stays the home of the computer that runs it.
fn word(path: &str) -> String {
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    path.strip_prefix("~/")
        .map_or_else(|| quote(path), |rest| format!("\"$HOME\"/{}", quote(rest)))
}

/// Shell text that reports the end of each path, numbered from 0.
pub(super) fn tail_script(paths: &[String]) -> String {
    let words: Vec<String> = paths.iter().map(|path| word(path)).collect();
    if words.is_empty() {
        return String::new();
    }
    format!(
        r#"n=0
for f in {}; do
  if [ ! -e "$f" ]; then echo "F $n missing"; n=$((n+1)); continue; fi
  r=$(readlink -f -- "$f" 2>/dev/null) || r=
  s=ok
  case "${{r##*/}}" in ''|*.token|*.dsn|.credentials*) s=unread;; esac
  case "$r" in "$HOME"/.config/plangraph/liveness/*) ;; "$HOME"/.config/plangraph/*) s=unread;; esac
  [ -f "$f" ] && [ -r "$f" ] || s=unread
  if [ $s = ok ]; then
    echo "F $n $(($(wc -c < "$f")))"
    tail -c {} -- "$f" | sed "s/^/L $n /"
    echo
  else echo "F $n unread"; fi
  n=$((n+1))
done
"#,
        words.join(" "),
        evidence::TAIL_BYTES + 1
    )
}

/// Read what `tail_script` printed for `count` paths; None when a path has no report.
pub(super) fn files(answer: &str, count: usize) -> Option<Vec<File>> {
    (0..count)
        .map(|n| {
            let head = format!("F {n} ");
            let state = answer.lines().find_map(|line| line.strip_prefix(&head))?;
            Some(match state {
                "missing" => File::Missing,
                "unread" => File::Unread,
                size => {
                    let prefix = format!("L {n} ");
                    let cut = size.trim().parse::<u64>().ok()? > evidence::TAIL_BYTES;
                    File::Tail(
                        answer
                            .lines()
                            .filter_map(|line| line.strip_prefix(&prefix))
                            .skip(usize::from(cut))
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(str::to_owned)
                            .collect(),
                    )
                }
            })
        })
        .collect()
}
