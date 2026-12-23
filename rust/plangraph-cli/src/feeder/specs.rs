//! Spec admission: a feeder writer gets the write set of the item's spec card as its files.
use pg_worker_core::run::record::{normalize_item_key, valid_item_key};
use serde_json::{json, Value};
use std::path::Path;

/// The ready list with only the items that have a specification (`docs/specs/<KEY>.md` in `repo`)
/// and a spec card (`<KEY>.card.yaml`) naming a write set, each with `files` set to that write set.
/// Every other item gets a skip row, so no writer is started without a text and an editable file
/// list. An item of review tier high with an open question in its specification is held too.
pub fn with_spec_write_sets(ready: &Value, repo: &Path) -> (Value, Vec<Value>) {
    let mut admitted = ready.clone();
    let mut skipped = Vec::new();
    if let Some(items) = admitted["items"].as_array_mut() {
        items.retain_mut(|item| match admission(repo, item) {
            Ok(files) => {
                item["files"] = json!(files);
                true
            }
            Err(reason) => {
                skipped.push(json!({"item_key":item["key"],"reason":reason}));
                false
            }
        });
    }
    (admitted, skipped)
}

/// The write set of an item a writer may be started for, or why it may not.
fn admission(repo: &Path, item: &Value) -> Result<Vec<String>, String> {
    let key = item["key"].as_str().unwrap_or("");
    let files = write_set(repo, key)?.ok_or("no_spec")?;
    let bare = normalize_item_key(key);
    let bare = bare.split_once(':').map_or("", |(_, bare)| bare);
    let text = std::fs::read_to_string(repo.join("docs/specs").join(format!("{bare}.md")))
        .map_err(|_| "no_spec: specification missing or unreadable")?;
    if item["review_tier"] == "high" && has_open_question(&text) {
        return Err("tier_high_open_question".into());
    }
    Ok(files)
}

/// Whether an `Open questions`, `Open points` or `Questions` section says anything but none.
fn has_open_question(spec: &str) -> bool {
    let mut first_line_due = false;
    spec.lines().any(|line| {
        if line.starts_with('#') {
            let title = line
                .trim_start_matches('#')
                .trim_start()
                .to_ascii_lowercase();
            first_line_due = ["open question", "open point", "question"]
                .iter()
                .any(|heading| title.starts_with(heading));
            return false;
        }
        let text = line
            .trim_start_matches(['-', '*', ' '])
            .to_ascii_lowercase();
        if !first_line_due || text.trim().is_empty() {
            return false;
        }
        first_line_due = false;
        !text.starts_with("none")
    })
}

/// Read the write set of the YAML spec card for this qualified key.
pub(super) fn write_set(repo: &Path, key: &str) -> Result<Option<Vec<String>>, String> {
    if !valid_item_key(key) {
        return Err("no_spec: item key cannot name a spec card".into());
    }
    let key = normalize_item_key(key);
    let (_, bare) = key
        .split_once(':')
        .expect("validated key contains a project");
    let path = repo.join("docs/specs").join(format!("{bare}.card.yaml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("no_spec: spec card unreadable: {e}")),
    };
    let card = pg_worker_core::test_postgres::parse_card(&text)
        .map_err(|reason| format!("no_spec: {reason}"))?;
    let entries = card
        .as_mapping_get("cards")
        .and_then(|cards| cards.as_mapping_get(bare))
        .and_then(|item| item.as_mapping_get("write_set"))
        .and_then(saphyr::Yaml::as_sequence)
        .filter(|files| !files.is_empty())
        .ok_or("no_spec: spec card names no write_set")?;
    entries
        .iter()
        .map(|file| {
            file.as_str()
                .and_then(super::scope::normalized)
                .map(std::borrow::Cow::into_owned)
                .ok_or_else(|| "no_spec: write_set has an invalid file".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// A card without a text is no specification; an open question holds only a tier high item.
/// Keep eligible work in order and record fixture refusals before forming a batch.
pub(super) fn filter_postgres(
    items: &mut Vec<Value>,
    skipped: &mut Vec<Value>,
    repo: &Path,
    host: &str,
) {
    use pg_worker_core::test_postgres::{local_status, Requirements, Status, UNAVAILABLE};
    if items.is_empty() {
        return;
    }
    let specs = Requirements::new(repo);
    let mut fixture = None;
    items.retain(|item| {
        let key = item["key"].as_str().expect("validated key");
        let (required, project) = match &specs {
            Ok(specs) => (specs.required(key), specs.repo()),
            Err(error) => (Err(*error), repo),
        };
        let reason = match required {
            Ok(true) => {
                let status = *fixture.get_or_insert_with(|| local_status(project));
                (status != Status::Present)
                    .then(|| format!("{UNAVAILABLE}: {host}: {}", status.label()))
            }
            Ok(false) => None,
            Err(error) => Some(format!("invalid fixture requirement: {error}")),
        };
        let Some(reason) = reason else { return true };
        skipped.push(json!({"item_key":key,"reason":reason}));
        false
    });
}

#[cfg(test)]
#[test]
fn a_missing_text_and_an_open_tier_high_question_hold_an_item() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("A.card.yaml"),
        r#"{"cards":{"A":{"write_set":["src/a.rs"]}}}"#,
    )
    .unwrap();
    let admit = |tier: &str| admission(repo.path(), &json!({"key":"one:A","review_tier":tier}));
    assert_eq!(
        admit("standard").unwrap_err(),
        "no_spec: specification missing or unreadable"
    );
    for (text, open) in [
        ("# A\n", false),
        ("## Open questions\n\nNone.\n## Next\n- Q1. later\n", false),
        ("## Open questions\n\n- none\n", false),
        ("## Open questions\n\n- Q1. Which order?\n", true),
        (
            "## Open points for design approval\n\n1. The bound.\n",
            true,
        ),
        ("### Open questions\nShould it retry?\n", true),
        (
            "## Questions\n\nProposals for the owner to confirm.\n",
            true,
        ),
        ("## Questions\n\nNone.\n", false),
    ] {
        std::fs::write(specs.join("A.md"), text).unwrap();
        assert!(admit("standard").is_ok(), "{text}");
        assert_eq!(admit("high").is_err(), open, "{text}");
    }
}
