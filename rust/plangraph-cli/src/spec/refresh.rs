//! `spec refresh --batch`: bring stale packets to the current form and file Keeper receipts.

use super::render::{header, validate_packet};
use crate::feeder::{SlowKeeper, Transport};
use crate::keeper_policy::project_spec_gate::{
    card_scope, evaluate, git, spec_paths, store::Receipt, Tree,
};
use crate::runner::download::sha256_bytes;
use saphyr::{LoadableYamlNode, Yaml};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

const USAGE: &str = "usage: plangraph spec refresh --batch FILE [--repo DIR] [--ref REV]";
const REPAIR_USAGE: &str = "usage: plangraph spec repair --ref REV [--repo DIR] PROJECT:ID...";
const COUNTS_USAGE: &str = "usage: plangraph spec claimable-counts --keeper-url URL --json";
pub(crate) const ROUTE: &str = "spec_gate?fmt=json";

/// Rebuild a card from the scope rows of its tree.
fn card_from_tree(id: &str, project: &str, md: &str, tree: &str) -> Option<String> {
    let mut scope = BTreeMap::<&str, Vec<&str>>::from([("read", vec![]), ("write", vec![])]);
    for row in tree.lines().skip(1) {
        let mut columns = row.split('\t');
        if let (Some(path), Some(kind)) = (columns.next(), columns.next()) {
            if let Some(paths) = scope.get_mut(kind) {
                paths.push(path);
            }
        }
    }
    if scope["write"].is_empty() {
        return None;
    }
    let outcome = md
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with(['#', '-', '|']))
        .unwrap_or(id);
    let card = json!({"project":project,"cards":{(id):{"outcome":outcome,
        "read_set":scope["read"],"write_set":scope["write"],"exports":[],
        "check_cmd":"plangraph fast-checks"}}});
    serde_json::to_string_pretty(&card)
        .ok()
        .map(|text| text + "\n")
}

/// Rebuild the tree rows from the card's scope, linked to an entry point of the design.
fn tree_from_card(id: &str, md: &str, card: &str) -> Option<String> {
    let entry = md.lines().find_map(|line| {
        let (row, _) = line.strip_prefix("- E")?.split_once(". ")?;
        row.bytes().all(|byte| byte.is_ascii_digit()).then_some(row)
    })?;
    let documents = Yaml::load_from_str(card).ok()?;
    let facts = documents
        .first()?
        .as_mapping_get("cards")?
        .as_mapping_get(id)?;
    let mut tree = String::from("path\tdisposition\trequired\trow IDs\tlabel\n");
    for (field, kind) in [("write_set", "write"), ("read_set", "read")] {
        for path in facts
            .as_mapping_get(field)
            .and_then(Yaml::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(Yaml::as_str)
        {
            tree.push_str(&format!("{path}\t{kind}\tyes\tE{entry}\tpredicted\n"));
        }
    }
    Some(tree)
}

/// Set header lines, keeping every other byte of the Markdown design.
fn with_headers(id: &str, md: &str, fields: &[(&str, String)]) -> String {
    let mut lines: Vec<String> = md.lines().map(str::to_owned).collect();
    if !lines.first().is_some_and(|line| line.starts_with("# ")) {
        lines.splice(0..0, [format!("# {id}"), String::new()]);
    }
    let mut added = Vec::new();
    for (label, value) in fields {
        let prefix = format!("- {label}. ");
        let line = format!("{prefix}{value}");
        match lines.iter_mut().find(|line| line.starts_with(&prefix)) {
            Some(existing) => *existing = line,
            None => added.push(line),
        }
    }
    if !added.is_empty() {
        added.insert(0, String::new());
        lines.splice(1..1, added);
    }
    lines.join("\n") + "\n"
}

/// Render the current form of a packet with unchanged design, its base pinned to the tip.
/// A missing Markdown file, a vanished declared path or an unrecoverable scope is refused.
pub(crate) fn repair(tree: &Tree, id: &str, project: &str) -> Result<[String; 3], String> {
    let found = evaluate(tree, &format!("{project}:{id}"));
    let [md_path, card_path, tree_path] = spec_paths(id);
    let md = tree
        .text(&md_path)?
        .filter(|md| !md.trim().is_empty())
        .ok_or("needs_spec")?;
    if !found.missing.is_empty() {
        return Err(format!("declared paths vanished: {}", found.detail()));
    }
    let old_tree = tree.text(&tree_path)?;
    let card = match tree
        .text(&card_path)?
        .filter(|card| card_scope(card, id).is_some())
    {
        Some(card) => card,
        None => old_tree
            .as_deref()
            .and_then(|rows| card_from_tree(id, project, &md, rows))
            .ok_or("scope_unrecoverable: needs a reviewed spec change")?,
    };
    // The evaluator skips a card it cannot read, so the recovered scope is compared here.
    let scope = card_scope(&card, id).unwrap_or_default();
    let vanished = tree.vanished(found.base.as_deref(), &scope)?;
    if !vanished.is_empty() {
        return Err(format!("declared paths vanished: {}", vanished.join(", ")));
    }
    let render = |rows: String| {
        let mut fields = vec![
            ("base commit", tree.tip.clone()),
            ("card SHA-256", sha256_bytes(card.as_bytes())),
            ("tree SHA-256", sha256_bytes(rows.as_bytes())),
        ];
        if !header(&md, "plan_source")
            .is_ok_and(|source| source.split(' ').any(|word| word.len() == 64))
        {
            let digest = sha256_bytes(md.as_bytes());
            fields.push(("plan_source", format!("{md_path} SHA-256 {digest}")));
        }
        if header(&md, "evidence_after_deploy").is_err() {
            fields.push((
                "evidence_after_deploy",
                "Open design point: name the live evidence.".into(),
            ));
        }
        let spec = with_headers(id, &md, &fields);
        validate_packet(id, Some(project), &spec, &card, &rows)
            .map(drop)
            .map(|()| [spec, card.clone(), rows])
    };
    // Kept rows go first; rebuilt ones replace rows of an old form.
    old_tree.and_then(|rows| render(rows).ok()).map_or_else(
        || render(tree_from_card(id, &md, &card).ok_or("tree cannot be rebuilt")?),
        Ok,
    )
}

/// Whether the file of `repo` still is the preimage the receipt names.
fn matches_preimage(repo: &Path, path: &str, preimage: Option<&str>) -> Result<bool, String> {
    let current = if repo.join(path).exists() {
        // Git resolves the path inside `repo` itself.
        let oid = git(repo, &["hash-object", "--", path])?.1;
        Some(String::from_utf8_lossy(&oid).trim().to_owned())
    } else {
        None
    };
    Ok(current.as_deref() == preimage)
}

/// Write one repaired file only over its preimage.
fn apply(repo: &Path, path: &str, preimage: Option<&str>, content: &str) -> Result<bool, String> {
    if !matches_preimage(repo, path, preimage)? {
        return Ok(false);
    }
    crate::atomic::write(&repo.join(path), content.as_bytes())
        .map_err(|error| format!("{path}: {error}"))?;
    Ok(true)
}

/// Refresh one leased key; the answer names what the caller still has to do.
fn refresh_key(
    keeper: &dyn Transport,
    destination: Option<&Path>,
    tree: &Tree,
    run: &str,
    key: &str,
) -> Result<Value, String> {
    let (project, id) = super::key_parts(key)?;
    keeper.call(ROUTE, Some(json!({"op":"lease","run":run,"keys":[key]})))?;
    let found = evaluate(tree, key);
    if found.code == Some("spec_gate_unavailable") {
        return Err(found.detail());
    }
    if found.code.is_none() {
        return Ok(json!({"key":key,"status":"current"}));
    }
    let files = match repair(tree, id, project) {
        Ok(files) => files,
        Err(reason) => {
            let status = if reason == "needs_spec" {
                "needs_spec"
            } else {
                "changed_design"
            };
            return Ok(json!({"key":key,"status":status,"detail":reason}));
        }
    };
    let receipt = Receipt {
        key: key.into(),
        run: run.into(),
        tip: tree.tip.clone(),
        slots: found.slots.clone(),
    };
    let receipt = json!({"op":"receipt","receipt":receipt});
    // Keeper keeps each receipt, so one repeat settles a lost response.
    keeper
        .call(ROUTE, Some(receipt.clone()))
        .or_else(|_| keeper.call(ROUTE, Some(receipt)))?;
    let preimages = [&found.slots.md, &found.slots.card, &found.slots.tree];
    let mut patch = Vec::new();
    for ((path, content), preimage) in spec_paths(id).iter().zip(&files).zip(preimages) {
        let applied = match destination {
            Some(repo) => apply(repo, path, preimage.as_deref(), content)?,
            None => false,
        };
        patch.push(json!({"path":path,"applied":applied,"content":content}));
    }
    Ok(json!({"key":key,"status":"receipt","patch":patch}))
}

/// Run one refresh for the keys no other active run covers, reading `rev` of `repo`. Only a
/// `destination` checkout receives the repaired files; a launch hands them to its writer.
pub(crate) fn refresh(
    keeper: &dyn Transport,
    repo: &Path,
    rev: &str,
    keys: &[String],
    destination: Option<&Path>,
) -> Result<Value, String> {
    let started = Instant::now();
    if let Some(branch) = rev.strip_prefix("origin/") {
        let fetched = git(repo, &["fetch", "--quiet", "--no-tags", "origin", branch])?;
        if fetched.0 != Some(0) {
            return Err(format!("cannot fetch {rev}"));
        }
    }
    let tree = Tree::read(repo, rev)?;
    let reserved = keeper.call(ROUTE, Some(json!({"op":"reserve","keys":keys})))?;
    let run = reserved["run"]
        .as_str()
        .ok_or("Keeper reserved no refresh run")?;
    let results: Vec<Value> = reserved["owned"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|key| {
            refresh_key(keeper, destination, &tree, run, key)
                .unwrap_or_else(|error| json!({"key":key,"status":"failed","detail":error}))
        })
        .collect();
    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    keeper.call_cleanup(ROUTE, Some(json!({"op":"release","run":run})))?;
    Ok(
        json!({"run":run,"tip":tree.tip,"elapsed_ms":elapsed,"joined":reserved["joined"],
             "results":results}),
    )
}

/// Read the batch file: a JSON array of keys or `{"keys":[...]}`.
fn batch_keys(path: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("batch file: {error}"))?;
    let mut batch: Value =
        serde_json::from_str(&text).map_err(|error| format!("batch file: {error}"))?;
    if batch.is_object() {
        batch = batch["keys"].take();
    }
    let keys: Vec<String> =
        serde_json::from_value(batch).map_err(|_| "batch file must list item keys")?;
    for key in &keys {
        super::key_parts(key)?;
    }
    Ok(keys)
}

/// The `spec refresh` command.
pub(super) fn run(env: &BTreeMap<String, String>, args: &[String]) -> Result<Value, String> {
    let (mut batch, mut repo, mut rev) = (None, ".", "origin/main");
    for pair in args.chunks(2) {
        match pair {
            [flag, value] if flag == "--batch" => batch = Some(value.as_str()),
            [flag, value] if flag == "--repo" => repo = value,
            [flag, value] if flag == "--ref" => rev = value,
            _ => return Err(USAGE.into()),
        }
    }
    let keys = batch_keys(batch.ok_or(USAGE)?)?;
    let keeper = SlowKeeper {
        env,
        max_time_secs: 30,
    };
    let repo = Path::new(repo);
    refresh(&keeper, repo, rev, &keys, Some(repo))
}

/// The `spec repair` command: render the packet a refresh receipted at `REV` into a checkout.
pub(super) fn run_repair(args: &[String]) -> Result<Value, String> {
    let (mut repo, mut rev, mut keys) = (".", None, Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--repo" => repo = args.next().ok_or(REPAIR_USAGE)?,
            "--ref" => rev = Some(args.next().ok_or(REPAIR_USAGE)?),
            key => keys.push(key),
        }
    }
    let (Some(rev), false) = (rev, keys.is_empty()) else {
        return Err(REPAIR_USAGE.into());
    };
    let repo = Path::new(repo);
    let tree = Tree::read(repo, rev)?;
    // Every preimage is checked before the first write, so a refusal leaves the checkout as is.
    let mut writes = Vec::new();
    for key in keys {
        let (project, id) = super::key_parts(key)?;
        let slots = tree.slots(id);
        let preimages = [slots.md, slots.card, slots.tree];
        let files = repair(&tree, id, project)?;
        for ((path, content), preimage) in spec_paths(id).into_iter().zip(files).zip(preimages) {
            let done = std::fs::read_to_string(repo.join(&path)).is_ok_and(|text| text == content);
            if !done && !matches_preimage(repo, &path, preimage.as_deref())? {
                return Err(format!("{path}: differs from {rev}; not overwritten"));
            }
            writes.push((path, content, done));
        }
    }
    let mut written = Vec::new();
    for (path, content, done) in writes {
        if !done {
            crate::atomic::write(&repo.join(&path), content.as_bytes())
                .map_err(|error| format!("{path}: {error}"))?;
        }
        written.push(path);
    }
    Ok(json!({ "written": written }))
}

/// The read-only `spec claimable-counts` command, aimed at an authorized Keeper copy.
pub(super) fn counts(env: &BTreeMap<String, String>, args: &[String]) -> Result<Value, String> {
    let [flag, url, json_flag] = args else {
        return Err(COUNTS_USAGE.into());
    };
    if flag != "--keeper-url" || json_flag != "--json" {
        return Err(COUNTS_USAGE.into());
    }
    let mut env = env.clone();
    env.insert("PG_URL".into(), url.clone());
    let keeper = SlowKeeper {
        env: &env,
        max_time_secs: 600,
    };
    keeper.call(ROUTE, Some(json!({"op":"counts"})))
}
