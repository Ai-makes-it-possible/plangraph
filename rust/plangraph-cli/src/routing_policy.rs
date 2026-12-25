//! Native routing-policy commands for the spawner and Keeper.

pub(crate) mod benchmark;
mod keeper;

use pg_worker_core::review_split::{retired_argon_review, REQUIRED_LEGS, REQUIRED_SEATS};
use pg_worker_core::routing_policy::review::{
    uncovered, weak_pair, CoverageRequest, ReviewRequest, WeakPair,
};
use pg_worker_core::writer_families::{keeper_families, python_command};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashSet, io, process::Command};

const PLAN_REVIEW_MODELS: &[&str] = &[
    "gemini-4-hydrogen-",
    "gemini-4-neon-",
    "claude-sonnet-5-5-high",
];

/// Keep plan mode on direct legacy invocations even for a model the Rust route excludes.
fn review_plan_mode(model: Option<&str>) -> bool {
    let model = model.unwrap_or_default().to_ascii_lowercase();
    let bare = model.strip_prefix("agy/").unwrap_or(&model);
    retired_argon_review(bare)
        || PLAN_REVIEW_MODELS
            .iter()
            .any(|prefix| bare.starts_with(prefix))
}

#[derive(Deserialize)]
struct Agy {
    role: String,
    tool_mode: String,
    model: Option<String>,
    review_settings: String,
}

impl Agy {
    /// Build the headless argument list from the admitted role and model profile.
    fn argv(self) -> Result<Vec<String>, String> {
        let mut argv = vec!["agy".into()];
        if self.role == "review" {
            if review_plan_mode(self.model.as_deref()) {
                argv.extend(["--mode".into(), "plan".into()]);
            }
            argv.extend(["--settings".into(), self.review_settings]);
        } else if self.tool_mode == "tools"
            && matches!(self.role.as_str(), "implement" | "research" | "orchestrate")
        {
            let mut settings: Value =
                serde_json::from_str(&self.review_settings).map_err(|error| error.to_string())?;
            let allow = settings
                .get_mut("permissions")
                .and_then(|permissions| permissions.get_mut("allow"))
                .and_then(Value::as_array_mut)
                .ok_or("review settings have no permission list")?;
            if self.role != "research" {
                allow.extend([
                    json!("write_to_file(*)"),
                    json!("replace_file_content(*)"),
                    json!("multi_replace_file_content(*)"),
                ]);
            }
            settings["toolPermission"] = json!("proceed-in-sandbox");
            argv.extend([
                "--mode".into(),
                "accept-edits".into(),
                "--sandbox".into(),
                "--settings".into(),
                settings.to_string(),
            ]);
        }
        if let Some(model) = self.model.filter(|model| !model.is_empty()) {
            argv.extend(["--model".into(), model]);
        }
        argv.extend(
            [
                "-p",
                "",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
            ]
            .map(str::to_owned),
        );
        Ok(argv)
    }
}

#[derive(Deserialize)]
struct RequiredSeats {
    families: Vec<String>,
    writers: Vec<String>,
    ids: Option<Vec<String>>,
}

/// Select two distinct canonical families from the admitted list, or return no seats.
pub(crate) fn selected_seats(
    families: &[String],
    excluded: &[String],
    python: &dyn Fn() -> Command,
) -> Result<Vec<usize>, String> {
    select_seats(families, excluded, None, python)
}

/// Fill the pair from the admitted chain in order, then from the admitted review order.
fn select_seats(
    families: &[String],
    excluded: &[String],
    ids: Option<&[String]>,
    python: &dyn Fn() -> Command,
) -> Result<Vec<usize>, String> {
    if ids.is_some_and(|ids| ids.len() != families.len()) {
        return Err("refused: review leg ids and families differ in length".into());
    }
    let mut names = [families, excluded].concat();
    if ids.is_some() {
        names.extend(REQUIRED_LEGS.iter().map(|leg| leg.family.to_owned()));
    }
    let canonical = keeper_families(&names, python)?;
    if names.iter().any(|name| !canonical.contains_key(name)) {
        return Err("refused: incomplete keeper family table".into());
    }
    let mut seen: HashSet<&str> = excluded
        .iter()
        .map(|name| canonical[name].as_str())
        .collect();
    let chain = REQUIRED_LEGS.iter().filter_map(|leg| {
        ids?.iter()
            .zip(families)
            .position(|(id, family)| id == leg.id && canonical[family] == canonical[leg.family])
    });
    let mut selected = Vec::new();
    for index in chain.chain(0..families.len()) {
        let family = canonical[&families[index]].as_str();
        if !matches!(family, "" | "unknown") && seen.insert(family) {
            selected.push(index);
            if selected.len() == REQUIRED_SEATS {
                return Ok(selected);
            }
        }
    }
    Ok(Vec::new())
}

#[derive(Deserialize)]
struct QuotaLeg {
    leg: String,
    models: Vec<String>,
}

impl QuotaLeg {
    /// Identify a bare native model or one of its effort variants.
    fn is_agy(&self) -> bool {
        self.models.iter().any(|model| {
            self.leg
                .strip_prefix(model)
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('-'))
        })
    }
}

/// Read admitted routing facts from stdin and emit the requested JSON projection.
pub fn run(args: &[String]) -> i32 {
    let input = io::stdin().lock();
    let result = match args.first().map(String::as_str).filter(|_| args.len() == 1) {
        Some("agy-argv") => serde_json::from_reader::<_, Agy>(input)
            .map_err(|error| error.to_string())
            .and_then(Agy::argv)
            .map(|argv| json!(argv)),
        Some("required-seats") => serde_json::from_reader::<_, RequiredSeats>(input)
            .map_err(|error| error.to_string())
            .and_then(|request| {
                select_seats(
                    &request.families,
                    &request.writers,
                    request.ids.as_deref(),
                    &|| python_command(None),
                )
            })
            .map(|indices| json!(indices)),
        Some("agy-quota-leg") => serde_json::from_reader::<_, QuotaLeg>(input)
            .map(|request| json!(request.is_agy()))
            .map_err(|error| error.to_string()),
        Some("phase-plan") => keeper::phase_plan(input),
        Some("phase-startable") => keeper::phase_startable(input),
        Some("benchmark-rows") => benchmark::read(input),
        Some("review-seats") => serde_json::from_reader::<_, ReviewRequest>(input)
            .map_err(|error| error.to_string())
            .and_then(|request| request.select())
            .map(|selection| json!(selection)),
        Some("review-weak-pair") => serde_json::from_reader::<_, WeakPair>(input)
            .map(|request| json!(weak_pair(&request.legs, &request.weak_slots)))
            .map_err(|error| error.to_string()),
        Some("review-uncovered") => serde_json::from_reader::<_, CoverageRequest>(input)
            .map(|request| {
                json!(uncovered(
                    &request.writers,
                    &request.seats,
                    request.need,
                    request.sensitive
                ))
            })
            .map_err(|error| error.to_string()),
        _ => {
            eprintln!("usage: plangraph routing-policy <agy-argv|required-seats|agy-quota-leg|phase-plan|phase-startable|review-seats|review-weak-pair|review-uncovered|benchmark-rows>");
            return 2;
        }
    };
    match result {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(error) => {
            eprintln!("routing-policy: invalid input ({error})");
            2
        }
    }
}
