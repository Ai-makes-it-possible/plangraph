//! Exercise pinned merge annotation through the installed claim reader.
use super::{git, Object, Python};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    MethodDef, Raw,
};
use serde_json::{json, Value};
use std::path::Path;

/// Compare the direct and indexed witnesses and count the display's exact merge lookup.
pub(super) fn exercise<'py>(py: &'py Python, namespace: &Object<'py>, repo: &Path) {
    let get = |key| {
        namespace
            .method("__getitem__", &[&py.text(key).unwrap()])
            .unwrap()
    };
    let sources = get("context_sources");
    let merge = sources.attr("_merge_of").unwrap();
    let mocks = py.module("unittest.mock").unwrap();
    let recorded = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("wraps", &merge)])
        .unwrap();
    let patch = mocks
        .attr("patch")
        .unwrap()
        .method(
            "object",
            &[&sources, &py.text("_merge_of").unwrap(), &recorded],
        )
        .unwrap();
    let no = py.module("builtins").unwrap().attr("False").unwrap();
    let context = get("context");
    let head = git(repo, &["rev-parse", "main"]);
    py.with(&patch, |_| {
        for (id, name, field) in [
            ("SPEC", "spec", "trailer_only"),
            ("MIXED", "mixed", "commits"),
            ("CODE", "code", "commits"),
            ("EARLIER", "earlier", "commits"),
        ] {
            let key = py.text(&format!("demo:{id}"))?;
            let project = py.text("demo")?;
            let item =
                py.json(&json!({"key":format!("demo:{id}"), "project":"demo", "state":"open"}))?;
            recorded.method("reset_mock", &[])?;
            let direct: Value = context.method("_work", &[&item, &no])?.decode_json()?;
            let indexed: Value = context
                .method(
                    "_indexed_delivery",
                    &[&get("indexes"), &key, &project, &get("book")],
                )?
                .decode_json()?;
            let expected = py.decode(&get(name))?;
            for work in [&direct, &indexed] {
                let witness = if field == "commits" {
                    &work[field][0]
                } else {
                    &work[field]
                };
                assert_eq!(witness["sha"], expected);
                assert_eq!(witness["subject"], "land work");
            }
            assert_eq!(direct[field], indexed[field]);
            recorded.method("assert_called_once", &[])?;
            let args = recorded.attr("call_args")?.attr("args")?;
            assert_eq!(py.decode(&args.tuple_at(2)?)?, head);
            assert_eq!(py.decode(&args.tuple_at(3)?)?, expected);
            if id == "CODE" {
                // The raw resolver returns the later merge even though CODE was on main before it.
                let candidate: Value = merge
                    .call(
                        &[
                            &args.tuple_at(0)?,
                            &args.tuple_at(1)?,
                            &args.tuple_at(2)?,
                            &args.tuple_at(3)?,
                        ],
                        &[],
                    )?
                    .decode_json()?;
                assert_eq!(candidate["sha"], head);
                assert!(direct["commits"][0].get("merge").is_none());
            }
            if id == "SPEC" {
                assert_eq!(direct["trailer_only"]["merge"]["sha"], head);
            }
        }
        Ok(())
    })
    .unwrap();
    let spec = py.decode(&get("spec")).unwrap();
    let failed_command = py
        .json(&json!([
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            spec,
            format!("{head}^1")
        ]))
        .unwrap();
    let payload = py
        .arguments(&[&sources.attr("_git").unwrap(), &failed_command])
        .unwrap();
    let fallback = py.scoped_callable(&UNAVAILABLE_ANCESTRY, &payload).unwrap();
    let injected = mocks
        .attr("Mock")
        .unwrap()
        .call(&[], &[("wraps", &fallback)])
        .unwrap();
    let patch = mocks
        .attr("patch")
        .unwrap()
        .method("object", &[&sources, &py.text("_git").unwrap(), &injected])
        .unwrap();
    py.with(&patch, |_| {
        let item = py.json(&json!({"key":"demo:SPEC", "project":"demo", "state":"open"}))?;
        let work: Value = context.method("_work", &[&item, &no])?.decode_json()?;
        assert_eq!(work["trailer_only"]["sha"], spec);
        assert_eq!(
            work["trailer_only"]["changed_paths"],
            json!(["docs-map.d/claim.map", "docs/specs/claim.md"])
        );
        assert!(work["trailer_only"].get("merge").is_none());
        let any = mocks.attr("ANY")?;
        injected.method("assert_any_call", &[&any, &any, &failed_command])?;
        Ok(())
    })
    .unwrap();
}

static UNAVAILABLE_ANCESTRY: MethodDef = method(c"unavailable_ancestry", unavailable_ancestry);

/// Fault only the final ancestry check and keep the real candidate and lane reads.
unsafe extern "C" fn unavailable_ancestry(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let command = args.tuple_at(2)?;
        if command.decode_json::<Vec<String>>()?
            == payload.tuple_at(1)?.decode_json::<Vec<String>>()?
        {
            let none = py.module("builtins")?.attr("None")?;
            return py.arguments(&[&none, &none]).map(Some);
        }
        payload
            .tuple_at(0)?
            .forward_preserving_error(&args, || Ok(()))
    })
}
