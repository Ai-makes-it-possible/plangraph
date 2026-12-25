//! The reads of one repository: its runners, variables, workflow files and queued jobs.
use super::expression::Vars;
use super::{folded, workflow, Case, Read};
use crate::ci_watch::github;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A queued job older than this many seconds waits for a runner.
const WAITS: i64 = 3600;

/// Whether a label set can name only a runner of GitHub.
fn hosted(labels: &[String]) -> bool {
    !labels.is_empty()
        && labels.iter().all(|label| {
            let label = label.to_ascii_lowercase();
            ["ubuntu-", "windows-", "macos-"]
                .iter()
                .any(|prefix| label.starts_with(prefix))
        })
}

/// Every row of a complete listing.
fn listing(read: &dyn Read, endpoint: &str, field: &str) -> Result<Vec<Value>, String> {
    github::parse_inventory(&read.rest(endpoint)?, field)
}

/// Every variable of a complete listing; these rows have no id.
fn variable_rows(read: &dyn Read, endpoint: &str) -> Result<Vec<Value>, String> {
    let raw = read.rest(endpoint)?;
    let rows = github::parse_pages(&raw, Some("variables"))?;
    if (rows.len() as u64) < github::stated_total(&raw)? {
        return Err("incomplete gh listing".into());
    }
    Ok(rows)
}

/// The label sets of the online runners in a runner listing.
fn online(rows: &[Value]) -> Vec<BTreeSet<String>> {
    rows.iter()
        .filter(|runner| runner["status"] == "online")
        .map(|runner| {
            runner["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|label| label["name"].as_str())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .collect()
}

/// One repository of an owner, with the reads made for it once.
pub(super) struct Repo<'a> {
    read: &'a dyn Read,
    pub full: String,
    owner: String,
    organisation: bool,
    own: Option<Vec<BTreeSet<String>>>,
    shared: Option<Vec<BTreeSet<String>>>,
    /// The online runners of each runner group asked for so far.
    groups: BTreeMap<String, Vec<BTreeSet<String>>>,
}

/// The active workflow files of a repository.
struct Sources {
    /// File name and text of those on the default branch.
    held: Vec<(String, String)>,
    /// The file names the default branch does not hold.
    absent: BTreeSet<String>,
}

impl Repo<'_> {
    fn runners(&self, endpoint: &str) -> Result<Vec<BTreeSet<String>>, String> {
        let endpoint = format!("{endpoint}?per_page=100");
        Ok(online(&listing(self.read, &endpoint, "runners")?))
    }

    /// Whether an online runner carries every label. With a group only its runners count.
    fn carried(&mut self, labels: &[String], group: Option<&str>) -> Result<bool, String> {
        let wanted = folded(labels);
        let fits = |runners: &[BTreeSet<String>]| runners.iter().any(|has| wanted.is_subset(has));
        let org = format!("orgs/{}/actions", self.owner);
        if let Some(group) = group {
            if !self.organisation {
                return Err(format!("runner group {group}"));
            }
            if let Some(runners) = self.groups.get(group) {
                return Ok(fits(runners));
            }
            let endpoint = format!("{org}/runner-groups?per_page=100");
            let id = listing(self.read, &endpoint, "runner_groups")?
                .iter()
                .find(|row| row["name"].as_str().is_some_and(|name| name == group))
                .and_then(|row| row["id"].as_u64())
                .ok_or_else(|| format!("runner group {group}"))?;
            let runners = self.runners(&format!("{org}/runner-groups/{id}/runners"))?;
            let found = fits(&runners);
            self.groups.insert(group.to_owned(), runners);
            return Ok(found);
        }
        if self.own.is_none() {
            self.own = Some(self.runners(&format!("repos/{}/actions/runners", self.full))?);
        }
        if self.own.as_deref().is_some_and(fits) {
            return Ok(true);
        }
        if !self.organisation {
            return Ok(false);
        }
        if self.shared.is_none() {
            self.shared = Some(self.runners(&format!("{org}/runners"))?);
        }
        Ok(self.shared.as_deref().is_some_and(fits))
    }

    /// The variables the repository sees; its own name wins over the organisation's.
    fn variables(&self) -> Result<Vars, String> {
        let mut vars = Vars::new();
        let mut scopes = vec!["variables"];
        if self.organisation {
            scopes.insert(0, "organization-variables");
        }
        for scope in scopes {
            let endpoint = format!("repos/{}/actions/{scope}?per_page=100", self.full);
            for row in variable_rows(self.read, &endpoint)? {
                let name = row["name"].as_str().ok_or("variable without a name")?;
                let value = row["value"].as_str().ok_or("variable without a value")?;
                vars.insert(name.to_ascii_uppercase(), value.to_owned());
            }
        }
        Ok(vars)
    }

    /// The workflow files that are active.
    fn sources(&self) -> Result<Sources, String> {
        let endpoint = format!("repos/{}/actions/workflows?per_page=100", self.full);
        let mut active: BTreeSet<String> = listing(self.read, &endpoint, "workflows")?
            .iter()
            .filter(|row| row["state"] == "active")
            .filter_map(|row| row["path"].as_str())
            .filter_map(|path| path.strip_prefix(".github/workflows/"))
            .map(str::to_owned)
            .collect();
        let mut held = Vec::new();
        if active.is_empty() {
            return Ok(Sources {
                held,
                absent: active,
            });
        }
        let name = self.full.split_once('/').map_or("", |(_, name)| name);
        let reply: Value = serde_json::from_str(&self.read.workflows(&self.owner, name)?)
            .map_err(|_| "invalid gh JSON")?;
        if !reply["errors"].is_null() || !reply["data"]["repository"].is_object() {
            return Err("workflow files".into());
        }
        // No object: the default branch has no workflow folder.
        let tree = &reply["data"]["repository"]["object"];
        let entries = match tree["entries"].as_array() {
            Some(entries) => entries.as_slice(),
            None if tree.is_null() => &[],
            None => return Err("workflow files".into()),
        };
        for entry in entries {
            let Some(name) = entry["name"].as_str() else {
                continue;
            };
            if !active.remove(name) {
                continue;
            }
            let text = entry["object"]["text"]
                .as_str()
                .ok_or_else(|| format!("workflow file {name}"))?;
            held.push((name.to_owned(), text.to_owned()));
        }
        Ok(Sources {
            held,
            absent: active,
        })
    }

    /// The cases of jobs whose label set no online runner carries.
    pub(super) fn idle(
        &mut self,
        cases: &mut BTreeMap<String, Case>,
        unknown: &mut BTreeSet<(String, String)>,
    ) -> Result<(), String> {
        let Sources { held, absent } = self.sources()?;
        unknown.extend(absent.into_iter().map(|file| (self.full.clone(), file)));
        let vars = if held.iter().any(|(_, text)| workflow::reads_variables(text)) {
            self.variables()?
        } else {
            Vars::new()
        };
        for (file, source) in held {
            let needs =
                workflow::needs(&source, &vars).map_err(|error| format!("{file}: {error}"))?;
            for need in needs {
                if need.runs == Some(false) {
                    continue;
                }
                let Some(sets) = need.labels else {
                    unknown.insert((self.full.clone(), file.clone()));
                    continue;
                };
                for labels in sets {
                    let group = need.group.as_deref();
                    if (group.is_none() && hosted(&labels)) || self.carried(&labels, group)? {
                        continue;
                    }
                    if need.runs.is_none() {
                        unknown.insert((self.full.clone(), file.clone()));
                        continue;
                    }
                    let labels = match group {
                        Some(group) if labels.is_empty() => vec![format!("group:{group}")],
                        _ => labels,
                    };
                    let case = Case {
                        repo: self.full.clone(),
                        workflow: file.clone(),
                        labels,
                        age: None,
                    };
                    cases.entry(case.id()).or_insert(case);
                }
            }
        }
        Ok(())
    }

    /// The cases of jobs that have waited for over an hour.
    pub(super) fn waiting(
        &self,
        now: i64,
        cases: &mut BTreeMap<String, Case>,
    ) -> Result<(), String> {
        let actions = format!("repos/{}/actions", self.full);
        let mut runs = BTreeMap::new();
        for status in ["queued", "in_progress"] {
            let endpoint = format!("{actions}/runs?status={status}&per_page=100");
            for run in listing(self.read, &endpoint, "workflow_runs")? {
                let id = run["id"].as_u64().ok_or("run without id")?;
                let path = run["path"].as_str().unwrap_or("unknown");
                let path = path.split('@').next().unwrap_or(path);
                let file = path.rsplit('/').next().unwrap_or(path).to_owned();
                runs.insert(id, file);
            }
        }
        for (id, file) in runs {
            let endpoint = format!("{actions}/runs/{id}/jobs?filter=latest&per_page=100");
            for job in listing(self.read, &endpoint, "jobs")? {
                if job["status"] != "queued" {
                    continue;
                }
                let created = job["created_at"]
                    .as_str()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .ok_or("queued job without a creation time")?;
                let age = now - created.timestamp();
                if age <= WAITS {
                    continue;
                }
                let labels = job["labels"]
                    .as_array()
                    .ok_or("queued job without labels")?
                    .iter()
                    .filter_map(|label| label.as_str().map(str::to_owned))
                    .collect();
                let case = Case {
                    repo: self.full.clone(),
                    workflow: file.clone(),
                    labels,
                    age: None,
                };
                // GitHub states no label for a job that asks for a runner group only: it is
                // the case of that group when its workflow has one.
                let group = cases.values().find(|known| {
                    case.labels.is_empty()
                        && known.repo == case.repo
                        && known.workflow == case.workflow
                        && matches!(&known.labels[..], [label] if label.starts_with("group:"))
                });
                let id = group.map_or_else(|| case.id(), Case::id);
                let case = cases.entry(id).or_insert(case);
                case.age = case.age.max(Some(age));
            }
        }
        Ok(())
    }
}

/// The repositories of the owners that are not archived, or what could not be listed.
pub(super) fn repositories<'a>(
    read: &'a dyn Read,
    owners: &[String],
    unread: &mut Vec<String>,
) -> Vec<Repo<'a>> {
    let endpoint = "user/repos?affiliation=owner,organization_member&per_page=100";
    let rows = read
        .rest(endpoint)
        .and_then(|raw| github::parse_pages(&raw, None));
    let rows = match rows {
        Ok(rows) => rows,
        Err(error) => {
            unread.push(format!("the repository list: {error}"));
            return Vec::new();
        }
    };
    let mut repos = Vec::new();
    for owner in owners {
        let mut found = false;
        for row in &rows {
            let (Some(full), Some(login)) =
                (row["full_name"].as_str(), row["owner"]["login"].as_str())
            else {
                continue;
            };
            if !login.eq_ignore_ascii_case(owner) {
                continue;
            }
            found = true;
            if row["archived"] != true {
                repos.push(Repo {
                    read,
                    full: full.to_owned(),
                    owner: login.to_owned(),
                    organisation: row["owner"]["type"] == "Organization",
                    own: None,
                    shared: None,
                    groups: BTreeMap::new(),
                });
            }
        }
        if !found {
            unread.push(format!("owner {owner}: no repository listed"));
        }
    }
    repos
}
