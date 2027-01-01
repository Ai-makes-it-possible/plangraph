use super::*;

#[test]
fn export_privacy_hides_receipts_and_failed_releases_preserve_inventories() {
    let mut site = Fixture::new();
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    site.write("scrub-words", "");
    let catalogue = |hidden| {
        format!(
            r#"schema = 1
[[source]]
file = "hosts.json"
format = "json"
installed = ".config/plangraph/hosts.json"
hosts = "all"
projects = "all"
setting = [{{ key = "hosts.*.caps.mem_floor_mb", subject = "Memory", name = "Floor", hidden = {hidden} }}]
"#
        )
    };
    let list = "private/render-tree/configuration/settings-page.toml";
    let receipt = serde_json::json!({"hosts":[{"host":"near"}],"settings_loads":{"near":[{
            "source":"writer_placement_v1","file":"hosts.json","host":"near","at":chrono::Utc::now().timestamp(),
            "values":[{"key":["hosts","near","caps","mem_floor_mb"],"value":7259}]
        }]
    }});
    let private = "home/.local/state/plangraph/agents-view.json";
    site.write(private, &receipt.to_string());
    site.write(
        "home/.config/plangraph/hosts.json",
        r#"{"self":"near","hosts":[{"id":"near","caps":{"mem_floor_mb":125}}]}"#,
    );

    site.write(list, &catalogue(false));
    assert_eq!(site.publish("one"), 0);
    let earlier = fs::canonicalize(site.cfg.out.join("site/current")).unwrap();
    let agents = site.served("agents.json").unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&agents).unwrap(),
        serde_json::json!({"hosts":[{"host":"near"}]})
    );
    assert!(!agents.contains("settings_loads"));
    assert!(!agents.contains("7259"));
    assert!(site
        .served("settings.json")
        .unwrap()
        .contains(r#""running":"7259""#));

    site.write(list, &catalogue(true));
    assert_eq!(site.publish("two"), 0);
    assert!(!site.served("settings.json").unwrap().contains("7259"));
    assert_eq!(site.served("agents.json").unwrap(), agents);

    // A leftover file in a retained release cannot trigger a rewrite during a failed render.
    let retained = earlier.join("agents.json");
    fs::write(&retained, receipt.to_string()).unwrap();
    let fail = publish(&site.cfg, &site.web(), &site.path("absent.html"), &|_| true);
    assert_eq!(fail, 1);
    assert_eq!(site.served("agents.json").unwrap(), agents);
    assert_eq!(fs::read_to_string(retained).unwrap(), receipt.to_string());
    assert_eq!(
        fs::read_to_string(site.path(private)).unwrap(),
        receipt.to_string()
    );
}

#[test]
fn malformed_inventory_output_has_its_own_publication_alert() {
    let mut site = Fixture::new();
    site.env.insert("PLANGRAPH_WEB_MAIN".into(), "old".into());
    site.write("home/.local/state/plangraph/agents-view.json", "{");
    assert_eq!(site.publish("one"), 0);
    assert!(site
        .alerts()
        .iter()
        .any(|line| line.contains("agents.json: left out, it is no JSON object")));
    site.write("home/spawnd-broken", "");
    assert_eq!(site.publish("two"), 0);
    assert!(site
        .alerts()
        .iter()
        .any(|line| line.contains("pg-spawnd agents-view --publish failed")));
}
