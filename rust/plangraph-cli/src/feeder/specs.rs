//! Spec admission: a feeder writer gets the write set of the item's spec card as its files.
use super::Task;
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
    let bare = spec_stem(key).expect("write_set validated the key");
    let text =
        read_spec(repo, &bare).map_err(|_| "no_spec: specification missing or unreadable")?;
    if item["review_tier"] == "high" && has_open_points(repo, &bare, &text) {
        return Err("tier_high_open_question".into());
    }
    Ok(files)
}

/// Whether the Keeper tier or the item's specification calls for high writer effort.
pub(super) fn needs_high_effort(repo: &Path, item: &Task) -> bool {
    item.fields.get("review_tier").and_then(Value::as_str) == Some("high")
        || spec_stem(&item.key).is_some_and(|bare| {
            read_spec(repo, &bare).is_ok_and(|text| has_open_points(repo, &bare, &text))
        })
}

/// Use the same open-point rules for writer effort and high-tier admission.
fn has_open_points(repo: &Path, bare: &str, text: &str) -> bool {
    has_open_question(text) || has_open_approval(repo, bare)
}

/// Read the Markdown half of the spec packet from the selected checkout.
fn read_spec(repo: &Path, bare: &str) -> std::io::Result<String> {
    std::fs::read_to_string(repo.join("docs/specs").join(format!("{bare}.md")))
}

/// Use the normalized bare item ID as a file stem only after validating the qualified key.
pub(super) fn spec_stem(key: &str) -> Option<String> {
    if !valid_item_key(key) {
        return None;
    }
    normalize_item_key(key)
        .split_once(':')
        .map(|(_, bare)| bare.to_owned())
}

/// Whether a whole answer is `none`, with at most list marks, emphasis and a final period.
pub(super) fn says_none(answer: &str) -> bool {
    let answer = answer.trim_matches(|c: char| c.is_whitespace() || "-*_.".contains(c));
    answer.eq_ignore_ascii_case("none")
}

/// Whether an `Open questions`, `Open points` or `Questions` section holds anything but `none`,
/// under its own heading or under one of its subsections.
pub(super) fn has_open_question(spec: &str) -> bool {
    let mut scan = OpenQuestions::default();
    for line in spec.lines() {
        let title = line.trim_start_matches('#');
        let depth = line.len() - title.len();
        if depth == 0 || !(title.is_empty() || title.starts_with(char::is_whitespace)) {
            scan.text(line);
        } else if scan.heading(depth, title, false) {
            return true;
        }
    }
    scan.held()
}

/// Whether a heading title opens an `Open questions`, `Open points` or `Questions` section.
pub(super) fn is_question_title(title: &str) -> bool {
    let title = title.trim_start().to_ascii_lowercase();
    ["open question", "open point", "question"]
        .iter()
        .any(|heading| title.starts_with(heading))
}

/// Evaluate question sections using headings and answer text supplied by the caller.
#[derive(Default)]
pub(super) struct OpenQuestions<'a> {
    section: Option<usize>,
    answer: Vec<&'a str>,
    bare_list_title: bool,
}

impl<'a> OpenQuestions<'a> {
    /// Collect a nonblank answer line while an open-question section is active.
    pub(super) fn text(&mut self, line: &'a str) {
        let text = line.trim_start_matches(['-', '*', ' ']).trim();
        if self.section.is_some() && !text.is_empty() {
            self.answer.push(text);
        }
    }

    /// Check the preceding answer before advancing to the next heading.
    pub(super) fn heading(&mut self, depth: usize, title: &str, list: bool) -> bool {
        if self.held() {
            return true;
        }
        self.answer.clear();
        let subsection = self.section.is_some_and(|open| depth > open);
        self.bare_list_title = subsection && list && !title.trim().is_empty() && !says_none(title);
        if !subsection {
            self.section = is_question_title(title).then_some(depth);
        }
        false
    }

    /// A question section is open and nothing has answered it yet.
    pub(super) fn open_and_empty(&self) -> bool {
        self.section.is_some() && self.answer.is_empty()
    }

    /// A list subsection title can supply the question when its body is empty.
    pub(super) fn held(&self) -> bool {
        if self.answer.is_empty() {
            self.bare_list_title
        } else {
            !says_none(&self.answer.join(" "))
        }
    }
}

/// Whether the typed spec card still lists an approval: `spec_facts.open_approvals` renders as
/// the design's open points. A card that cannot be read again, or another shape, counts.
fn has_open_approval(repo: &Path, bare: &str) -> bool {
    let path = repo.join("docs/specs").join(format!("{bare}.card.yaml"));
    let Ok(text) = std::fs::read_to_string(path) else {
        return true;
    };
    let Ok(card) = pg_worker_core::test_postgres::parse_card(&text) else {
        return true;
    };
    open_approvals(&card)
}

/// Whether the decoded card still records unanswered approvals.
pub(super) fn open_approvals(card: &saphyr::Yaml<'_>) -> bool {
    let approvals = card
        .as_mapping_get("spec_facts")
        .and_then(|facts| facts.as_mapping_get("open_approvals"));
    approvals.is_some_and(|approvals| {
        !approvals.is_null()
            && approvals.as_sequence().is_none_or(|rows| {
                rows.iter()
                    .any(|row| row.as_str().is_none_or(|row| !says_none(row)))
            })
    })
}

/// Read the write set of the YAML spec card for this qualified key.
pub(super) fn write_set(repo: &Path, key: &str) -> Result<Option<Vec<String>>, String> {
    let bare = spec_stem(key).ok_or("no_spec: item key cannot name a spec card")?;
    let path = repo.join("docs/specs").join(format!("{bare}.card.yaml"));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("no_spec: spec card unreadable: {e}")),
    };
    let card = pg_worker_core::test_postgres::parse_card(&text)
        .map_err(|reason| format!("no_spec: {reason}"))?;
    card_write_set(&card, &bare).map(Some)
}

/// Read the same normalized files from a card pinned by a trial pick.
pub(super) fn card_write_set(card: &saphyr::Yaml<'_>, bare: &str) -> Result<Vec<String>, String> {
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
        .collect()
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
        (
            "## Open questions\n\n### Retry policy\n\nShould it retry?\n",
            true,
        ),
        ("## Open questions\n\n### Retry policy\n\nNone.\n", false),
        (
            "## Open questions\n\n### A\n\nNone.\n\n### B\n\nWhich one?\n",
            true,
        ),
        (
            "## Open questions\n\nNone.\n## Scope\n### Parts\nTwo files.\n",
            false,
        ),
        ("## Open questions\n\n- **None.**\n\n---\n## Next\n", false),
        // `none` counts only as the whole answer.
        (
            "## Open questions\n\nNone of the options is approved. Which one?\n",
            true,
        ),
        ("## Open questions\n\nNone.\nWhich order?\n", true),
        (
            "## Open points for design approval\n\nThe imported design recorded none. A new boundary is added.\n",
            true,
        ),
        ("## Open questions\n\n#12 is not settled.\n", true),
        // A nested heading leaves the outer section open until one of its own level.
        (
            "## Open questions\n\n### Questions about retries\n\nNone.\n\n### Rollout\n\nWhich host first?\n",
            true,
        ),
    ] {
        std::fs::write(specs.join("A.md"), text).unwrap();
        assert!(admit("standard").is_ok(), "{text}");
        assert_eq!(admit("high").is_err(), open, "{text}");
    }
}

/// Open approvals of a typed specification card are open points, whatever its text says.
#[cfg(test)]
#[test]
fn an_open_approval_in_the_card_holds_a_tier_high_item() {
    let repo = tempfile::tempdir().unwrap();
    let specs = repo.path().join("docs/specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(specs.join("A.md"), "# A\n\n- spec format. typed-facts\n").unwrap();
    for (approvals, open) in [
        (
            json!(["Confirm the replacement check.", "Confirm the report."]),
            true,
        ),
        (json!([]), false),
        (json!(["None."]), false),
        (
            json!(["None of the rollout options is approved. Which one?"]),
            true,
        ),
        (json!("Confirm the replacement check."), true),
    ] {
        let card = json!({"cards":{"A":{"write_set":["src/a.rs"]}},
            "spec_facts":{"open_approvals":approvals}});
        std::fs::write(specs.join("A.card.yaml"), card.to_string()).unwrap();
        let admit = |tier: &str| admission(repo.path(), &json!({"key":"one:A","review_tier":tier}));
        assert!(admit("standard").is_ok(), "{card}");
        assert_eq!(admit("high").is_err(), open, "{card}");
    }
}
