use super::tests::{now, Fixture};
use serde_json::{json, Value};

/// A fresh recorded load can disagree with the installed file; a stale load only dates it.
#[test]
fn settings_loaded_reports_compare_values_and_date_stale_evidence() {
    let mut fixture = Fixture::new(
        r#"
schema = 1
[[source]]
file = "hosts.json"
installed = ".config/plangraph/hosts.json"
format = "json"
hosts = "every computer"
projects = "all"
setting = [
  { key = "public_repos", subject = "Computers", name = "Public repositories" },
]
"#,
    );
    fixture.home(
        ".config/plangraph/hosts.json",
        r#"{"public_repos":["example"]}"#,
    );
    let id = "hosts.json#public_repos";
    let rows = fixture.document();
    let unknown = &rows["settings"][0];
    assert_eq!(unknown["id"], id);
    assert_eq!(unknown["in_force"], "unknown");
    assert_eq!(unknown["reason"], "no running service reports this value");

    let mut report = json!({
        "file":"hosts.json","host":"elsewhere","at":now().timestamp() - 45,
        "interval_seconds":300,"digest":"a".repeat(64),
        "values":[{"key":["public_repos"],"value":"another"}]
    });
    let agents = |report: &Value| {
        json!({"hosts":[{"host":"elsewhere",
        "settings_loads":[report]}]})
        .to_string()
        .into_bytes()
    };
    fixture.agents = Some(agents(&report));
    let rows = fixture.document();
    assert_eq!(rows["settings"][0]["in_force"], "no");
    assert_eq!(rows["settings"][0]["running"], "another");
    assert_eq!(rows["settings"][0]["seen_on"], "elsewhere");

    report["at"] = json!(now().timestamp() - 301);
    fixture.agents = Some(agents(&report));
    let rows = fixture.document();
    assert_eq!(rows["settings"][0]["in_force"], "unknown");
    assert!(rows["settings"][0]["running"].is_null());
    assert!(rows["settings"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("301"));
    assert_eq!(rows["settings"][0]["answered_at"], "2030-01-02T11:54:59Z");
}
