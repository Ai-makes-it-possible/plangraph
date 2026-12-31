//! Validate and mask the allowlisted fields crossing the inventory boundary.
use pg_worker_core::resource_history::harness::{Page, MAX_RECORDS, SOURCE};
use serde_json::Value;

/// Admit only the bounded, validated page received from a remote host.
pub(crate) fn transfer(to: &mut Value, from: &Value) {
    if let Some(page) = Page::read(&from[SOURCE]) {
        to[SOURCE] = serde_json::to_value(page).expect("session pages serialize");
    }
}

/// Suppress private values without altering the numeric measurements or stable digest.
pub(crate) fn mask(
    host: &mut Value,
    mask_text: &impl Fn(&str) -> String,
    mask_item: &impl Fn(&str) -> String,
) {
    let Some(page) = host.get_mut(SOURCE) else {
        return;
    };
    for row in page
        .get_mut("records")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .take(MAX_RECORDS)
    {
        for (key, mask) in [
            ("branch", mask_text as &dyn Fn(&str) -> String),
            ("model", mask_text),
            ("item", mask_item),
        ] {
            if row[key].as_str().is_some_and(|text| mask(text) != text) {
                row[key] = Value::Null;
            }
        }
    }
    // Stored or mixed-version pages can reach masking without going through transfer.
    *page = Page::read(page).map_or(Value::Null, |mut page| {
        for row in &mut page.records {
            if row
                .branch
                .as_deref()
                .is_some_and(|tag| mask_text(tag) != tag)
            {
                row.branch = None;
            }
        }
        serde_json::to_value(page).expect("session pages serialize")
    });
}

/// The final wire pass keeps configured model and item masks on otherwise valid rows.
#[cfg(test)]
#[test]
fn harness_wire_preserves_configured_label_masking() {
    use pg_worker_core::{private_words::PrivateWords, resource_history::harness::branch_tag};

    let mut host = serde_json::json!({(SOURCE):{"complete":true,"records":[{
        "id":"0123456701234567","branch":"codex/batch-sync/fixture/area/tree",
        "model":"anthropic/claude-sonnet-5","item":"fixture:ITEM","role":"implement"
    }]}});
    let hidden = |_: &str| "[redacted]".to_owned();
    mask(&mut host, &hidden, &hidden);
    let row = &host[SOURCE]["records"][0];
    assert!(row["branch"].is_null() && row["model"].is_null() && row["item"].is_null());
    assert_eq!(row["role"], "implement");

    let fixture = tempfile::tempdir().unwrap();
    let words = fixture.path().join("words.txt");
    let raw = "codex/batch-sync/fixture/area/tree";
    let tag = branch_tag(raw).unwrap();
    let secret_shaped = format!("codex/batch-{}", "0123456789abcdef".repeat(4));
    std::fs::write(&words, &tag).unwrap();
    let words = PrivateWords::read(&words).unwrap();
    assert_eq!(words.mask(raw), raw);
    assert_ne!(words.mask(&secret_shaped), secret_shaped);
    let apply = |text: &str| words.mask(text);
    for branch in [raw, &tag, &secret_shaped] {
        let mut host = serde_json::json!({(SOURCE):{"complete":true,"records":[{
            "id":"0123456701234567","branch":branch,"model":"anthropic/claude-sonnet-5",
            "item":"fixture:ITEM","role":"implement"
        }]}});
        mask(&mut host, &apply, &apply);
        let row = &host[SOURCE]["records"][0];
        assert!(row["branch"].is_null());
        assert_eq!(row["model"], "anthropic/claude-sonnet-5");
        assert_eq!(row["item"], "fixture:ITEM");
        assert_eq!(row["role"], "implement");
    }
}
