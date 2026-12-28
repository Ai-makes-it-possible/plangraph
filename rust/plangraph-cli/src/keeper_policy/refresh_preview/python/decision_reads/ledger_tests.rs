use super::*;

#[test]
/// Use one authority lookup across project projections and keep the newest applicable proof.
fn premise_inputs_share_authority_without_sharing_project_effects() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;

    let Some(py) = interpreter_for(
        module_path!(),
        "premise_inputs_share_authority_without_sharing_project_effects",
    ) else {
        return;
    };
    let protected = "| D-11 | other | withdraws D-10 | router | |";
    let foreign = "| D-12 | demo | withdraws D-10 | fixture | |";
    let rows = json!({
        "D-10":["| D-10 | demo | premise | fixture | |"],
        "D-11":[protected], "D-12":[foreign],
        "D-90":["| D-90 | other | WITHDRAWN by D-120 | fixture | |"],
        "D-100":["| D-100 | other | withdraws D-90 | fixture | |"]
    });
    let scopes = json!([{"id":"D-12","line":foreign,"project":"demo","projects":["demo"]}]);
    let book = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .method("_build_book", &[&py.json(&rows).unwrap()])
        .unwrap();
    let inputs = py
        .json(&json!({
            "graph": [{}, {}],
            "clock": {"last":{}, "marks":[], "seqs":[], "carried":{}, "notes":{}, "reconfirmed":{}}
        }))
        .unwrap();
    inputs
        .method("__setitem__", &[&py.text("book").unwrap(), &book])
        .unwrap();
    let mock = py.module("unittest.mock").unwrap();
    let reader = mock.method("MagicMock", &[]).unwrap();
    let conn = reader
        .attr("__enter__")
        .unwrap()
        .attr("return_value")
        .unwrap();
    let cursor = conn.attr("execute").unwrap().attr("return_value").unwrap();
    cursor
        .attr("fetchone")
        .unwrap()
        .set(
            "return_value",
            &py.arguments(&[&py.text(&scopes.to_string()).unwrap()])
                .unwrap(),
        )
        .unwrap();
    let open = mock
        .attr("Mock")
        .unwrap()
        .call(&[], &[("return_value", &reader)])
        .unwrap();
    py.module("plangraph.keeper.db")
        .unwrap()
        .set("read_transaction", &open)
        .unwrap();
    let config = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[
                ("db", &py.text("fixture").unwrap()),
                ("db_options", &py.dict().unwrap()),
            ],
        )
        .unwrap();
    config
        .set(
            "_data",
            &py.json(&json!({"decision_source":"keeper"})).unwrap(),
        )
        .unwrap();
    install(&py, &config).unwrap();
    let class = py
        .module("plangraph.keeper.store_context")
        .unwrap()
        .attr("ContextMixin")
        .unwrap();
    let owner = class.call(&[], &[]).unwrap();
    let adapter = py
        .module("plangraph.keeper.evidence_decisions")
        .unwrap()
        .attr("DecisionsAdapter")
        .unwrap()
        .call(&[&py.text("unused").unwrap()], &[])
        .unwrap();
    let empty = py.dict().unwrap();
    for (method, value) in [("_adapter", &adapter), ("_reasons", &empty)] {
        let callable = mock
            .attr("Mock")
            .unwrap()
            .call(&[], &[("return_value", value)])
            .unwrap();
        owner.set(method, &callable).unwrap();
    }
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    for (project, newest, foreign) in [("demo", "D-12", false), ("other", "D-11", true)] {
        let item = py
            .json(&json!({
                "key":format!("{project}:ITEM"), "project":project, "title":"Use D-10 and D-90"
            }))
            .unwrap();
        let context: Value = owner
            .attr("_task_context")
            .unwrap()
            .call(
                &[&item, &empty],
                &[("inputs", &inputs), ("activity", &empty), ("git", &no)],
            )
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(
            context["superseded_premises"],
            json!({"D-10":newest,"D-90":"D-120"})
        );
        let projection =
            premise_projection(&py, &config, &inputs, &py.text(project).unwrap()).unwrap();
        let scoped = projection
            .tuple_at(0)
            .unwrap()
            .method("__getitem__", &[&py.text("book").unwrap()])
            .unwrap();
        let retired: Value = scoped
            .method("__getitem__", &[&py.text("superseded").unwrap()])
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(retired["D-10"], newest);
        assert_eq!(retired["D-90"], "D-120");
        let excluded: Value = projection.tuple_at(1).unwrap().decode_json().unwrap();
        assert_eq!(excluded.get("D-12").is_some(), foreign);
    }
    assert_eq!(
        open.attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap(),
        1
    );

    cursor
        .attr("fetchone")
        .unwrap()
        .set(
            "return_value",
            &py.arguments(&[&py.text("[]").unwrap()]).unwrap(),
        )
        .unwrap();
    open.method("reset_mock", &[]).unwrap();
    let inputs = py.dict().unwrap();
    for _ in 0..2 {
        let scopes: Value = premise_scopes(&py, &config, &inputs)
            .unwrap()
            .decode_json()
            .unwrap();
        assert_eq!(scopes, json!([]));
    }
    open.method("assert_called_once", &[]).unwrap();
}
