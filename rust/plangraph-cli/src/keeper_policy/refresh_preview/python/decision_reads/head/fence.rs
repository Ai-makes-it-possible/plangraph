//! Check decision evidence before the Keeper submits a COMMIT.
use super::super::super::decision_rows::store;
use super::*;

/// Before a request that took the decisions commits, make sure they still stand.
pub(super) unsafe extern "C" fn commit(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if scoped(|scope| scope.armed) != Some(true) {
            return original.forward_keywords(&args, kwargs);
        }
        let sql = if unsafe { (py.0.tuple_size)(args.value) } > 1 {
            args.tuple_at(1)?
        } else {
            if kwargs.is_null() {
                return original.forward_keywords(&args, kwargs);
            }
            let key = py.text("sql")?;
            let value = unsafe { (py.0.dict_item)(kwargs, key.value) };
            if value.is_null() {
                return original.forward_keywords(&args, kwargs);
            }
            unsafe { (py.0.incref)(value) };
            py.object(value, "SQL statement")?
        };
        let control: Option<String> = py
            .module("plangraph.keeper.db_pg")?
            .method("translate_control", &[&sql])?
            .decode_json()?;
        if control.as_deref() != Some("commit") {
            return original.forward_keywords(&args, kwargs);
        }
        let used = scoped(|scope| scope.head.clone().filter(|_| scope.used)).flatten();
        let used = match used {
            Some(head) if !recording_a_refusal(py)? => Some(head),
            _ => None,
        };
        if let Some(used) = used {
            if used.starts_with("keeper:") {
                let connection = args.tuple_at(0)?;
                match store::head(py, &connection) {
                    Ok(now) if ledger::stamp(&now) != used => return moved(py),
                    Err(reason) if connection.attr("_lost")?.truth()? => {
                        return store::recover_loss(py, &connection, Err(reason))
                    }
                    Err(_) => return refused(py, "conflict", UNCHECKED),
                    Ok(_) => {}
                }
            } else {
                let Some(address) = scoped(|scope| scope.adapter) else {
                    return Err("decision scope lost its adapter".into());
                };
                // The server holds its adapter for as long as it serves.
                unsafe { (py.0.incref)(address as Raw) };
                let adapter = py.object(address as Raw, "decisions adapter")?;
                let head = within(py, &py.int(UNDER_LOCK_SECONDS.into())?, |over| {
                    Beside::new(py, &adapter)?.remote_head(over)
                })?;
                match head {
                    Err((code, reason)) => return refused(py, code, reason),
                    Ok(now) if now != used => return moved(py),
                    Ok(_) => {}
                }
            }
        }
        let done = original.forward_keywords(&args, kwargs)?;
        scoped(|scope| scope.committed |= done.is_some());
        Ok(done)
    })
}

/// Roll the request back: to run it again, or to refuse it.
fn moved(py: &Python) -> Result<Option<Object<'_>>> {
    // A request that has already committed something is never run again.
    let refusal = scoped(|scope| {
        scope.moves += 1;
        match (scope.committed, scope.moves < 3) {
            (true, _) => Some(MOVED_LATE),
            (false, false) => Some(THREE_MOVES),
            (false, true) => {
                scope.moved = true;
                None
            }
        }
    });
    match refusal.flatten() {
        Some(reason) => refused(py, "conflict", reason),
        None => {
            let kind = moved_signal(py)?;
            let signal = kind.call(&[], &[])?;
            unsafe { (py.0.set_exception)(kind.value, signal.value) };
            Ok(None)
        }
    }
}
