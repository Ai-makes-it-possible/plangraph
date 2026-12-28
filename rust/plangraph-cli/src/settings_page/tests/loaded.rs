use super::tests::{now, row, Fixture};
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

/// A host's report takes precedence for its own registry cap.
#[test]
fn settings_loaded_prefers_the_host_whose_cap_is_configured() {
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
  { key = "hosts.*.caps.max_writers", subject = "Places", name = "Writer cap for {1}", hosts = "{1}" },
]
"#,
    );
    fixture.set("PLANGRAPH_HOST_NAME", "publisher");
    fixture.home(
        ".config/plangraph/hosts.json",
        r#"{"hosts":[{"id":"remote","caps":{"max_writers":3}}]}"#,
    );
    let host = |host: &str, age: i64, value: &str| {
        json!({"host":host,"settings_loads":[{
            "file":"hosts.json","host":host,"at":now().timestamp()-age,
            "interval_seconds":300,"digest":"a".repeat(64),
            "values":[{"key":["hosts","remote","caps","max_writers"],"value":value}]
        }]})
    };
    fixture.agents = Some(
        json!({"hosts":[host("publisher", 5, "3"),host("remote", 10, "2")]})
            .to_string()
            .into_bytes(),
    );
    let rows = fixture.document();
    let row = row(&rows, "hosts.json#hosts.remote.caps.max_writers");
    assert_eq!(row["in_force"], "no", "{row}");
    assert_eq!(row["running"], "2");
    assert_eq!(row["seen_on"], "remote");
}

/// An old oversight observation cannot attest to a setting that the check never applies.
#[test]
fn settings_loaded_ignores_cleanup_limits_from_oversight_host_load() {
    let mut fixture = Fixture::new(
        r#"
schema = 1
[[source]]
file = "examples/site.toml.example"
installed = ".config/plangraph/site.toml"
format = "toml"
hosts = "this computer"
projects = "all"
setting = [
  { key = "lane_cleanup.max_deletes", subject = "Places", name = "Branches one cleanup run may delete" },
]
"#,
    );
    fixture.set("PLANGRAPH_HOST_NAME", "publisher");
    fixture.home(
        ".config/plangraph/site.toml",
        "[lane_cleanup]\nmax_deletes = 3\n",
    );
    fixture.home(
        ".local/state/plangraph/oversight/state/host.load.json",
        &json!({"last_run":now().timestamp(),"blind":0,"data":{"settings_loads":[{
            "file":"examples/site.toml.example","host":"publisher","at":now().timestamp(),
            "interval_seconds":300,"digest":"a".repeat(64),
            "values":[{"key":["lane_cleanup","max_deletes"],"value":"3"}]
        }]}})
        .to_string(),
    );
    let rows = fixture.document();
    let row = &rows["settings"][0];
    assert_eq!(row["value"], "3", "{row}");
    assert_eq!(row["in_force"], "unknown", "{row}");
    assert!(row["running"].is_null(), "{row}");
}
