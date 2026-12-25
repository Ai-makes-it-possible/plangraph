//! Exercise the writer card at the live launch boundary and in dry decisions.
mod feeder_support;

use feeder_support::*;
use plangraph_cli::feeder::{tick, with_spec_write_sets};
use serde_json::json;
use std::{fs, sync::Arc};

/// Both tick modes use native Codex with the highest effort among the admitted members.
#[test]
fn feeder_writer_route_selects_effort_from_the_admitted_batch() {
    let repo = pg_worker_core::git_test_support::main_checkout();
    let specs = repo.path().join("docs/specs");
    fs::create_dir_all(&specs).unwrap();
    let mut clear = item("ROUTE-1", 9, &["src/a.rs"]);
    clear["model"] = json!("claude");
    clear["effort"] = json!("xhigh");
    let mut tier_high = item("ROUTE-2", 8, &["src/a.rs"]);
    tier_high["review_tier"] = json!("high");
    let open_text = item("ROUTE-3", 7, &["src/a.rs"]);
    let open_card = item("ROUTE-4", 6, &["src/a.rs"]);
    for (key, text, approval) in [
        ("ROUTE-1", "## Open points\nNone", "[]"),
        ("ROUTE-2", "## Objective\nTest", "[]"),
        ("ROUTE-3", "## Open points\n- Resolve fixture", "[]"),
        ("ROUTE-4", "## Objective\nTest", "[Resolve fixture]"),
    ] {
        fs::write(specs.join(format!("{key}.md")), text).unwrap();
        fs::write(
            specs.join(format!("{key}.card.yaml")),
            format!("cards: {{ {key}: {{ write_set: [src/a.rs] }} }}\nspec_facts: {{ open_approvals: {approval} }}"),
        )
        .unwrap();
    }
    for (items, effort) in [
        (vec![clear.clone()], "medium"),
        (vec![tier_high.clone()], "high"),
        (vec![open_text], "high"),
        (vec![open_card], "high"),
        (vec![clear, tier_high], "high"),
    ] {
        let (ready, skipped) = with_spec_write_sets(&ready(items.clone()), repo.path());
        assert!(skipped.is_empty(), "{skipped:?}");
        for dry in [false, true] {
            let registry = Arc::default();
            let row = tick(
                &ready,
                &[],
                &facts("ws-build"),
                &policy(2),
                include_str!("../../../deploy/feeder/house-rules.md"),
                repo.path().to_str().unwrap(),
                "/reviews",
                dry,
                &mut Host::new(&registry, &items),
            );
            let registry = registry.lock().unwrap();
            let card = if dry {
                assert_eq!(row["decision"], "would_spawn", "{row}");
                assert!(registry.cards.is_empty());
                &row["card"]
            } else {
                assert_eq!(registry.cards.len(), 1, "{row}");
                &registry.cards[0]
            };
            assert_eq!(card["run_kind"], "native-codex");
            assert_eq!(card["model"], "gpt-6.2-sol");
            assert_eq!(card["effort"], effort);
            assert_eq!(card["item_key"], items[0]["key"]);
            if items.len() > 1 {
                let keys: Vec<_> = items.iter().map(|item| &item["key"]).collect();
                assert_eq!(card["item_keys"], json!(keys));
            }
            if dry {
                let brief = row["brief"].as_str().unwrap();
                assert!(brief.contains(&format!("Writer: codex/gpt-6.2-sol-{effort}")));
                assert!(!brief.contains("{{writer_trailer}}"));
            }
        }
    }
}

/// At or below the configured floor neither the claim nor the writer is started.
#[test]
fn feeder_writer_route_refuses_at_the_quota_floor() {
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let items = vec![item("ROUTE-1", 9, &["src/a.rs"])];
    let policy = policy(1);
    let mut facts = facts("ws-build");
    for remaining in [policy.quota_floor_percent, policy.quota_floor_percent - 1.0] {
        facts.quota_remaining_percent = Some(remaining);
        for dry in [false, true] {
            let registry = Arc::default();
            let row = tick(
                &ready(items.clone()),
                &[],
                &facts,
                &policy,
                "rules",
                checkout.path().to_str().unwrap(),
                "/reviews",
                dry,
                &mut Host::new(&registry, &items),
            );
            assert_eq!(row["decision"], "refused", "{row}");
            assert_eq!(row["reason"], "provider_quota", "{row}");
            assert_eq!(row["refusals"], json!(["provider_quota"]), "{row}");
            let registry = registry.lock().unwrap();
            assert!(registry.epochs.is_empty());
            assert!(registry.cards.is_empty());
        }
    }
}

/// A refused Codex start leaves the batch refused and sends no alternate start.
#[test]
fn feeder_writer_route_never_falls_back_after_a_start_refusal() {
    let checkout = pg_worker_core::git_test_support::main_checkout();
    let items = vec![item("ROUTE-1", 9, &["src/a.rs"])];
    let registry = Arc::default();
    let mut launch = Host::new(&registry, &items);
    launch.fail_start = true;
    let row = tick(
        &ready(items),
        &[],
        &facts("ws-build"),
        &policy(1),
        "rules",
        checkout.path().to_str().unwrap(),
        "/reviews",
        false,
        &mut launch,
    );
    assert_eq!(row["decision"], "refused", "{row}");
    assert_eq!(
        row["reason"],
        "spawn failed; claim released: spawner denied"
    );
    let registry = registry.lock().unwrap();
    assert!(registry.started.is_empty());
    assert_eq!(registry.cards.len(), 1);
    assert_eq!(registry.cards[0]["run_kind"], "native-codex");
    assert_eq!(registry.cards[0]["model"], "gpt-6.2-sol");
}
