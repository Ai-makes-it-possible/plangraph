use super::*;
use serde_json::{json, Value};

/// A switched release includes scoped dispositions and explicit totals for unfinished projects.
#[test]
fn the_release_publishes_deployment_progress_for_the_owner_and_reader() {
    let mut site = Fixture::new();
    site.seed();
    fs::remove_file(site.path("private/render-tree/ui/package-lock.json")).unwrap();
    site.write("groups.json", r#"{"schema":1,"groups":[]}"#);
    site.write(
        "readers.toml",
        "[readers]\nguest = [\"orchard\", \"meadow\"]\n",
    );
    site.env.insert(
        "PLANGRAPH_WEB_READERS".into(),
        site.path("readers.toml").display().to_string(),
    );
    let plan = json!({"items":[
        {"key":"orchard:A","project":"orchard","track":"PLAN","state":"done",
         "deployment":{"version":1,"disposition":"deployed","duties":[{"host":"fixture-duty"}]}},
        {"key":"orchard:B","project":"orchard","track":"NEXT","state":"open"},
        {"key":"orchard:A","project":"orchard","state":"unreadable"},
        {"key":"meadow:A","project":"meadow","track":"OLD","state":"done"},
        {"key":"meadow:A","project":"meadow","state":"claimed"},
        {"key":"garden:A","project":"garden","state":"done"},
    ]});
    site.write("staged.html", &format!("{SNAPSHOT}{plan}</script>"));
    assert_eq!(
        publish(&site.cfg, &site.web(), &site.path("staged.html"), &|_| true),
        0
    );

    let read = |name| serde_json::from_str::<Value>(&site.served(name).unwrap()).unwrap();
    let owner = read("plan.json");
    let reader = read("readers/guest/plan.json");
    let zero = json!({"done":0,"merged":0,"deployed":0,"nothing_to_deploy":0,"unknown":0});
    let deployed = json!({"done":1,"merged":0,"deployed":1,"nothing_to_deploy":0,"unknown":0});
    for plan in [&owner, &reader] {
        assert_eq!(plan["items"][0]["deployment_status"], "deployed");
        let progress = &plan["deployment_progress"];
        assert_eq!(progress["orchard"]["total"], deployed);
        assert_eq!(progress["orchard"]["phases"]["PLAN"], deployed);
        assert_eq!(progress["orchard"]["phases"]["NEXT"], zero);
        assert_eq!(progress["meadow"]["total"], zero);
        assert_eq!(progress["meadow"]["phases"]["no phase"], zero);
        assert!(progress["meadow"]["phases"].get("OLD").is_none());
    }
    assert_eq!(owner["deployment_progress"]["garden"]["total"]["done"], 1);
    assert!(reader["deployment_progress"].get("garden").is_none());
    assert!(reader["items"][0].get("deployment").is_none());
}
