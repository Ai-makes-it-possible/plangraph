//! Verify and pin the landed spec packet for a feeder pick.

use super::super::specs;
use super::Tick;
use crate::spec::prerequisite_git::{Inventory, Source};
use pg_worker_core::run::chain_record_pick::{content_digest, Spec};
use pyo3::{prelude::*, types::PyList};
use serde_json::{json, Value};
use std::{path::Path, time::Instant};

/// Require the Keeper card and pin the complete packet to the locally landed revision.
pub(super) fn for_item(
    tick: &Tick<'_>,
    row: &Value,
    files: &[String],
    end: Instant,
) -> Result<(Inventory, Spec), &'static str> {
    let key = row["key"].as_str().ok_or("item_changed")?;
    let query: String = url::form_urlencoded::byte_serialize(key.as_bytes()).collect();
    let card = tick
        .keeper
        .call_before(
            &format!("show?fmt=json&pick_card=1&key={query}"),
            None,
            Some(end),
        )
        .map_err(|error| {
            if error.contains("http=404 error=not_found msg=no card for ") {
                "item_card_missing"
            } else {
                "item_risk_unreadable"
            }
        })?;
    let tags = card["risk_tags"]
        .as_array()
        .filter(|_| card["key"] == key)
        .ok_or("item_risk_unreadable")?;
    let source = Source {
        repo: tick.repo.into(),
        reference: "refs/remotes/origin/main".into(),
    };
    let commit = source.tip().map_err(|_| "spec_not_on_main")?;
    let tree = Inventory::read(tick.repo, &commit, end).map_err(|_| "spec_not_on_main")?;
    let spec = pin(tick.repo, &tree, commit, row, files, tags)?;
    Ok((tree, spec))
}

/// Verify the admitted spec matches the landed packet before sealing its contents.
fn pin(
    repo: &Path,
    tree: &Inventory,
    commit: String,
    row: &Value,
    files: &[String],
    risk_tags: &[Value],
) -> Result<Spec, &'static str> {
    let stem = row["key"]
        .as_str()
        .and_then(specs::spec_stem)
        .ok_or("item_changed")?;
    let project = row["project"].as_str().ok_or("item_changed")?;
    if row["key"]
        .as_str()
        .and_then(|key| key.split_once(':'))
        .map(|(owner, _)| owner)
        != Some(project)
    {
        return Err("item_changed");
    }
    let [spec, tsv, card] = tree.packet_blobs(&stem).map_err(|_| "spec_not_on_main")?;
    crate::spec::validate_packet(&stem, Some(project), &spec, &tsv, &card, false)
        .map_err(|_| "spec_packet_invalid")?;
    let path = format!("docs/specs/{stem}.md");
    let card_path = format!("docs/specs/{stem}.card.yaml");
    for (relative, landed) in [(&path, &spec), (&card_path, &card)] {
        if !matches_landed(&repo.join(relative), landed) {
            return Err("spec_not_on_main");
        }
    }
    let parsed = pg_worker_core::test_postgres::parse_card(&card).map_err(|_| "item_changed")?;
    let headings = spec
        .lines()
        .map(|line| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if spaces <= 3 {
                &line[spaces..]
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if specs::has_open_question(&headings)
        || specs::has_open_question(&with_setext_headings(&headings))
        || specs::open_approvals(&parsed)
    {
        return Err("waits_for_owner");
    }
    if specs::card_write_set(&parsed, &stem).map_err(|_| "item_changed")? != files {
        return Err("item_changed");
    }
    let entry = parsed
        .as_mapping_get("cards")
        .and_then(|cards| cards.as_mapping_get(&stem))
        .ok_or("item_changed")?;
    let card_tags = entry
        .as_mapping_get("risk_tags")
        .map(|tags| tags.as_sequence().ok_or("item_risk_unreadable"))
        .transpose()?;
    let tags = card_tags
        .into_iter()
        .flatten()
        .map(saphyr::Yaml::as_str)
        .chain(risk_tags.iter().map(Value::as_str));
    for tag in tags {
        check_risk(tag.ok_or("item_risk_unreadable")?)?;
    }
    check_paths(repo, tree, files)?;
    let digest = content_digest(json!({(path.clone()):spec, (card_path):card,
        (format!("docs/specs/{stem}.tree.tsv")):tsv}));
    Ok(Spec {
        path,
        digest,
        commit,
    })
}

/// Require a regular checkout file with exactly the bytes pinned on main.
fn matches_landed(path: &Path, landed: &str) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && std::fs::read_to_string(path).is_ok_and(|content| content == landed)
}

/// Feed Setext headings through the feeder's existing question and answer rules.
fn with_setext_headings(spec: &str) -> String {
    let mut lines = spec.lines().peekable();
    let mut normalized = String::with_capacity(spec.len());
    while let Some(line) = lines.next() {
        if !line.is_empty() && !line.starts_with([' ', '\t', '#', '>', '`', '~']) {
            if let Some(marker) = lines.peek().map(|line| line.trim_end()).filter(|marker| {
                marker.starts_with(['-', '='])
                    && marker.bytes().all(|byte| byte == marker.as_bytes()[0])
            }) {
                normalized.push_str(if marker.starts_with('=') { "# " } else { "## " });
                lines.next();
            }
        }
        normalized.push_str(line);
        normalized.push('\n');
    }
    normalized
}

/// Hold the owner-sensitive categories the trial may never take automatically.
fn check_risk(tag: &str) -> Result<(), &'static str> {
    match tag {
        "secret" | "secrets" | "credentials" => Err("touches_secrets"),
        "auth" | "authz" | "access" | "public-contract" => Err("touches_access"),
        "network" | "firewall" => Err("touches_network"),
        "permission" | "permissions" | "sudoers" => Err("touches_permissions"),
        "money" | "live-step" | "migration" => Err("waits_for_owner"),
        _ => Ok(()),
    }
}

/// Apply the planner's shared path policy plus the trial's extra access and operations boundaries.
fn check_paths(repo: &Path, tree: &Inventory, files: &[String]) -> Result<(), &'static str> {
    let checkout = repo.join("src");
    let local = checkout.join("plangraph").is_dir();
    if local {
        for relative in [
            "src/plangraph/routing_support/risk.py",
            "src/plangraph/config/improve_protected_paths.json",
        ] {
            let landed = tree
                .file(Path::new(relative))
                .map_err(|_| "pick_risk_classifier_unavailable")?;
            if !matches_landed(&repo.join(relative), &landed) {
                return Err("pick_risk_classifier_unavailable");
            }
        }
    }
    let (tags, high_risk) = Python::attach(|py| -> PyResult<_> {
        let sys = py.import("sys")?;
        let paths = sys.getattr("path")?.cast_into::<PyList>()?;
        if local {
            paths.insert(0, checkout.to_string_lossy().as_ref())?;
        }
        let bytecode = sys.getattr("dont_write_bytecode")?;
        sys.setattr("dont_write_bytecode", true)?;
        let classified = (|| -> PyResult<_> {
            let policy = py.import("plangraph.routing_support.risk")?;
            let tags = policy
                .call_method1("propose_risk_tags", (files.to_vec(),))?
                .extract::<Vec<String>>()?;
            let high = policy.getattr("is_high_risk_path")?;
            for file in files {
                if high.call1((file,))?.extract::<bool>()? {
                    return Ok((tags, true));
                }
            }
            Ok((tags, false))
        })();
        sys.setattr("dont_write_bytecode", bytecode)?;
        if local {
            paths.del_item(0)?;
        }
        classified
    })
    .map_err(|_| "pick_risk_classifier_unavailable")?;
    for tag in &tags {
        check_risk(tag)?;
    }
    for path in files {
        for token in path
            .to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
        {
            if matches!(
                token,
                "authz"
                    | "access"
                    | "network"
                    | "firewall"
                    | "permission"
                    | "permissions"
                    | "sudoers"
            ) {
                check_risk(token)?;
            }
        }
    }
    if high_risk {
        return Err("waits_for_owner");
    }
    Ok(())
}
