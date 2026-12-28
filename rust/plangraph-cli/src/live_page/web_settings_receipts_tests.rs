use super::*;
use switch::{receivers, AGENTS};

/// New and retained inventories share the receipt projection even if no new release can switch.
#[test]
fn web_settings_receipts_are_filtered_on_new_and_retained_releases() {
    let site = receivers();
    site.write("scrub-words", "fixture-private-word\n");
    pg_worker_core::executable_test_support::write_executable(
        site.path("bin/pg-spawnd"),
        "#!/bin/sh\ncat \"$HOME/.local/state/plangraph/agents-view.json\"\n",
    );
    let secret_hex = "7e".repeat(32);
    let inventory = serde_json::json!({"hosts":[{
        "host":"example",
        "settings_loads":[{
            "file":"hosts.json","host":"example","at":1,"interval_seconds":300,
            "digest":secret_hex,"unexpected":"fixture-unlisted-value",
            "values":[
                {"key":["public_repos"],"value":"example"},
                {"key":["public_repos"],"value":"fixture-private-word"},
                {"key":["hosts","example","state_dir"],"value":"fixture-hidden-value"}
            ]
        }]
    }]});
    let expected = serde_json::json!([{
        "file":"hosts.json","host":"example","at":1,"interval_seconds":300,
        "values":[{"key":["public_repos"],"value":"example"}]
    }]);
    let check = |bytes: &str| {
        let data: serde_json::Value = serde_json::from_str(bytes).unwrap();
        assert_eq!(data["hosts"][0]["settings_loads"], expected);
        assert!(!bytes.contains(&secret_hex));
    };
    site.write(AGENTS, &inventory.to_string());
    assert_eq!(site.publish("one"), 0);
    check(&site.served("agents.json").unwrap());

    let current = site.cfg.out.join("site/current/agents.json");
    let kept = site.cfg.out.join("site/releases/kept");
    fs::create_dir(&kept).unwrap();
    let old = kept.join("agents.json");
    for copy in [&current, &old] {
        fs::write(copy, inventory.to_string()).unwrap();
    }
    let fail = || publish(&site.cfg, &site.web(), &site.path("absent.html"), &|_| true);
    assert_eq!(fail(), 1);
    for copy in [&current, &old] {
        check(&fs::read_to_string(copy).unwrap());
    }

    fs::remove_file(site.path("scrub-words")).unwrap();
    assert_eq!(fail(), 1);
    for copy in [&current, &old] {
        let text = fs::read_to_string(copy).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({"hosts":[{"host":"example"}]})
        );
    }
    assert_eq!(site.served("settings.json"), None);
}
