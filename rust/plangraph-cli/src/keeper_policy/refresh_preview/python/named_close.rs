//! Bind exact Keeper reads to the named pass's private scan and committed views.
use super::{Object, Python, Result};
use crate::keeper_policy::refresh_preview::scope;
use serde_json::{json, Value};
use std::{cell::Cell, collections::BTreeMap};

pub(in super::super) const AUTHORITY: &str = "_native_named_close_authority";
pub(in super::super) const POLICY: &str = "_native_named_merge_only";

pub(in super::super) struct NamedPage<'a> {
    pub key: &'a str,
    pub expected: &'a Value,
    pub decision: Option<&'a str>,
    pub changed: Cell<bool>,
}

impl NamedPage<'_> {
    /// Compare the exact row with the one whose evidence was warmed.
    pub(in super::super) fn bind(&self, py: &Python, view: &Object<'_>) -> Result<()> {
        let row = view.method("_item", &[&py.text(self.key)?])?;
        let rows = py.module("builtins")?.method("list", &[])?;
        let unchanged = &row.decode_json::<Value>()? == self.expected;
        self.changed.set(!unchanged);
        if unchanged && self.decision.is_some() {
            view.set(POLICY, &py.text(self.key)?)?;
        }
        if unchanged {
            rows.method("append", &[&row])?;
        }
        scope::bind_rows(py, view, &rows)
    }

    /// Scope the pending-reason lookup and carry authority to transaction entry.
    pub(in super::super) fn bind_apply(&self, py: &Python, view: &Object<'_>) -> Result<()> {
        self.bind(py, view)?;
        let key = py.text(self.key)?;
        let conn = view.attr("conn")?;
        let row = conn.method("execute", &[
            &py.text("SELECT msg FROM audit_log WHERE key=? AND action='close_pending' ORDER BY id DESC LIMIT 1")?,
            &py.arguments(&[&key])?,
        ])?.method("fetchone", &[])?;
        let previous = py.dict()?;
        if row.truth()? {
            previous.method(
                "__setitem__",
                &[&key, &row.method("__getitem__", &[&py.text("msg")?])?],
            )?;
        }
        view.set("_close_pending_reasons", &py.select_page(&previous)?)?;
        view.set(AUTHORITY, &py.json(&(self.key, self.decision))?)
    }
}

type Rows = BTreeMap<String, Value>;

impl Python {
    /// Capture only the requested rows once, then detach the scan from its read transaction.
    pub(in super::super) fn named_snapshot<'py>(
        &'py self,
        server: &Object<'py>,
        refresh: &Object<'py>,
        keys: &[String],
    ) -> Result<(Rows, Rows)> {
        let yes = self.module("builtins")?.attr("True")?;
        let reader = server
            .attr("read_store")?
            .call(&[], &[("defer_audit", &yes)])?;
        let (scan, active, results, inputs, candidates) = self.with(&reader, |view| {
            let mut active = Rows::new();
            let mut results = Rows::new();
            let mut candidates = Vec::new();
            let inputs = self.dict()?;
            let states = view.attr("AUTO_STATES")?;
            for key in keys {
                let arg = self.text(key)?;
                let row = view.method("_item", &[&arg])?;
                let reason = if !row.truth()? {
                    "missing"
                } else if !scope::eligible(self, &row, &states, None)? {
                    "ineligible"
                } else {
                    let value: Value = row.decode_json()?;
                    let project = value["project"].as_str().ok_or("missing item project")?;
                    candidates.push((key.clone(), project.to_owned()));
                    inputs.method("__setitem__", &[&arg, &row])?;
                    active.insert(key.clone(), value);
                    continue;
                };
                results.insert(
                    key.clone(),
                    json!({"key":key,"action":"refused","reason":reason}),
                );
            }
            Ok((view, active, results, inputs, candidates))
        })?;
        if active.is_empty() {
            return Ok((active, results));
        }
        let none = self.module("builtins")?.attr("None")?;
        scan.set("conn", &none)?;
        let fields = scan.attr("__dict__")?;
        fields.method("pop", &[&self.text("_frozen_lanes")?, &none])?;
        for name in ["_landings", "_named_landings", "_deploy_warm"] {
            scan.set(name, &self.dict()?)?;
        }
        scan.set("_deploy_inputs", &inputs)?;
        refresh.set(
            "_read_candidates",
            &self.snapshot(&[&self.json(&candidates)?, &scan])?,
        )?;
        Ok((active, results))
    }
}
