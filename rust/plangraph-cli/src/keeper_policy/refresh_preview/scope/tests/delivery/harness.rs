//! Run Keeper's authenticated frozen close pass over one fixture repository.
use super::{json, Object, Python};
use serde_json::Value;
use std::path::Path;

pub(super) struct Harness<'py> {
    pub(super) py: &'py Python,
    pub(super) store: Object<'py>,
    pub(super) server: Object<'py>,
    pub(super) handler: Object<'py>,
    pub(super) fresh: Object<'py>,
    pub(super) closed: Object<'py>,
    pub(super) none: Object<'py>,
    git: Object<'py>,
    refresh: Object<'py>,
    principal: Object<'py>,
    candidates: Object<'py>,
    watched: bool,
}

impl<'py> Harness<'py> {
    /// Build a daemon-bound Store for `repos`, with every unrelated gate stubbed.
    pub(super) fn new(py: &'py Python, repo: &Path, repos: &Value, watched: bool) -> Self {
        let paths = repos
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, settings)| (name.clone(), settings["path"].clone()))
            .collect::<serde_json::Map<_, _>>();
        let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
        let stub = |value: &Object<'py>| mock.call(&[], &[("return_value", value)]).unwrap();
        let builtins = py.module("builtins").unwrap();
        let none = builtins.attr("None").unwrap();
        let no = builtins.attr("False").unwrap();
        let git = py
            .module("plangraph.keeper.evidence_git")
            .unwrap()
            .method("GitAdapter", &[&py.json(&paths).unwrap()])
            .unwrap();
        let ctx = py.dict().unwrap();
        ctx.method("__setitem__", &[&py.text("git").unwrap(), &git])
            .unwrap();
        let store = py
            .module("plangraph.keeper.store")
            .unwrap()
            .attr("Store")
            .unwrap()
            .call(&[&mock.call(&[], &[]).unwrap()], &[("ctx", &ctx)])
            .unwrap();
        let candidates = mock.call(&[], &[]).unwrap();
        let fresh = mock.call(&[], &[]).unwrap();
        store.set("_auto_merge_candidates", &candidates).unwrap();
        store.set("_get_or_refuse", &fresh).unwrap();
        let closed = stub(&py.json(&json!({"state":"done"})).unwrap());
        for (name, value) in [
            ("_check_principal", stub(&none)),
            ("_assert_unlocked", stub(&none)),
            ("_audit", stub(&none)),
            ("_card_requires_non_anthropic_seats", stub(&no)),
            ("_close_pending_reasons", builtins.attr("dict").unwrap()),
            ("_warm_landings", stub(&none)),
            ("_evidence", stub(&py.json(&json!([])).unwrap())),
            ("_landing_floor", stub(&none)),
            ("_deploy_pending_result", stub(&none)),
            ("_deploy_pending", stub(&py.json(&json!([])).unwrap())),
            (
                "_landing_evidence",
                stub(&py.json(&json!({"flags":{}})).unwrap()),
            ),
            ("_land_merged", closed.owned()),
        ] {
            store.set(name, &value).unwrap();
        }
        let server = py
            .module("types")
            .unwrap()
            .attr("SimpleNamespace")
            .unwrap()
            .call(&[], &[("store", &store)])
            .unwrap();
        let config = py
            .module("plangraph.keeper.config")
            .unwrap()
            .method(
                "Config",
                &[
                    &py.json(&json!({ "repos": repos })).unwrap(),
                    &py.text(repo.to_str().unwrap()).unwrap(),
                ],
            )
            .unwrap();
        server.set("config", &config).unwrap();
        let refresh = py
            .module("plangraph.keeper.api_routes")
            .unwrap()
            .method("MergeRefresh", &[&server])
            .unwrap();
        server.set("merge_refresh", &refresh).unwrap();
        py.daemon_ready(&py.dict().unwrap())
            .unwrap()
            .call(&[&server], &[])
            .unwrap();
        let class = py
            .module("plangraph.keeper.api")
            .unwrap()
            .attr("KeeperHandler")
            .unwrap();
        let handler = builtins
            .attr("object")
            .unwrap()
            .method("__new__", &[&class])
            .unwrap();
        handler.set("server", &server).unwrap();
        let principal = py
            .module("plangraph.keeper.auth")
            .unwrap()
            .method(
                "Principal",
                &[
                    &py.text("system").unwrap(),
                    &py.text("system").unwrap(),
                    &py.json(&json!([])).unwrap(),
                    &none,
                ],
            )
            .unwrap();
        Self {
            py,
            store,
            server,
            handler,
            fresh,
            closed,
            none,
            git,
            refresh,
            principal,
            candidates,
            watched,
        }
    }

    /// Warm the pinned index for the open rows and run one close pass over them.
    pub(super) fn pass(&self, items: &[Value], apply: bool) -> Value {
        let py = self.py;
        let project = py.text(items[0]["project"].as_str().unwrap()).unwrap();
        let live = items
            .iter()
            .filter(|item| item["state"] == "open")
            .collect::<Vec<_>>();
        self.candidates
            .set("return_value", &py.json(&live).unwrap())
            .unwrap();
        let rows = items
            .iter()
            .map(|item| (item["key"].as_str().unwrap(), item))
            .collect::<std::collections::BTreeMap<_, _>>();
        self.fresh
            .set(
                "side_effect",
                &py.json(&rows).unwrap().attr("__getitem__").unwrap(),
            )
            .unwrap();
        self.store
            .set("_deploy_inputs", &py.json(&rows).unwrap())
            .unwrap();
        let active = live
            .iter()
            .map(|item| [&item["key"], &item["project"]])
            .collect::<Vec<_>>();
        let index = py
            .module("plangraph.keeper.context_sources")
            .unwrap()
            .method("work_index", &[&self.git, &project])
            .unwrap();
        let warmed = py.dict().unwrap();
        warmed.method("__setitem__", &[&project, &index]).unwrap();
        self.store.set("_warmed", &warmed).unwrap();
        for field in ["_deploy_warm", "_lanes"] {
            self.store.set(field, &py.dict().unwrap()).unwrap();
        }
        super::super::super::super::observations::warm(
            py,
            &self.store,
            &self.git,
            &project,
            &index,
            &py.json(&active).unwrap(),
            &py.dict().unwrap(),
        )
        .unwrap();
        self.refresh
            .set("state", &py.text("ready").unwrap())
            .unwrap();
        self.refresh
            .set("expires_at", &py.int(i64::MAX).unwrap())
            .unwrap();
        self.handler
            .method(
                "_write",
                &[
                    &py.text("close_merged_auto").unwrap(),
                    &py.json(&json!({"apply":apply,"watch":self.watched}))
                        .unwrap(),
                    &self.principal,
                ],
            )
            .unwrap()
            .decode_json()
            .unwrap()
    }
}
