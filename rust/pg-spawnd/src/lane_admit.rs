//! `pg-spawnd lane-admit`: the admission of one native writer launch, run by the Python launch
//! boundary (`overflow.native_spawn`) on the host that executes the writer, against that host's
//! state. A request that placement sends to another host is checked there, never here.
use crate::{
    errors::{RefusalKind, ToolError},
    placement::{parameter, Args},
};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

const USAGE: &str = "usage: pg-spawnd lane-admit --state PATH (JSON {prompt, card} on stdin)";
/// The refusal reasons of the lane guard, as they open a refusal message.
const REASONS: [&str; 6] = [
    "needs_spec",
    "unknown",
    "lane_unreadable",
    "lane_collision",
    "lane_too_many_keys",
    "keeper_lanes_unknown",
];

/// The stable reason a refusal message opens with, when the lane guard refused.
pub(crate) fn refusal_reason(message: &str) -> Option<&'static str> {
    REASONS.into_iter().find(|reason| {
        message
            .strip_prefix(reason)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Admit the launch on stdin against `--state`; print the card to register, which carries the
/// admitted `item_keys` and the mark that they were admitted. Only this verb sets the mark.
pub(crate) fn execute(
    args: &[String],
    input: impl Read,
    out: &mut dyn Write,
) -> Result<(), String> {
    execute_with(args, input, out, admit_lane)
}

/// Parse, validate, and print the CLI request using the supplied admission boundary.
fn execute_with(
    args: &[String],
    mut input: impl Read,
    out: &mut dyn Write,
    admit: impl FnOnce(&Path, &Args) -> Result<Args, ToolError>,
) -> Result<(), String> {
    let [flag, state] = args else {
        return Err(USAGE.into());
    };
    if flag != "--state" {
        return Err(USAGE.into());
    }
    let mut text = String::new();
    input
        .by_ref()
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|error| format!("lane-admit input unreadable: {error}"))?;
    if text.len() > 4 * 1024 * 1024 {
        return Err("lane-admit input too large".into());
    }
    let request: Value = serde_json::from_str(&text).map_err(|_| "lane-admit input is not JSON")?;
    let mut args = Args::new();
    for key in ["prompt", "card"] {
        args.insert(key.into(), request[key].clone());
    }
    if !args["prompt"].is_string() || !args["card"].is_object() {
        return Err("lane-admit input needs a string prompt and an object card".into());
    }
    // The options no host state decides are refused before any run record is read.
    crate::native_writer_host::check_launch_card(&args["card"])?;
    let admitted = admit(&PathBuf::from(state), &args)
        .map_err(|error| error.into_error_data().message.into_owned())?;
    writeln!(out, "{}", admitted["card"]).map_err(|error| error.to_string())
}

/// The item keys a launch card names: its singular `item_key` (else `item`, else the key the
/// spawner inherits from `PLANGRAPH_SPAWN_ITEM`, the precedence of the run record) and each
/// member of a batch card, those the record grammar accepts.
pub(crate) fn card_keys(card: &Value, inherited: Option<String>) -> Vec<String> {
    let blank = |value: &Value| value.is_null() || value.as_str() == Some("");
    let singular = [&card["item_key"], &card["item"]];
    let mut keys: Vec<String> = if singular.into_iter().all(blank) {
        inherited.into_iter().collect()
    } else {
        singular
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    };
    keys.extend(
        card["item_keys"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned)),
    );
    keys.retain(|key| crate::records::valid_item(key));
    keys
}

/// Ask the spec gate for a writer that is about to start, with a request that is already sound.
/// A preview and another role ask nothing, and neither does a key an earlier round of the batch
/// carried. Returns the lines for the launcher.
pub(crate) fn admit_spec(state: &Path, args: &Args) -> Result<Vec<String>, ToolError> {
    if args.get("role").is_some_and(|role| role != "implement")
        || args.get("dry_run") == Some(&json!(true))
    {
        return Ok(Vec::new());
    }
    let card = args.get("card").cloned().unwrap_or_default();
    let inherited = std::env::var("PLANGRAPH_SPAWN_ITEM").ok();
    let own = pg_worker_core::spec_gate::start_keys(&card, inherited);
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // A brief that cannot name its members is refused by its own check; the card's keys stand.
    let mut keys = pg_spawnd::lane_guard::launch_keys(prompt, &own).unwrap_or(own);
    let carried = crate::round_progress::carried_keys(state, args);
    keys.retain(|key| !carried.contains(key));
    if !keys.is_empty() && std::env::var_os("PG_URL").is_some() {
        check_checkout(args)?;
    }
    pg_spawnd::lane_keeper::spec_admit(&keys, "spawner").map_err(|refusal| ToolError::Refused {
        kind: RefusalKind::Lane(refusal.code),
        message: refusal.message,
        legs: vec![],
    })
}

/// A launch whose checkout cannot start it leaves no question on record: an explicit checkout is
/// held to the adapter's rule (`prompt_input.resolve_cwd`), a native writer's source repository
/// has to exist on the host that launches it.
fn check_checkout(args: &Args) -> Result<(), ToolError> {
    let card = args.get("card").unwrap_or(&Value::Null);
    let repo = card["repo"].as_str().map(Path::new);
    if card["run_kind"] == "native-codex" && repo.is_some_and(|repo| !repo.is_dir()) {
        return Err(parameter("card.repo must name an existing directory"));
    }
    let explicit = args.get("cwd").filter(|cwd| !cwd.is_null());
    for cwd in explicit.into_iter().chain(card.get("cwd")) {
        let path = cwd
            .as_str()
            .map(Path::new)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| parameter("cwd must be an absolute path to an existing git checkout"))?;
        let root = path
            .canonicalize()
            .ok()
            .filter(|root| root.is_dir())
            .ok_or_else(|| parameter("cwd must name an existing directory"))?;
        let found =
            pg_spawnd::head_gate::git(&root, &["rev-parse", "--show-toplevel", "HEAD"]).ok();
        let top = found.as_deref().and_then(|lines| lines.lines().next());
        if top.and_then(|top| Path::new(top).canonicalize().ok()) != Some(root) {
            return Err(parameter(
                "cwd must name a git checkout root with a committed HEAD",
            ));
        }
    }
    Ok(())
}

/// Put the gate's lines on a launch receipt or card, where its launcher reads them.
pub(crate) fn noticed(mut record: Value, lines: Vec<String>) -> Value {
    if !lines.is_empty() {
        record["spec_gate_notice"] = json!(lines);
    }
    record
}

/// Refuse a native writer for an item key another live writer run holds, naming the run; a run
/// whose liveness cannot be decided refuses with the reason `lane_unreadable`. Check only: the admitted
/// keys replace the card's `item_keys`, with the mark that they were admitted; any `item_keys`
/// or mark the caller sent is dropped.
pub(crate) fn admit_lane(state: &Path, args: &Args) -> Result<Args, ToolError> {
    let mut admitted = admit_with(
        state,
        args,
        std::env::var("PLANGRAPH_SPAWN_ITEM").ok(),
        pg_spawnd::lane_keeper::admit,
    )?;
    // Asked after the lane guard: a lane override never admits a start without its spec packet.
    let lines = admit_spec(state, args)?;
    let mut card = admitted.remove("card").unwrap_or_default();
    if let Some(fields) = card.as_object_mut() {
        fields.remove("spec_gate_notice");
    }
    admitted.insert("card".into(), noticed(card, lines));
    Ok(admitted)
}

/// Check local ownership first, confirm the keys with Keeper, then mark the returned card.
fn admit_with(
    state: &Path,
    args: &Args,
    inherited_item: Option<String>,
    keeper: impl FnOnce(
        &[String],
        Option<&Path>,
        Option<&str>,
    ) -> Result<bool, pg_spawnd::lane_guard::Refusal>,
) -> Result<Args, ToolError> {
    use pg_spawnd::lane_guard::launch_keys;
    let card = &args["card"];
    let prompt = args["prompt"]
        .as_str()
        .ok_or_else(|| parameter("prompt must be a string"))?;
    let extra = card_keys(card, inherited_item);
    let keys = launch_keys(prompt, &extra).map_err(parameter)?;
    let repo = card["repo"].as_str().map(Path::new);
    let reason = card
        .get("lane_override_reason")
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| parameter("lane override requires a nonblank single-line reason"))
        })
        .transpose()?;
    let override_used = pg_spawnd::lane_launch::check_writer_lanes(
        state, repo, &keys, reason, keeper,
    )
    .map_err(|refusal| match refusal.code {
        "batch_input" => parameter(refusal.message),
        code => ToolError::Refused {
            kind: RefusalKind::Lane(code),
            message: refusal.message,
            legs: vec![],
        },
    })?;
    let mut admitted = args.clone();
    // Only this guard may say the keys were admitted; a caller-supplied mark is dropped.
    let card = admitted["card"].as_object_mut().expect("card is an object");
    card.remove("item_keys");
    card.remove("lane_override");
    if !keys.is_empty() {
        card.insert("item_keys".into(), serde_json::json!(keys));
    }
    card.insert("lane_admitted".into(), Value::Bool(true));
    if let Some(reason) = override_used {
        card.insert("lane_override".into(), Value::String(reason));
    }
    Ok(admitted)
}

/// Admit against fixture run records and a Keeper response with no open lanes.
#[cfg(test)]
pub(crate) fn admit_fixture(state: &Path, args: &Args) -> Result<Args, ToolError> {
    admit_with(state, args, None, |_, _, _| Ok(false))
}

#[cfg(test)]
#[path = "lane_admit_tests.rs"]
mod tests;
