use super::fixture::Fixture;
use crate::keeper_policy::refresh_preview::daemon::test_support::{
    interpreter_for, start_daemon_without_serving,
};
use serde_json::json;

/// The legacy identity reports membership and apply grants independently.
#[test]
fn project_access_reports_legacy_rights_without_granting_direct_edit() {
    let Some(py) = interpreter_for(
        module_path!(),
        "project_access_reports_legacy_rights_without_granting_direct_edit",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    fixture
        .call("grant_apply", "router", &[json!("lead"), json!("else")])
        .unwrap();
    let who = fixture.call("whoami", "lead", &[]).unwrap();
    assert_eq!(who["name"], "lead");
    assert_eq!(who["role"], "l1");
    assert_eq!(who["projects"], json!(["demo"]));
    assert!(who["family"].is_null());
    assert_eq!(who["legacy_read_mode"], "route_policy");
    assert_eq!(
        who["project_rights"],
        json!([
            {"project":"demo","rights":["claim","define_edit","read"],"provenance":"legacy"},
            {"project":"else","rights":["batch_apply","read"],"provenance":"legacy"}
        ])
    );
    let definition = |project| {
        json!([{"project":project,"id":"OTHER","kind":"goal","title":"Lamp",
        "done_criteria":"The lamp lights.","description":"Why: dark.\nHow: light it."}])
    };
    fixture
        .call("create_items", "lead", &[definition("demo")])
        .unwrap();
    fixture
        .call("create_items", "router", &[definition("else")])
        .unwrap();
    fixture
        .call(
            "edit_definition",
            "lead",
            &[json!("demo:OTHER"), json!({"title":"Changed"})],
        )
        .unwrap();
    assert_eq!(fixture.show("demo:OTHER")["title"], "Changed");
    let claim = fixture
        .call("claim", "lead", &[json!("else:OTHER")])
        .unwrap_err();
    assert_eq!(claim, "forbidden: missing claim for project else");
    let denied = fixture
        .call(
            "edit_definition",
            "lead",
            &[json!("else:OTHER"), json!({"title":"Changed"})],
        )
        .unwrap_err();
    assert_eq!(denied, "forbidden: missing define_edit for project else");
    assert_eq!(fixture.show("else:OTHER")["title"], "Lamp");

    super::super::project_access::install_text(&py).unwrap();
    for (name, home, rights) in [
        ("worker", "else", json!(["claim", "read"])),
        ("reader", "demo", json!(["read"])),
    ] {
        fixture.sql(&format!(
            "INSERT INTO principals(name,role,projects,active)
            VALUES('{name}','{name}','[\"{home}\"]',1)"
        ));
        let who = fixture.call("whoami", name, &[]).unwrap();
        assert_eq!(
            who["project_rights"],
            json!([
                {"project":"demo","rights":["read"],"provenance":"legacy"},
                {"project":"else","rights":if name == "worker" { rights } else { json!(["read"]) },"provenance":"legacy"}
            ])
        );
        let rendered = py
            .module("plangraph.keeper.fmt")
            .unwrap()
            .method("whoami_text", &[&py.json(&who).unwrap()])
            .unwrap();
        let rendered = py.decode(&rendered).unwrap();
        assert!(rendered.starts_with(&format!("{name} | role {name} | projects {home}")));
        assert!(rendered.ends_with(if name == "worker" {
            "\ndemo: read\nelse: claim, read"
        } else {
            "\ndemo: read\nelse: read"
        }));
    }
    fixture.sql("UPDATE items SET state='claimed', claimed_by='worker' WHERE key='demo:LAMPS'");
    let denied = fixture
        .call(
            "edit_definition",
            "worker",
            &[json!("demo:LAMPS"), json!({"depends_on":["demo:GOAL"]})],
        )
        .unwrap_err();
    assert_eq!(denied, "forbidden: missing project membership for demo");
    fixture
        .store
        .set("_grant_projects", &super::fixture::lost_call(&py))
        .unwrap();
    assert_eq!(
        fixture.call("whoami", "lead", &[]).unwrap_err(),
        "ConnectionLost: statement"
    );
}

/// Intake cannot enter ordinary item creation, including a mixed definition batch.
#[test]
fn project_access_request_kind_refusal_keeps_a_mixed_batch_unchanged() {
    let Some(py) = interpreter_for(
        module_path!(),
        "project_access_request_kind_refusal_keeps_a_mixed_batch_unchanged",
    ) else {
        return;
    };
    let fixture = Fixture::unbound(&py);
    start_daemon_without_serving(&py);
    let before = fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events");
    let refused = fixture.call("create_items", "router", &[json!([
        {"project":"demo","id":"ORDINARY","title":"Lamp","done_criteria":"It lights.","description":"Why: dark.\nHow: repair it."},
        {"project":"demo","id":"INTAKE","kind":"request","title":"Intake","done_criteria":"Handled.","description":"Why: dark.\nHow: review it."}
    ])]).unwrap_err();
    assert!(
        refused.starts_with("validation:") && refused.contains("kind 'request'"),
        "{refused}"
    );
    assert_eq!(
        fixture.text_of("SELECT CAST(COUNT(*) AS TEXT) FROM events"),
        before
    );
    assert_eq!(
        fixture.text_of(
            "SELECT CAST(COUNT(*) AS TEXT) FROM items WHERE key IN ('demo:INTAKE','demo:ORDINARY')"
        ),
        "0"
    );
}
