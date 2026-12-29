//! What one launch hands to its writer: the status file, the card and the brief.
use super::*;
use std::{path::Path, sync::LazyLock};
use writer_order::Writer;

/// Read the current model ID from the Codex subscription entry in the shipped route catalog.
/// The one source of the native writer's model.
pub(super) fn writer_model() -> &'static str {
    static MODEL: LazyLock<String> = LazyLock::new(|| {
        let catalog: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../catalog/ai-registry.json"
        )))
        .expect("shipped route catalog is valid JSON");
        catalog["providers"]["cx"]["model_policy"]["current"]
            .as_str()
            .expect("shipped catalog names the current Codex model")
            .to_owned()
    });
    &MODEL
}

/// Create the native writer card for an individual item.
pub fn card(item: &Task, repo: &str, review_dir: &str, policy: &Policy) -> Value {
    spawn_card(std::slice::from_ref(item), repo, review_dir, policy)
}

/// The Writer trailer of a native card: exactly its model and effort.
fn native_trailer(card: &Value) -> String {
    let model = card["model"].as_str().expect("feeder card has a model");
    let effort = card["effort"].as_str().expect("feeder card has an effort");
    pg_worker_core::writer_families::spawner_writer_trailer(
        "codex",
        &format!("{model}-{effort}"),
        WRITER_LEG,
    )
}

/// Attribute both launch forms even when the route label names an older model.
#[test]
fn native_brief_writer_trailer_attributes_the_commit() {
    let native = native_trailer(&json!({"model":writer_model(),"effort":"high"}));
    let routed = Writer {
        model: "claude-sonnet-5-6".into(),
        leg: "claude-sonnet-5-6".into(),
        family: "anthropic".into(),
        harness: "claude".into(),
        effort: Some("high".into()),
    };
    let matching_route = routed.trailer();
    let older_route_label = Writer {
        leg: "claude-sonnet-5-5-high".into(),
        ..routed
    }
    .trailer();
    let sha = "a".repeat(40);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (trailer, family) in [
        (native, "openai"),
        (matching_route, "anthropic"),
        (older_route_label, "anthropic"),
    ] {
        let attribution = pg_worker_core::writer_families::delta_commit_families(
            std::slice::from_ref(&sha),
            &|| pg_worker_core::writer_families::python_command(Some(&source)),
            &|_| {
                Ok(
                    format!("{sha}\nparent\nFixture\nfixture@example.invalid\n{trailer}\0")
                        .into_bytes(),
                )
            },
        )
        .unwrap();
        assert_eq!(attribution.per_commit[0].1, [family.to_owned()].into());
    }
}

/// The status file of one launch, directly inside the review directory: the file-safe slug of
/// the first key, a digest of every raw key (so `FOO.BAR-1` and `FOO_BAR-1` differ) and the
/// first claim's epoch (so a retry of the same items differs). The card carries it as
/// `writer_status_path` (the native writer host records it) and the brief quotes the same path
/// as STATUS_FILE, so a run never reads or writes another run's DONE lines. A dry run has no
/// claim and uses epoch 0.
pub(super) fn status_path(items: &[Task], epoch: u64, reviews: &str) -> String {
    use sha2::{Digest, Sha256};
    let slug: String = items[0]
        .key
        .rsplit(':')
        .next()
        .unwrap_or("batch")
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut digest = Sha256::new();
    for item in items {
        digest.update(item.key.as_bytes());
        digest.update([0]);
    }
    let digest: String = digest.finalize()[..4]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let slug = if slug.is_empty() { "batch" } else { &slug };
    format!(
        "{}/status-{slug}-{digest}-e{epoch}/status.txt",
        reviews.trim_end_matches('/')
    )
}
/// The run name, and with it the lane, of a feeder batch: `feeder-<first item slug>`.
fn run_name(first_key: &str) -> String {
    let slug = first_key
        .rsplit(':')
        .next()
        .unwrap_or("batch")
        .to_ascii_lowercase();
    format!("feeder-{slug}")
}

/// The card and brief of one writer run for `items`: the plain item card for one item, the
/// first item's card with every key and the union of the files for a batch.
pub(super) fn batch_card(
    items: &[Task],
    repo: &str,
    reviews: &str,
    status: &str,
    policy: &Policy,
    host: &str,
) -> Value {
    let mut c = spawn_card(items, repo, reviews, policy);
    // The spawner checks the cap again under its own lock, against every writer on the computer.
    if let Some(cap) = super::writer_limit(host, policy) {
        c["writer_cap"] = json!(cap);
    }
    c["writer_status_path"] = json!(status);
    // The spawn's batch admission then looks for related work among started items only.
    c["review_dir"] = json!(std::path::Path::new(status).parent());
    // The native host pushes the accepted head with its receipt to this lane (nothing is pushed
    // without a target); the brief's run name and this ref name the same lane.
    c["push_ref"] = json!(format!("refs/heads/lane/{}", run_name(&items[0].key)));
    c
}

/// The spawn card and write set shared by feeder launches and batch proposals.
pub(super) fn spawn_card(items: &[Task], repo: &str, reviews: &str, policy: &Policy) -> Value {
    let effort = if items
        .iter()
        .any(|item| specs::needs_high_effort(Path::new(repo), item))
    {
        "high"
    } else {
        "medium"
    };
    let first = &items[0];
    let mut c = json!({"run_kind":WRITER_LEG, "model":writer_model(), "effort":effort,
        "effort_decision":"D-7758", "repo":repo, "item_key":first.key, "review_dir":reviews,
        "estimate_tokens":policy.estimate_tokens, "files":first.files});
    if items.len() > 1 {
        let mut files: Vec<&String> = items.iter().flat_map(|t| &t.files).collect();
        files.sort();
        files.dedup();
        c["files"] = json!(files);
        c["item_keys"] = json!(items.iter().map(|t| &t.key).collect::<Vec<_>>());
        if items.len() < super::batch_admission::MIN_ITEMS {
            c["batch_reason"] = json!("no-related-ready-item");
        }
    }
    c
}
/// Where one writer works and reports.
pub(super) struct Place<'a> {
    pub repo: &'a str,
    pub reviews: &'a str,
    pub status: &'a str,
    pub host: &'a str,
}
/// Bind the exact routed leg to the card and use that same identity in its instructions.
pub(super) fn launch_text(
    items: &[Task],
    place: &Place,
    policy: &Policy,
    rules: &str,
    writer: &Writer,
) -> (Value, String) {
    let Place {
        repo,
        reviews,
        status,
        host,
    } = *place;
    let mut card = batch_card(items, repo, reviews, status, policy, host);
    let native = native_trailer(&card);
    if writer.leg == WRITER_LEG {
        let rules = rules.replace("{{writer_trailer}}", &native);
        return (
            card,
            batch_brief(items, &rules, status, &native, &writer.family),
        );
    }
    let trailer = writer.trailer();
    let fields = card.as_object_mut().expect("spawn card is an object");
    for native_field in ["run_kind", "push_ref", "effort", "effort_decision"] {
        fields.remove(native_field);
    }
    fields.insert("model".into(), json!(writer.model));
    if let Some(effort) = &writer.effort {
        fields.insert("effort".into(), json!(effort));
    }
    card["feeder_writer_leg"] = json!(writer.leg);
    let rules = rules
        .replace("{{writer_trailer}}", &trailer)
        .replace(&native, &trailer)
        .replace("The native worker", "The writer")
        .replace("native worker", "writer");
    let assignment = items
        .iter()
        .map(|item| brief(item, &rules))
        .collect::<Vec<_>>()
        .join("\n");
    let instructions = format!(
        "Implement the assigned items in this worktree. Commit your changes and write your batch report to {status}. Review must exclude the {} writer family. Push nothing.\n\n{assignment}",
        writer.family
    );
    (card, instructions)
}

/// The shared batch writer input (`PLANGRAPH-BATCH-INPUT-V1`) that pg-spawnd renders into the
/// `# Items` and `# Run values` sections, so a batch gets the batch-writer skill. The native
/// worker enforces its own fast-check and review policy. `trailer` identifies the card's route.
fn batch_brief(items: &[Task], rules: &str, status: &str, trailer: &str, family: &str) -> String {
    if items.len() == 1 {
        return format!(
            "{}\nLane branch: lane/{} - the native worker pushes your accepted head there; commit on the run worktree's detached HEAD and push nothing yourself.\n",
            brief(&items[0], rules).trim_end(),
            run_name(&items[0].key)
        );
    }
    let named: Vec<Value> = items
        .iter()
        .map(|t| {
            let title = t.title.lines().next().unwrap_or("").trim();
            json!({"key":t.key, "title":if title.is_empty() { &t.key } else { title },
                "brief":brief(t, rules)})
        })
        .collect();
    let mut trailers: Vec<String> = items
        .iter()
        .map(|t| format!("Plan-Item: {}", t.key))
        .collect();
    trailers.push(trailer.into());
    trailers.push("Changelog: a changelog.d/<ITEM>.md fragment, or a Changelog: skip (<reason>) trailer on every commit without one".into());
    let input = json!({"items":named, "run":{
        "name":run_name(&items[0].key), "worktree":"the run worktree (the current directory)",
        "base":"origin/main at launch", "writer_family":family,
        "status_file":status,
        // The native host pushes the accepted head and its receipt itself: no writer push line.
        "push":false,
        "review_cmd":"the native worker starts the review of another family on the exact head",
        "review_wait_seconds":1800, "round_cap":8, "trailers":trailers}});
    format!("{}{input}", pg_worker_core::writer_batch_input::PREFIX)
}
