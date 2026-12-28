//! Use the committed view for preparation and borrow the writer only at Store transaction entry.
mod decisions;
mod lanes;

use super::{
    batch::{invoke, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};

static WRITE: MethodDef = method(c"native_merge_write", write);
static RESTORE: MethodDef = method(c"native_merge_restore_reader", restore);
static CANDIDATE: MethodDef = method(c"native_merge_candidate", candidate);
static PENDING: MethodDef = method(c"native_merge_pending", pending);
static FROZEN: MethodDef = method(c"native_merge_frozen_fact", frozen_fact);
static UNBIND: MethodDef = method(c"native_merge_unbind_reader", unbind);

const WRITER_FIELDS: [&str; 4] = ["conn", "_read_gen", "_writing", "_audit"];
const DECISIONS: &str = "_landing_decisions";

const APPLY_HOOKS: [&str; 7] = [
    "_write",
    "_auto_close_one",
    "_deploy_pending_result",
    "_merged_auto_proofs",
    "_merged_cited_parts",
    "_lane_merge_decision",
    "_landing_evidence",
];

impl Python {
    /// Reject partial lane listings in both Keeper reads and automatic close proofs.
    pub(super) fn bind_merge_lane_listings(&self) -> Result<()> {
        lanes::install(self)
    }

    /// Identify Stores with the split between selection and transaction entry.
    pub(in super::super) fn split_close(&self, store: &Object<'_>) -> Result<bool> {
        self.module("builtins")?
            .method("hasattr", &[store, &self.text("_auto_close_one")?])?
            .truth()
    }

    /// Set up the reader's close policy and detach its bound callbacks when the reader closes.
    pub(in super::super) fn merge_reader_hooks<'py>(
        &'py self,
        stack: &Object<'py>,
        server: &Object<'py>,
        view: &Object<'py>,
        apply: Option<&Object<'py>>,
    ) -> Result<()> {
        let fields = view.attr("__dict__")?;
        let previous = fields.method("copy", &[])?;
        let hooks: Vec<&str> = ["_live_status", "_record_evidence"]
            .into_iter()
            .chain(apply.into_iter().flat_map(|_| APPLY_HOOKS))
            .collect();
        let payload = self.arguments(&[&fields, &previous, &self.json(&hooks)?])?;
        stack.method("callback", &[&self.scoped_callable(&UNBIND, &payload)?])?;
        super::super::release::install_gate(self, view)?;
        if let Some(principal) = apply {
            self.bind_frozen_apply(server, view, principal)?;
        }
        Ok(())
    }

    /// Bind ordinary automatic close policy to the detached reader until it writes.
    fn bind_frozen_apply<'py>(
        &'py self,
        server: &Object<'py>,
        view: &Object<'py>,
        principal: &Object<'py>,
    ) -> Result<()> {
        self.bind_merge_lane_listings()?;
        let state = self.dict()?;
        let write = self.arguments(&[server, view, principal, &state, &view.attr("_write")?])?;
        view.set("_write", &self.scoped_callable(&WRITE, &write)?)?;
        for (name, callback) in [
            ("_auto_close_one", &CANDIDATE),
            ("_deploy_pending_result", &PENDING),
            ("_merged_auto_proofs", &FROZEN),
            ("_merged_cited_parts", &FROZEN),
            ("_lane_merge_decision", &decisions::SNAPSHOT),
            ("_landing_evidence", &decisions::SNAPSHOT),
        ] {
            let payload = self.arguments(&[view, &state, &view.attr(name)?, &self.text(name)?])?;
            view.set(name, &self.scoped_callable(callback, &payload)?)?;
        }
        Ok(())
    }
}

/// Drop callbacks that hold the private view and restore the reader's original methods.
unsafe extern "C" fn unbind(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, _| {
        let (fields, previous) = (data.tuple_at(0)?, data.tuple_at(1)?);
        let hooks: Vec<String> = data.tuple_at(2)?.decode_json()?;
        let none = py.module("builtins")?.attr("None")?;
        for hook in hooks {
            if let Err(error) = restore_field(py, &fields, &previous, &hook, &none) {
                eprintln!("keeper: merge close reader hook restore failed: {error}");
            }
        }
        Ok(Some(none))
    })
}

fn restore_field<'py>(
    py: &'py Python,
    fields: &Object<'py>,
    previous: &Object<'py>,
    name: &str,
    none: &Object<'py>,
) -> Result<()> {
    let key = py.text(name)?;
    if previous.method("__contains__", &[&key])?.truth()? {
        fields.method(
            "__setitem__",
            &[&key, &previous.method("__getitem__", &[&key])?],
        )?;
    } else {
        fields.method("pop", &[&key, none])?;
    }
    Ok(())
}

/// Keep immutable evidence local to a single candidate, including refusal paths.
unsafe extern "C" fn candidate(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let view = data.tuple_at(0)?;
        let state = data.tuple_at(1)?;
        let fields = view.attr("__dict__")?;
        let previous = fields.method("copy", &[])?;
        let none = py.module("builtins")?.attr("None")?;
        state.method("__setitem__", &[&py.text("item")?, &args.tuple_at(1)?])?;
        data.tuple_at(2)?.forward_preserving_error(&args, || {
            state.method("clear", &[])?;
            restore_field(py, &fields, &previous, DECISIONS, &none)
        })
    })
}

/// Remember the untagged committed row before any pending alert can write.
unsafe extern "C" fn pending(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let view = data.tuple_at(0)?;
        let state = data.tuple_at(1)?;
        let key = args
            .tuple_at(0)?
            .method("__getitem__", &[&py.text("key")?])?;
        let Some(row) = view
            .attr("_get_or_refuse")?
            .call_preserving_error(&[&key], || Ok(()))?
        else {
            return Ok(None);
        };
        state.method("__setitem__", &[&py.text("pending_row")?, &row])?;
        data.tuple_at(2)?.forward_preserving_error(&args, || Ok(()))
    })
}

/// Revalidate the lane listing before using a prepared Git proof in the transaction.
unsafe extern "C" fn frozen_fact(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, args| {
        let (view, state, original, name) = (
            data.tuple_at(0)?,
            data.tuple_at(1)?,
            data.tuple_at(2)?,
            data.tuple_at(3)?,
        );
        let item = args.tuple_at(0)?;
        let key = item.method("__getitem__", &[&py.text("key")?])?;
        let head = item.method("get", &[&py.text("_close_head")?])?;
        let Some(project) = view
            .attr("_merge_project")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        let builtins = py.module("builtins")?;
        let automatic = py.decode(&name)? == "_merged_auto_proofs";
        let cited = if automatic {
            builtins.attr("None")?
        } else {
            builtins.method("tuple", &[&args.tuple_at(1)?])?
        };
        let identity = py.arguments(&[&name, &key, &project, &head, &cited])?;
        let writing = state.method("get", &[&py.text("writing")?])?.truth()?;
        if state.method("__contains__", &[&identity])?.truth()? {
            if automatic && writing && !lanes::unchanged(py, &state)? {
                return refused(py, "evidence_unverified", "unmerged_work_or_lanes_unknown");
            }
            return state.method("__getitem__", &[&identity]).map(Some);
        }
        if writing {
            return refused(
                py,
                "conflict",
                "merge close evidence changed before the write",
            );
        }
        let fact = if automatic {
            lanes::prepare(&state, &original, &args)?
        } else {
            original.forward_preserving_error(&args, || Ok(()))?
        };
        if let Some(fact) = &fact {
            state.method("__setitem__", &[&identity, fact])?;
        }
        Ok(fact)
    })
}

/// Switch only the private view to the writer, then enter the original Store transaction.
unsafe extern "C" fn write(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, _| {
        let (server, view, principal, state, original) = (
            data.tuple_at(0)?,
            data.tuple_at(1)?,
            data.tuple_at(2)?,
            data.tuple_at(3)?,
            data.tuple_at(4)?,
        );
        let stack = py.module("contextlib")?.method("ExitStack", &[])?;
        let exit = stack.attr("__exit__")?;
        let builtins = py.module("builtins")?;
        let abort = builtins.attr("RuntimeError")?;
        // Prepare rollback before acquiring the lock, including for Rust bridge errors.
        let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &builtins.attr("None")?])?;
        let timing = py.module("plangraph.keeper.timing")?;
        let lock = timing.method(
            "lock_scope",
            &[&server.attr("lock")?, &py.text("merge_close_apply")?],
        )?;
        stack.method("enter_context", &[&lock])?;
        let entered: Result<_> = (|| {
            let store = server.attr("store")?;
            if let Err(reason) = super::super::daemon::named::recheck(py, &store, &view) {
                return refused(py, "forbidden", &reason);
            }
            let fields = view.attr("__dict__")?;
            let previous = py.dict()?;
            let none = py.module("builtins")?.attr("None")?;
            let wiring = [
                store.attr("conn")?,
                none,
                store.attr("_writing")?,
                store.attr("_audit")?,
            ];
            for name in WRITER_FIELDS {
                let key = py.text(name)?;
                if fields.method("__contains__", &[&key])?.truth()? {
                    previous.method(
                        "__setitem__",
                        &[&key, &fields.method("__getitem__", &[&key])?],
                    )?;
                }
            }
            let restore = py.arguments(&[&server, &fields, &previous, &wiring[0], &state])?;
            stack.method("callback", &[&py.scoped_callable(&RESTORE, &restore)?])?;
            for (name, value) in WRITER_FIELDS.into_iter().zip(&wiring) {
                view.set(name, value)?;
            }
            state.method("__setitem__", &[&py.text("writing")?, &py.int(1)?])?;
            let Some(transaction) = original.call_preserving_error(&[], || Ok(()))? else {
                return Ok(None);
            };
            let Some(entered) = stack
                .attr("enter_context")?
                .call_preserving_error(&[&transaction], || Ok(()))?
            else {
                return Ok(None);
            };
            // PostgreSQL serializes writers across processes at transaction entry.
            if view
                .attr("_check_principal")?
                .call_preserving_error(&[&principal], || Ok(()))?
                .is_none()
                || check_current(py, &view, &state)?.is_none()
            {
                return Ok(None);
            }
            Ok(Some(entered))
        })();
        match entered {
            Ok(Some(_)) => Ok(Some(stack)),
            Ok(None) => py.unwind_error(&exit, &fallback),
            Err(error) => {
                py.rollback(&exit, &fallback);
                Err(error)
            }
        }
    })
}

/// Recheck sensitive status and prevent a pending alert for a row the reader no longer owns.
fn check_current<'py>(
    py: &'py Python,
    view: &Object<'py>,
    state: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    let item = state.method("get", &[&py.text("item")?])?;
    if item.value != none.value {
        let Some(sensitive) = view
            .attr("_card_requires_non_anthropic_seats")?
            .call_preserving_error(&[&item], || Ok(()))?
        else {
            return Ok(None);
        };
        if sensitive.truth()? {
            return refused(
                py,
                "forbidden",
                "sensitive_card_needs_router_close: auth/secrets risk tag",
            );
        }
    }
    let expected = state.method("get", &[&py.text("pending_row")?])?;
    if expected.value != none.value {
        let key = expected.method("__getitem__", &[&py.text("key")?])?;
        let Some(current) = view
            .attr("_get_or_refuse")?
            .call_preserving_error(&[&key], || Ok(()))?
        else {
            return Ok(None);
        };
        if !expected.method("__eq__", &[&current])?.truth()? {
            return refused(
                py,
                "conflict",
                "item changed before recording a merge close alert",
            );
        }
    }
    Ok(Some(none))
}

/// Restore the reader after commit or rollback without discarding a committed reply.
unsafe extern "C" fn restore(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, data, _| {
        let (server, fields, previous, conn, state) = (
            data.tuple_at(0)?,
            data.tuple_at(1)?,
            data.tuple_at(2)?,
            data.tuple_at(3)?,
            data.tuple_at(4)?,
        );
        let result = (|| -> Result<bool> {
            let none = py.module("builtins")?.attr("None")?;
            for name in WRITER_FIELDS {
                restore_field(py, &fields, &previous, name, &none)?;
            }
            state.method("pop", &[&py.text("writing")?, &none])?;
            conn.attr_or_none("lost")?.truth()
        })();
        let fatal = match result {
            Ok(true) => Some("postgres connection lost"),
            Ok(false) => None,
            Err(error) => {
                eprintln!("keeper: merge close reader restore failed: {error}");
                Some("merge close reader restore failed")
            }
        };
        if let Some(message) = fatal {
            if let Err(error) = server.method("fail", &[&py.text(message)?]) {
                eprintln!("keeper: merge close could not mark writer failed: {error}");
            }
        }
        py.module("builtins")?.attr("None").map(Some)
    })
}
