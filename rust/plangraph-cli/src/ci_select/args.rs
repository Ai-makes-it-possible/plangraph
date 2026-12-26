//! Parse the CI CLI options.
use std::collections::BTreeMap;

use serde_json::Value;

use super::gate;

#[derive(Default)]
pub(super) struct Args<'a> {
    pub(super) map: BTreeMap<&'a str, &'a str>,
    pub(super) files: Option<Vec<String>>,
}

impl<'a> Args<'a> {
    /// Return the explicitly supplied flag value.
    pub(super) fn optional(&self, name: &str) -> Option<&str> {
        self.map.get(name).copied()
    }

    /// Return whether a flag was present.
    pub(super) fn has(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    /// Parse flags shared by the workflow commands.
    pub(super) fn parse(
        args: &'a [String],
        switches: &[&str],
        values: &[&str],
    ) -> Result<Self, String> {
        let mut result = Self::default();
        let mut args = args.iter().map(String::as_str).peekable();
        while let Some(arg) = args.next() {
            let name = arg
                .strip_prefix("--")
                .ok_or_else(|| format!("unexpected argument {arg}"))?;
            if name == "files" && switches.contains(&name) {
                let mut paths = Vec::new();
                while args.peek().is_some_and(|arg| !arg.starts_with("--")) {
                    paths.push(args.next().unwrap().into());
                }
                result.files = Some(paths);
            } else if switches.contains(&name) {
                result.map.insert(name, "");
            } else if values.contains(&name) {
                let value = args
                    .next_if(|arg| !arg.starts_with("--"))
                    .ok_or_else(|| format!("missing value for --{name}"))?;
                result.map.insert(name, value);
            } else {
                return Err(format!("unexpected option --{name}"));
            }
        }
        Ok(result)
    }

    /// Get a flag value or the command's default empty string.
    pub(super) fn get(&self, name: &str) -> &str {
        self.map.get(name).copied().unwrap_or_default()
    }

    /// Require a named flag.
    pub(super) fn required(&self, name: &str) -> Result<&str, String> {
        self.map
            .get(name)
            .copied()
            .ok_or_else(|| format!("missing --{name}"))
    }

    /// Parse an optional positive identifier, treating an absent value as zero.
    pub(super) fn id(&self, name: &str) -> Result<u64, String> {
        self.map.get(name).map_or(Ok(0), |value| {
            value.parse().map_err(|_| format!("invalid --{name}"))
        })
    }

    /// Whether the run must cover every suite on main, including native Windows.
    pub(super) fn main_baseline(&self) -> bool {
        self.get("head-ref") == "main"
            && (self.get("event") == "schedule"
                || (self.get("event") == "workflow_dispatch" && self.has("main-full")))
    }

    /// Evaluate the full-coverage rule only for explicitly supplied events.
    pub(super) fn candidate(&self) -> Result<bool, String> {
        let event = self.get("event");
        let labels = match (event, self.get("labels")) {
            ("pull_request", text) if !text.is_empty() => serde_json::from_str::<Vec<Value>>(text)
                .map_err(|_| "--labels must be a JSON list")?,
            _ => Vec::new(),
        };
        Ok(self.main_baseline()
            || gate::full_required(event, self.get("base-ref"), self.get("head-ref"), &labels))
    }
}
