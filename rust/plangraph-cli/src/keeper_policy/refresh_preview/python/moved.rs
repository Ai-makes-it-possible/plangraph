//! Judge each repository at its indexed commit when its default branch has moved on.
//! A moved repository stays readable, so it refuses no item of another one. Its own items
//! wait for the next pass, which indexes the new commits.
use super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::{merge_refresh::TIP_CHANGED, watch_report};
use serde_json::json;

static HOLD: MethodDef = method(c"native_hold_moved", hold);
static CLOSE: MethodDef = method(c"native_close_moved", close);
static WATCH: MethodDef = method(c"native_watch_unread", watch);
static PINNED: MethodDef = method(c"native_pinned_moved", pinned);
static DECIDE: MethodDef = method(c"native_decide_moved", decide);

/// The instance fields a held close overrides and then puts back.
const HELD: [&str; 4] = [
    "_warm",
    "_merge_scan_errors",
    "_moved_projects",
    "_moved_preview",
];

impl Python {
    /// Wrap the close pass, the close of one item and the steps of the watched report once,
    /// around whatever other gate already wraps them.
    pub(super) fn bind_moved_gates(&self) -> Result<()> {
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        for (module, class, name, callback) in [
            ("store_close", "CloseMixin", "_close_merged_auto", &HOLD),
            ("store_waiver", "WaiverMixin", "_auto_close_one", &CLOSE),
            (
                "store_support",
                "SupportMixin",
                "_watch_merged_open",
                &WATCH,
            ),
            ("store_close", "CloseMixin", "_deploy_scan_current", &PINNED),
            (
                "store_context",
                "ContextMixin",
                "_add_decision_reconcile_rows",
                &DECIDE,
            ),
        ] {
            let class = self
                .module(&format!("plangraph.keeper.{module}"))?
                .attr(class)?;
            // Its own mark, not the shape of the method: the deployment gate wraps one too.
            let mark = format!("_native_moved{name}");
            if !class
                .attr("__dict__")?
                .method("__contains__", &[&self.text(&mark)?])?
                .truth()?
            {
                let gate = self.scoped_callable(callback, &class.attr(name)?)?;
                class.set(name, &descriptor.call(&[&gate], &[])?)?;
                class.set(&mark, &self.module("builtins")?.attr("True")?)?;
            }
        }
        Ok(())
    }
}

/// Run a frozen close, and judge its report if it is the watched one.
unsafe extern "C" fn hold(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        // `_close_merged_auto(self, ..., repos_only, frozen, limit, after)`.
        if !args.tuple_at(7)?.truth()? {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let fields = args.tuple_at(0)?.attr("__dict__")?;
        let Some(reply) = py.close_holding_moved(&original, &args, &fields)? else {
            return Ok(None);
        };
        if py.watching(&fields)? {
            py.judge_watch(&fields, &reply)?;
        }
        Ok(Some(reply))
    })
}

impl Python {
    /// The route gate marks the reader of a watched report.
    fn watching(&self, fields: &Object<'_>) -> Result<bool> {
        fields
            .method("get", &[&self.text("_watch_report")?])?
            .truth()
    }

    /// The repositories that have an index, moved or not.
    fn indexed_names(&self, fields: &Object<'_>) -> Result<Vec<String>> {
        let builtins = self.module("builtins")?;
        let none = builtins.attr("None")?;
        let warmed = fields.method("get", &[&self.text("_warmed")?, &self.dict()?])?;
        let mut names: Vec<String> = builtins.method("list", &[&warmed])?.decode_json()?;
        let mut indexed = Vec::new();
        for name in names.drain(..) {
            if warmed.method("get", &[&self.text(&name)?])?.value != none.value {
                indexed.push(name);
            }
        }
        Ok(indexed)
    }

    /// Replace in the reply what the judgement of the watched report changes.
    fn judge_watch(&self, fields: &Object<'_>, reply: &Object<'_>) -> Result<()> {
        let indexed = self.indexed_names(fields)?.into_iter().collect();
        let judged = watch_report::judge(reply.decode_json()?, &indexed)?;
        for key in [
            "scan_errors",
            "scan_reasons",
            "moved_projects",
            "repos",
            "unread_projects",
            "listed",
            "merged_not_done",
        ] {
            if !judged[key].is_null() {
                let value = self.json(&judged[key])?;
                reply.method("__setitem__", &[&self.text(key)?, &value])?;
            }
        }
        Ok(())
    }

    /// Run a frozen close with every indexed repository readable, and name the moved ones.
    fn close_holding_moved<'py>(
        &'py self,
        original: &Object<'py>,
        args: &Object<'py>,
        fields: &Object<'py>,
    ) -> Result<Option<Object<'py>>> {
        let store = args.tuple_at(0)?;
        let builtins = self.module("builtins")?;
        let none = builtins.attr("None")?;
        let indexed = self.indexed_names(fields)?;
        let mut moved = Vec::new();
        for name in &indexed {
            if !store.method("_warm", &[&self.text(name)?])?.truth()? {
                moved.push(name.clone());
            }
        }
        if moved.is_empty() {
            return original.forward_preserving_error(args, || Ok(()));
        }

        let mut saved = Vec::new();
        for name in HELD {
            saved.push(self.saved_field(fields, name)?);
        }
        let previous = fields.method("get", &[&self.text("_merge_scan_errors")?, &self.dict()?])?;
        let errors = builtins.method("dict", &[&previous])?;
        for name in &moved {
            errors.method("setdefault", &[&self.text(name)?, &self.text(TIP_CHANGED)?])?;
        }
        let frozenset = builtins.attr("frozenset")?;
        let readable = frozenset.call(&[&self.json(&json!(indexed))?], &[])?;
        let held = frozenset.call(&[&self.json(&json!(moved))?], &[])?;
        // A dry run judges a moved repository's deploy scan at its indexed commit too.
        let preview = if args.tuple_at(4)?.truth()? {
            none.owned()
        } else {
            held.owned()
        };
        for ((key, _), value) in
            saved
                .iter()
                .zip([&readable.attr("__contains__")?, &errors, &held, &preview])
        {
            fields.method("__setitem__", &[key, value])?;
        }
        original.forward_preserving_error(args, || self.restore_fields(fields, &saved))
    }

    /// The key of an instance field and the value it holds now, if it is set.
    fn saved_field<'py>(
        &'py self,
        fields: &Object<'py>,
        name: &str,
    ) -> Result<(Object<'py>, Option<Object<'py>>)> {
        let key = self.text(name)?;
        let previous = if fields.method("__contains__", &[&key])?.truth()? {
            Some(fields.method("__getitem__", &[&key])?)
        } else {
            None
        };
        Ok((key, previous))
    }

    fn restore_fields<'py>(
        &'py self,
        fields: &Object<'py>,
        saved: &[(Object<'py>, Option<Object<'py>>)],
    ) -> Result<()> {
        let none = self.module("builtins")?.attr("None")?;
        for (key, previous) in saved {
            match previous {
                Some(value) => fields.method("__setitem__", &[key, value])?,
                None => fields.method("pop", &[key, &none])?,
            };
        }
        Ok(())
    }
}

/// The decision rows of a watched report are read at the indexed commits, like its other rows.
unsafe extern "C" fn decide(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let fields = args.tuple_at(0)?.attr("__dict__")?;
        if !py.watching(&fields)? {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let saved = [py.saved_field(&fields, "_warm")?];
        let indexed = py.json(&json!(py.indexed_names(&fields)?))?;
        let readable = py.module("builtins")?.method("frozenset", &[&indexed])?;
        fields.method(
            "__setitem__",
            &[&saved[0].0, &readable.attr("__contains__")?],
        )?;
        original.forward_preserving_error(&args, || py.restore_fields(&fields, &saved))
    })
}

/// Apply no close from a repository whose default branch moved past its index.
unsafe extern "C" fn close(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        // `_auto_close_one(self, principal, item, require_seats, apply, now)`.
        if args.tuple_at(4)?.truth()? {
            let moved = store
                .attr("__dict__")?
                .method("get", &[&py.text("_moved_projects")?])?;
            if moved.truth()? {
                let Some(project) = store
                    .attr("_merge_project")?
                    .call_preserving_error(&[&args.tuple_at(2)?], || Ok(()))?
                else {
                    return Ok(None);
                };
                if moved.method("__contains__", &[&project])?.truth()? {
                    let name = py.decode(&project)?;
                    return refused(py, "evidence_unverified", &format!("{TIP_CHANGED}: {name}"));
                }
            }
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// A count of zero with an unread repository is no observation: it clears no alarm.
unsafe extern "C" fn watch(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let report: Object<'_> = args.tuple_at(1)?;
        let field = |name| report.method("get", &[&py.text(name)?]);
        if field("unread_projects")?.truth()? && !field("merged_not_done")?.truth()? {
            return py.module("builtins")?.attr("False").map(Some);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// In a dry run, a moved repository's deploy scan stands if it is the one of its index.
unsafe extern "C" fn pinned(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        // `_deploy_scan_current(self, item, token)`.
        let store = args.tuple_at(0)?;
        let fields = store.attr("__dict__")?;
        let preview = fields.method("get", &[&py.text("_moved_preview")?])?;
        if preview.truth()? {
            let Some(project) = store
                .attr("_merge_project")?
                .call_preserving_error(&[&args.tuple_at(1)?], || Ok(()))?
            else {
                return Ok(None);
            };
            if preview.method("__contains__", &[&project])?.truth()? {
                let target: Option<String> = fields
                    .method("__getitem__", &[&py.text("_warmed")?])?
                    .method("__getitem__", &[&project])?
                    .method("get", &[&py.text("target")?])?
                    .decode_json()?;
                let head: Option<String> = args
                    .tuple_at(2)?
                    .method("__getitem__", &[&py.int(0)?])?
                    .decode_json()?;
                let current = if target == head { "True" } else { "False" };
                return py.module("builtins")?.attr(current).map(Some);
            }
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}
