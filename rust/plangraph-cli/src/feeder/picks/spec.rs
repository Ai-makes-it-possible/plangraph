//! Verify and pin the landed spec packet for a feeder pick.

use super::super::specs;
use super::Tick;
use crate::spec::prerequisite_git::{Inventory, Source};
use pg_worker_core::run::chain_record_pick::{content_digest, Spec};
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock, time::Instant};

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
    check_paths(files, end)?;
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
    if specs::has_open_question(&question_blocks(&spec)) || specs::open_approvals(&parsed) {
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

/// Normalize block headings once while keeping fenced and indented code out of heading recognition.
fn question_blocks(spec: &str) -> String {
    let mut output = String::with_capacity(spec.len());
    let mut paragraph = Vec::new();
    let mut fence = None;
    let flush = |output: &mut String, paragraph: &mut Vec<&str>| {
        for line in paragraph.drain(..) {
            output.push_str(line);
            output.push('\n');
        }
    };
    for raw in spec.lines().chain([""]) {
        let line = raw.trim_start_matches(' ');
        let indented = raw.len() - line.len() >= 4 || line.starts_with('\t');
        let marker = line.as_bytes().first().copied();
        let width = marker
            .filter(|&byte| matches!(byte, b'`' | b'~' | b'=' | b'-'))
            .map_or(0, |byte| {
                line.bytes().take_while(|&next| next == byte).count()
            });
        let rest = &line[width..];
        if let Some((delimiter, minimum)) = fence {
            if !indented && marker == delimiter && width >= minimum && rest.trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if !indented
            && width >= 3
            && matches!(marker, Some(b'`' | b'~'))
            && (marker == Some(b'~') || !rest.contains('`'))
        {
            flush(&mut output, &mut paragraph);
            output.push_str("code block\n");
            fence = Some((marker, width));
        } else if !indented
            && !paragraph.is_empty()
            && matches!(marker, Some(b'=' | b'-'))
            && rest.trim().is_empty()
        {
            output.push_str(if marker == Some(b'=') { "# " } else { "## " });
            output.push_str(&paragraph.join(" "));
            output.push('\n');
            paragraph.clear();
        } else if indented
            || line.is_empty()
            || line.starts_with(['#', '>'])
            || ["- ", "+ ", "* "]
                .iter()
                .any(|&prefix| line.starts_with(prefix))
        {
            flush(&mut output, &mut paragraph);
            output.push_str(if indented && !line.trim().is_empty() {
                "code block"
            } else {
                line
            });
            output.push('\n');
        } else {
            paragraph.push(line);
        }
    }
    output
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

static PATH_HOLDS: LazyLock<Option<regex::RegexSet>> = LazyLock::new(|| {
    let mut rules: Vec<String> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../src/plangraph/config/improve_protected_paths.json"
    )))
    .ok()?;
    rules.extend(
        [
            r"(?:^|/)src/plangraph/keeper/",
            r"(?:^|/)keeper[^/]*/(?:api|server|service)[^/]*$",
            r"(?:^|/)[^/]*gateway[^/]*(?:/|\.[a-z]+$)",
            r"(?:^|/)(?:deployment|deploy|deployments)/[^/]+$",
            r"(?:^|/)setup/[^/]+\.(?:sh|ps1|py|toml|ya?ml)$",
            r"(?:^|/)rust/plangraph-cli/src/setup_artifact[^/]*\.rs$",
            r"(?:^|/)(?:sandbox|privileged)[^/]*\.(?:py|rs|sh)$",
            r"(?:^|/)rust/(?:pg-jail/src/[^/]+|pg-spawnd/src/native_writer_sandbox[^/]*|worker-core/src/host_readiness[^/]*)\.rs$",
            r"(?:^|/)keeper/(?:[^/]+/)*(?:schema(?:\.[^./]*)?|engine[^/]*)$",
            r"(?:^|/)schema/(?:[^/]+/)*[^/]+\.sql$",
            r"(?:^|/)\.github/workflows/",
            r"(?:^|/)(?:(?:setup|bootstrap)(?:\.[^./]*)?|install[^/]*\.(?:ps1|sh))$",
            r"\.(?:service|socket|timer|target|mount|automount|path|slice|scope|swap)$",
        ]
        .map(str::to_owned),
    );
    regex::RegexSet::new(rules).ok()
});

/// Check the complete filename, including extensions, against the trial's owner boundaries.
fn check_paths(files: &[String], end: Instant) -> Result<(), &'static str> {
    for file in files {
        let spelling = file.trim().replace('\\', "/");
        let path = super::super::scope::normalized(&spelling)
            .ok_or("item_risk_unreadable")?
            .to_lowercase();
        for token in path.split(|c: char| !c.is_ascii_alphanumeric()) {
            check_risk(match token {
                "token" | "tokens" | "credential" | "crypto" => "secrets",
                "security" | "policy" => "auth",
                "deploy" | "live" | "systemd" | "migrations" => "live-step",
                _ => token,
            })?;
        }
        let rules = PATH_HOLDS
            .as_ref()
            .ok_or("pick_risk_classifier_unavailable")?;
        if rules.is_match(&path) {
            return Err("waits_for_owner");
        }
        if Instant::now() >= end {
            return Err("tick_budget");
        }
    }
    Ok(())
}
