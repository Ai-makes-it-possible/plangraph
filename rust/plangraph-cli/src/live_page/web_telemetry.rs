//! Publish only aggregates and dimension labels approved for the current release.

use super::{web_history, Config};
use crate::throughput::{
    page::{self, Chart, Charts, Dimensions},
    DEFAULT_PROJECT, ENV_FILE,
};
use pg_worker_core::{
    private_words::PrivateWords,
    resource_history::{Frame, DAY},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Load telemetry once for the release. Every unavailable input becomes chart text.
pub(super) fn publish(
    cfg: &Config,
    env: &BTreeMap<String, String>,
    plan: &Value,
    groups: &Value,
    inventory: &Value,
    history: Result<&[Frame], &'static str>,
    now: i64,
) -> Vec<u8> {
    warn_render_overrides(env, |line| eprintln!("{line}"));
    let words = crate::settings_page::words(env);
    let labels = Labels::new(words.as_ref(), plan, groups, inventory);
    let today = now.div_euclid(DAY) * DAY;
    let start = today - 29 * DAY;
    let charts = match env.get("HOME").filter(|home| !home.is_empty()) {
        Some(home) => {
            let home = Path::new(home);
            match collector_env(home, env) {
                Ok(collector) => page::read(
                    home,
                    &collector,
                    &cfg.repo,
                    start..=now,
                    |dimensions| labels.scrub(dimensions),
                    |record| labels.run(record),
                ),
                Err(reason) => Charts::unavailable(reason),
            }
        }
        None => Charts::unavailable(page::COLLECTOR_INACTIVE),
    };
    let mut charts = charts.into_list();
    charts.extend(load(inventory, history, start, now));
    encode(today, charts)
}

/// Name legacy render variables and where to move them without logging their values.
fn warn_render_overrides(publisher: &BTreeMap<String, String>, mut log: impl FnMut(String)) {
    for key in [
        "PLANGRAPH_LANDING_DB",
        "PLANGRAPH_THROUGHPUT_PROJECT",
        "PLANGRAPH_THROUGHPUT_RUNS",
    ] {
        if publisher.contains_key(key) {
            log(format!("live-page: {key} belongs in ~/{ENV_FILE}"));
        }
    }
}

/// Take collector overrides from the environment file of its systemd units.
fn collector_env(
    home: &Path,
    publisher: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, &'static str> {
    const UNREADABLE: &str = "The throughput collector environment could not be read.";
    let mut env = BTreeMap::from([(
        "PLANGRAPH_THROUGHPUT_PROJECT".into(),
        DEFAULT_PROJECT.into(),
    )]);
    if let Some(data) = publisher.get("XDG_DATA_HOME") {
        env.insert("XDG_DATA_HOME".into(), data.clone());
    }
    if let Some(bytes) =
        super::web_source::file(&home.join(ENV_FILE), "throughput.env").map_err(|_| UNREADABLE)?
    {
        let text = std::str::from_utf8(&bytes).map_err(|_| UNREADABLE)?;
        env.extend(pg_worker_core::remote_steps::parse_env_file(text).map_err(|_| UNREADABLE)?);
    }
    Ok(env)
}

/// If the projection cannot fit as a whole, publish every metric with the budget failure.
fn encode(today: i64, mut charts: Vec<Chart>) -> Vec<u8> {
    let value = json!({"today":today,"charts":charts});
    web_history::bounded(&value, || {
        for chart in &mut charts {
            chart.series.clear();
            chart.missing = "The telemetry projection exceeded its publication limit.";
        }
        json!({"today":today,"charts":charts})
    })
}

struct Labels<'a> {
    words: Option<&'a PrivateWords>,
    projects: BTreeSet<&'a str>,
    computers: BTreeSet<&'a str>,
    models: BTreeSet<String>,
}

impl<'a> Labels<'a> {
    /// Use current plan projects, the published host roster and the shipped model catalog.
    fn new(
        words: Option<&'a PrivateWords>,
        plan: &'a Value,
        groups: &'a Value,
        inventory: &'a Value,
    ) -> Self {
        let hidden: BTreeSet<_> = groups["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|group| group["hidden"] == true)
            .filter_map(|group| group["project"].as_str())
            .collect();
        let projects = plan["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["project"].as_str())
            .filter(|name| !hidden.contains(name))
            .collect();
        let catalog: Value =
            serde_json::from_str(include_str!("../../../../catalog/ai-registry.json"))
                .unwrap_or_default();
        let models = catalog["models"]
            .as_object()
            .into_iter()
            .flat_map(|rows| rows.keys().cloned())
            .collect();
        let computers = web_history::hosts(inventory)
            .map(|(_, name, _)| name)
            .collect();
        Self {
            words,
            projects,
            computers,
            models,
        }
    }

    /// Check the current private-word and credential mask before copying a known dimension.
    fn allowed(&self, name: &str) -> bool {
        self.words.is_some_and(|words| words.mask(name) == name)
    }

    /// Publish project IDs already present in the current, visible plan.
    fn project(&self, name: &str) -> Option<String> {
        (self.projects.contains(name) && self.allowed(name)).then(|| name.to_owned())
    }

    /// Publish a shipped model ID if the release mask permits it.
    fn model(&self, name: &str) -> Option<String> {
        (self.models.contains(name) && self.allowed(name)).then(|| name.to_owned())
    }

    /// Filter stored project and model dimensions before grouping their measurements.
    fn scrub(&self, mut dimensions: Dimensions) -> Dimensions {
        dimensions.project = dimensions
            .project
            .as_deref()
            .and_then(|name| self.project(name));
        dimensions.model = dimensions
            .model
            .as_deref()
            .and_then(|name| self.model(name));
        dimensions
    }

    /// Map a writer record to dimensions from the published computer roster and visible catalog.
    fn run(&self, row: &Value) -> Dimensions {
        let projects: BTreeSet<_> = row["item_key"]
            .as_str()
            .into_iter()
            .chain(
                row["item_keys"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .filter_map(|key| key.split_once(':').map(|(project, _)| project))
            .collect();
        let project = (projects.len() == 1)
            .then(|| *projects.first().unwrap())
            .and_then(|name| self.project(name));
        let computer = row["host"]
            .as_str()
            .filter(|name| self.computers.contains(name))
            .map(str::to_owned);
        let model = row["served_model"]
            .as_str()
            .or_else(|| row["requested_model"].as_str())
            .and_then(|name| self.model(name));
        Dimensions {
            project,
            computer,
            model,
            label: None,
        }
    }
}

/// Roll observed measurements into UTC daily means, retaining sample counts and empty days.
fn load(
    inventory: &Value,
    history: Result<&[Frame], &'static str>,
    start: i64,
    now: i64,
) -> Vec<Chart> {
    let chart = |id, title, unit| {
        Chart::new(
        id, title, unit, "Controller resource history · agents-view", true,
        "Daily means use observed readings only. Missing contacts leave gaps. Readings older than seven days are thinned hourly.",
    )
    };
    let mut cpu = chart("cpu", "Processor load", "cores");
    let mut memory = chart("memory", "Memory used", "GiB");
    let mut disk = chart("disk", "Disk used", "GiB");
    if let Ok(frames) = history {
        if frames.is_empty() {
            cpu.missing = page::COLLECTOR_INACTIVE;
            memory.missing = page::COLLECTOR_INACTIVE;
            disk.missing = page::COLLECTOR_INACTIVE;
        }
        for (_, name, row) in web_history::hosts(inventory) {
            let base = Dimensions {
                computer: Some(name.to_owned()),
                ..Dimensions::default()
            };
            let disks: Vec<_> = web_history::disks(row)
                .map(|(index, disk)| {
                    let dimensions = Dimensions {
                        label: Some(format!("{name} · Disk {}", index + 1)),
                        ..base.clone()
                    };
                    (disk, dimensions)
                })
                .collect();
            for frame in frames
                .iter()
                .filter(|frame| (start..=now).contains(&frame.at))
            {
                let Some(host) = frame.hosts.get(name) else {
                    continue;
                };
                if let Some(value) = host.cpu {
                    cpu.add(base.clone(), page::point(frame.at, value));
                    page::note(&mut cpu.through, frame.at);
                }
                if let Some(value) = host.memory {
                    memory.add(base.clone(), page::point(frame.at, value));
                    page::note(&mut memory.through, frame.at);
                }
                for (name, dimensions) in &disks {
                    if let Some(value) = host.disks.get(*name) {
                        disk.add(dimensions.clone(), page::point(frame.at, *value));
                        page::note(&mut disk.through, frame.at);
                    }
                }
            }
        }
    } else if let Err(reason) = history {
        cpu.missing = reason;
        memory.missing = reason;
        disk.missing = reason;
    }
    vec![cpu, memory, disk]
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::resource_history::SLOT;

    /// Log each legacy variable once, including an empty one, without logging values.
    #[test]
    fn telemetry_names_stale_render_overrides_in_the_publisher_log() {
        let mut env = BTreeMap::from([
            ("PLANGRAPH_LANDING_DB".into(), "private-db-path".into()),
            (
                "PLANGRAPH_THROUGHPUT_PROJECT".into(),
                "private-project".into(),
            ),
            ("PLANGRAPH_THROUGHPUT_RUNS".into(), String::new()),
            ("XDG_DATA_HOME".into(), "private-data-path".into()),
        ]);
        let mut lines = Vec::new();
        warn_render_overrides(&env, |line| lines.push(line));
        assert_eq!(
            lines,
            [
                "live-page: PLANGRAPH_LANDING_DB belongs in ~/.config/plangraph/throughput.env",
                "live-page: PLANGRAPH_THROUGHPUT_PROJECT belongs in ~/.config/plangraph/throughput.env",
                "live-page: PLANGRAPH_THROUGHPUT_RUNS belongs in ~/.config/plangraph/throughput.env",
            ]
        );
        env.remove("PLANGRAPH_THROUGHPUT_RUNS");
        lines.clear();
        warn_render_overrides(&env, |line| lines.push(line));
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn telemetry_masks_dimensions_and_keeps_load_gaps() {
        let plan = json!({"items":[{"project":"sample-private"},{"project":"public-sample"},{"project":"hidden-sample"}]});
        let groups = json!({"projects":[{"project":"hidden-sample","hidden":true}]});
        let inventory = json!({"hosts":[{"host":"192.0.2.25","last_contact_at":"observed",
            "resources":{"cores":{"used":2},"memory_gb":{"used":8}},
            "disks":[{"name":"/private/disk","used_gb":60}]}]});
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("words");
        std::fs::write(&path, "sample-private\ngpt-6.2-sol\n").unwrap();
        let words = PrivateWords::read(&path).unwrap();
        let labels = Labels::new(Some(&words), &plan, &groups, &inventory);
        assert_eq!(
            labels.project("public-sample").as_deref(),
            Some("public-sample")
        );
        for hidden in [
            "sample-private",
            "hidden-sample",
            "missing-project",
            "/private/path",
        ] {
            assert_eq!(labels.project(hidden), None);
        }
        assert_eq!(labels.model("gpt-6.2-sol"), None);
        assert_eq!(labels.model("private-account"), None);
        assert_eq!(
            labels.model("anthropic/claude-sonnet-5").as_deref(),
            Some("anthropic/claude-sonnet-5")
        );
        let dims = labels.run(&json!({"host":"192.0.2.25", "item_key":"sample-private:X","requested_model":"gpt-6.2-sol","account":"private-account"}));
        assert_eq!(dims, Dimensions::default());
        let mut inventory = inventory;
        inventory["hosts"][0]["host"] = json!("fixture-node");
        let labels = Labels::new(Some(&words), &plan, &groups, &inventory);
        let run = labels
            .run(&json!({"host":"fixture-node","requested_model":"anthropic/claude-sonnet-5"}));
        assert_eq!(run.computer.as_deref(), Some("fixture-node"));
        assert_eq!(run.model.as_deref(), Some("anthropic/claude-sonnet-5"));

        let mut more = inventory.clone();
        more["hosts"][0]["resources"]["cores"]["used"] = json!(6);
        more["hosts"][0]["resources"]["memory_gb"]["used"] = json!(12);
        more["hosts"][0]["disks"][0]["used_gb"] = json!(80);
        let frames = [
            Frame::capture(DAY, &inventory),
            Frame::capture(DAY + SLOT, &more),
            Frame::capture(3 * DAY, &inventory),
        ];
        let bytes = encode(3 * DAY, load(&inventory, Ok(&frames), DAY, 3 * DAY));
        let page: Value = serde_json::from_slice(&bytes).unwrap();
        for (chart, (avg, last)) in
            page["charts"]
                .as_array()
                .unwrap()
                .iter()
                .zip([(4.0, 2.0), (10.0, 8.0), (70.0, 60.0)])
        {
            assert_eq!(chart["series"][0]["computer"], "fixture-node");
            assert_eq!(
                chart["series"][0]["values"],
                json!([
                    {"at":DAY,"value":avg,"samples":2},{"at":3*DAY,"value":last,"samples":1}
                ])
            );
        }
        let output = String::from_utf8(bytes).unwrap();
        for private in [
            "192.0.2.25",
            "/private/disk",
            "sample-private",
            "private-account",
        ] {
            assert!(!output.contains(private));
        }
        let blank = json!(load(&inventory, Err("store unreadable"), DAY, 3 * DAY));
        assert!(blank
            .as_array()
            .unwrap()
            .iter()
            .all(|chart| chart["series"] == json!([]) && chart["missing"] == "store unreadable"));
    }
}
