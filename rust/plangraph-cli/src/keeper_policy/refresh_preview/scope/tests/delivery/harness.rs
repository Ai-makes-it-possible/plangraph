//! Run Keeper's authenticated frozen close pass over one fixture repository.
use super::{json, Object, Python};
use serde_json::Value;
use std::path::Path;

pub(in crate::keeper_policy::refresh_preview) struct Harness<'py> {
    pub(in crate::keeper_policy::refresh_preview) py: &'py Python,
    pub(in crate::keeper_policy::refresh_preview) store: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) server: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) handler: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) fresh: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) closed: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) none: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) git: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) refresh: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) principal: Object<'py>,
    pub(in crate::keeper_policy::refresh_preview) candidates: Object<'py>,
    /// The pass is the hourly watch report.
    pub(in crate::keeper_policy::refresh_preview) watched: bool,
}

impl<'py> Harness<'py> {
    /// Build a daemon-bound Store for `repos`, with every unrelated gate stubbed.
    pub(in crate::keeper_policy::refresh_preview) fn new(
        py: &'py Python,
        repo: &Path,
        repos: &Value,
        watched: bool,
    ) -> Self {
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

    /// Serve the rows of `items` to the pass and give back the open ones.
    fn bind_rows<'a>(&self, items: &'a [Value]) -> Vec<&'a Value> {
        let py = self.py;
        let live = items
            .iter()
            .filter(|item| item["state"] != "done")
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
        for field in ["_deploy_warm", "_lanes"] {
            self.store.set(field, &py.dict().unwrap()).unwrap();
        }
        live
    }

    /// Pin the index and row lookups for the unfinished rows of `items`.
    pub(in crate::keeper_policy::refresh_preview) fn warm(&self, items: &[Value]) {
        let py = self.py;
        let project = py.text(items[0]["project"].as_str().unwrap()).unwrap();
        let active = self
            .bind_rows(items)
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
    }

    /// Warm the pinned index for the open rows and run one close pass over them.
    pub(in crate::keeper_policy::refresh_preview) fn pass(
        &self,
        items: &[Value],
        apply: bool,
    ) -> Value {
        self.pass_after(items, apply, || ())
    }

    /// The same pass, with something happening between the warm index and the close.
    pub(in crate::keeper_policy::refresh_preview) fn pass_after(
        &self,
        items: &[Value],
        apply: bool,
        between: impl FnOnce(),
    ) -> Value {
        self.warm(items);
        between();
        self.close(apply)
    }

    /// Let the Keeper's own scan read every repository, then run one close pass.
    pub(in crate::keeper_policy::refresh_preview) fn pass_scanned(
        &self,
        items: &[Value],
        apply: bool,
    ) -> Value {
        let py = self.py;
        let active = self
            .bind_rows(items)
            .iter()
            .map(|item| [&item["key"], &item["project"]])
            .collect::<Vec<_>>();
        crate::keeper_policy::refresh_preview::scan::warm_scan(
            py,
            &self.store,
            &py.json(&active).unwrap(),
        )
        .unwrap();
        self.close(apply)
    }

    /// Run one close pass over the scan that the store holds.
    fn close(&self, apply: bool) -> Value {
        let py = self.py;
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
