//! `configuration/settings-page.toml`: the one list that names each setting once.
use pg_worker_core::settings_receipt::registry_host;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Where the list lies in the repository.
pub const PATH: &str = "configuration/settings-page.toml";

/// How a source file is read; `Agents` is the spawner's published agent list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Toml,
    Json,
    Env,
    Unit,
    Agents,
}

/// Where a running service reports a setting; one of the readers is named.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Running {
    /// JSON pointer into the feeder's last tick row.
    pub feeder: Option<String>,
    /// The computer the report must be of, as a name template.
    pub host: Option<String>,
    /// The feeder field says that it starts writers: a dry or held tick starts none.
    pub starts: bool,
    /// Property of the systemd unit `unit`.
    pub systemd: Option<String>,
    pub unit: Option<String>,
    /// Variable of the publisher's own environment.
    pub env: Option<String>,
    /// The writer places that `host` reports in the agent list.
    pub places: bool,
}

/// One key, or every key a pattern matches: `*` is one segment, a final `**` the rest.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub key: String,
    pub name: Option<String>,
    pub subject: Option<String>,
    /// Why the key is no setting; the page leaves it out.
    pub not_a_setting: Option<String>,
    #[serde(default)]
    pub hidden: bool,
    /// Publish only whether a value is set.
    #[serde(default)]
    pub presence_only: bool,
    /// What holds where the file does not name the key.
    pub default: Option<String>,
    pub hosts: Option<String>,
    pub projects: Option<String>,
    pub running: Option<Running>,
    /// An absent edit rule makes the setting read-only.
    pub edit: Option<Edit>,
}

/// Bounds and type of an integer admitted by the settings editor.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub min: u64,
    pub max: u64,
}

impl Entry {
    /// A registry receipt is the reader where the catalogue names no explicit service.
    pub(super) fn uses_registry_receipt(&self, file: &str, key: &[String]) -> bool {
        self.running.is_none() && registry_host(file, key).is_some()
    }

    /// The segments the `*` of the pattern stand for, or `None` where it does not match.
    pub fn matches<'a>(&self, key: &'a [String]) -> Option<Vec<&'a str>> {
        let mut captured = Vec::new();
        let mut segments = key.iter();
        for part in self.key.split('.') {
            let segment = segments.next()?;
            match part {
                "**" => return Some(captured),
                "*" => captured.push(segment.as_str()),
                part if part == segment => {}
                _ => return None,
            }
        }
        segments.next().is_none().then_some(captured)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// The source name used in setting IDs and to read repository-backed settings.
    pub file: String,
    /// The repository example of an installed file, for checking which keys it names.
    #[allow(dead_code, reason = "the tests hold the list against the examples")]
    pub example: Option<String>,
    pub format: Format,
    /// The computer's own file below the home, where the values are read there.
    pub installed: Option<String>,
    /// The service reads the installed file below `XDG_CONFIG_HOME` where that is set.
    #[serde(default)]
    pub xdg: bool,
    /// The variable that names the installed file instead.
    pub named_by: Option<String>,
    /// The values are read from this computer's profile in the trusted checkout, as admission does.
    #[serde(default)]
    pub profile: bool,
    /// The name the page shows where the file read is not `file`.
    #[serde(skip)]
    pub shown_as: Option<String>,
    /// No repository file names these keys: the file is the computer's alone.
    #[serde(default)]
    #[allow(dead_code, reason = "the tests hold the list against the files")]
    pub no_example: bool,
    pub hosts: String,
    pub projects: String,
    pub setting: Vec<Entry>,
}

impl Source {
    /// The first entry that matches `key`.
    pub fn entry(&self, key: &[String]) -> Option<&Entry> {
        self.setting
            .iter()
            .find(|entry| entry.matches(key).is_some())
    }

    /// The file as the page names it: a computer's own file by its name alone.
    pub fn shown(&self) -> &str {
        if let Some(name) = &self.shown_as {
            return name;
        }
        match &self.installed {
            Some(path) => path.rsplit('/').next().unwrap_or(path),
            None => &self.file,
        }
    }
}

/// A file or folder that holds no settings, with the reason.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Excluded {
    #[allow(dead_code, reason = "the tests hold the list against the files")]
    pub path: String,
    #[allow(dead_code, reason = "required in the file, read by people")]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub schema: u32,
    /// Age from which the feeder's last tick row is no running value.
    #[serde(default = "stale_after")]
    pub feeder_stale_seconds: i64,
    /// Age from which a computer's last answer gives no running place count.
    #[serde(default = "answer_stale_after")]
    pub agents_stale_seconds: i64,
    pub source: Vec<Source>,
    #[serde(default)]
    #[allow(dead_code, reason = "the tests hold the list against the files")]
    pub excluded: Vec<Excluded>,
}

/// Ten minutes, where the list names no age.
fn stale_after() -> i64 {
    600
}

impl List {
    /// The list of the tree, or `None` where the tree has none.
    pub fn load(tree: &Path) -> Result<Option<Self>, String> {
        let text = match std::fs::read_to_string(tree.join(PATH)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{PATH}: {}", error.kind())),
        };
        Self::parse(&text).map(Some)
    }

    /// Parse the deployed catalogue or the copy shipped with the owner service.
    pub fn parse(text: &str) -> Result<Self, String> {
        let list: Self = toml::from_str(text).map_err(|_| format!("{PATH}: could not be read"))?;
        if list.schema != 1 {
            return Err(format!("{PATH}: unknown schema {}", list.schema));
        }
        Ok(list)
    }
}

/// The age from which the tree's list takes an observation of the agent list as old.
pub(crate) fn agents_stale_seconds(tree: &Path) -> i64 {
    List::load(tree)
        .ok()
        .flatten()
        .map_or_else(answer_stale_after, |list| list.agents_stale_seconds)
}

/// The age limit of the agent list's own rows, where the list names no age.
fn answer_stale_after() -> i64 {
    900
}
