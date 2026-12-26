//! Attribute an existing standalone dependency event to its decision.
use super::{
    batch::{invoke, keywords, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::router_batch::decision_id;
use serde_json::Value;
use std::cell::RefCell;

static OPS: MethodDef = method(c"native_dependency_ops", operations);
static APPEND: MethodDef = keywords(c"native_dependency_event", append);

struct Decision {
    key: String,
    id: String,
}

thread_local! {
    static DECISION: RefCell<Option<Decision>> = const { RefCell::new(None) };
}

/// Attach to the original execution and append seams before the HTTP listener starts.
pub(super) fn install(py: &Python, store: &Object<'_>) -> Result<()> {
    py.bind_method(store, "_execute_ops", &OPS)?;
    py.bind_method(store, "_append", &APPEND)
}

/// Establish the decision only inside an accepted router batch's execution.
unsafe extern "C" fn operations(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let principal = args.tuple_at(1)?;
        let mut decision = None;
        if py.decode(&principal.attr("role")?)? == "router" {
            let reference: Value = args.tuple_at(3)?.decode_json()?;
            if let Some(id) = reference.as_str().filter(|value| decision_id(value)) {
                let ops: Vec<Value> = args.tuple_at(2)?.decode_json()?;
                if let [op] = ops.as_slice() {
                    if matches!(op["op"].as_str(), Some("add_dep" | "remove_dep")) {
                        if let Some(key) = op["key"].as_str() {
                            decision = Some(Decision {
                                key: key.into(),
                                id: id.into(),
                            });
                        }
                    }
                }
            }
        }
        struct Restore(Option<Decision>);
        impl Drop for Restore {
            fn drop(&mut self) {
                DECISION.replace(self.0.take());
            }
        }
        let _restore = Restore(DECISION.replace(decision));
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Attach the decision to the edit's own event, inside its original transaction.
unsafe extern "C" fn append(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if DECISION.with(|decision| decision.borrow().is_none())
            || py.decode(&args.tuple_at(3)?)? != "item_defined"
        {
            return original.forward_keywords(&args, kwargs);
        }
        let key: Value = args.tuple_at(2)?.decode_json()?;
        let reference = DECISION.with(|decision| {
            decision
                .borrow()
                .as_ref()
                .filter(|decision| key == decision.key)
                .map(|decision| decision.id.clone())
        });
        if let Some(reference) = reference {
            let payload = args.tuple_at(4)?;
            let value: Value = payload.decode_json()?;
            if value["fields"]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|field| field == "depends_on"))
            {
                payload.method(
                    "__setitem__",
                    &[&py.text("decision_id")?, &py.text(&reference)?],
                )?;
            }
        }
        original.forward_keywords(&args, kwargs)
    })
}
