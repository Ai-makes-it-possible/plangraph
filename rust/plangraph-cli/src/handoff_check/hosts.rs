//! The computers of the host registry, and one bounded read-only question to another one of
//! them. A computer that does not answer leaves its evidence unknown, never dead.

use super::{
    evidence::{self, Tail},
    Places,
};
use pg_worker_core::{
    host_command,
    hosts::{HostEntry, HostRegistry},
};
use std::{
    cell::RefCell,
    collections::HashSet,
    io::{Seek, Write},
    process::{Output, Stdio},
    time::{Duration, Instant},
};

/// The longest wait for one question to another computer.
const ASK: Duration = Duration::from_secs(15);
/// The longest one check waits for all its session lists and other computers. The context
/// guard gives the whole check 60 seconds.
const BUDGET: Duration = Duration::from_secs(40);

pub(super) struct Hosts {
    registry: Option<HostRegistry>,
    hostname: String,
    silent: RefCell<HashSet<String>>,
    deadline: Instant,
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
            deadline: Instant::now() + BUDGET,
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

    /// What is left of the time for all questions.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Run a shell script on another computer through standard input, so no hop has to quote
    /// it. None when the computer is unknown, has no route, does not answer in time or the
    /// script fails there; a computer that cannot be reached is not asked again.
    pub fn ask(&self, name: &str, script: &str) -> Option<String> {
        if self.silent.borrow().contains(name) || self.remaining().is_zero() {
            return None;
        }
        let output = self.send(name, script);
        // ssh itself exits 255; any other status is the script's, and the next one may pass.
        if output
            .as_ref()
            .is_none_or(|output| output.status.code() == Some(255))
        {
            self.silent.borrow_mut().insert(name.to_owned());
        }
        output
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn send(&self, name: &str, script: &str) -> Option<Output> {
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
        let wait = ASK.min(self.remaining());
        host_command::capture_with_stdin(&mut command, Instant::now() + wait).ok()
    }
}

/// What a file looked like on the computer that holds it.
pub(super) enum File {
    Missing,
    /// Secret-like, not a regular file or unreadable: it exists and is not judged.
    Unread,
    Tail(Tail),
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
  for c in "$HOME/.config/plangraph" "${{XDG_CONFIG_HOME:-$HOME/.config}}/plangraph"; do
    case "$r" in "$c"/liveness/*) ;; "$c"/*) s=unread;; esac
  done
  [ -f "$f" ] && [ -r "$f" ] || s=unread
  # One open file for the report: a log that rotates away in between is still the one read.
  if [ $s = ok ]; then
    {{ echo "F $n $(($(wc -c < "$f")))" && tail -c {} <&4 | sed "s/^/L $n /"; echo; }} 4< "$f" || echo "F $n unread"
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
                    File::Tail(Tail::new(
                        cut,
                        answer.lines().filter_map(|line| line.strip_prefix(&prefix)),
                    ))
                }
            })
        })
        .collect()
}
