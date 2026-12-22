//! `subprocess.run` and the recorded readers as the Keeper calls them.
use super::super::super::{batch::invoke, Object, Python, Raw, Result};
use super::keys::identity;
use super::{answer, DECISIONS};
use serde_json::Value;
use std::ptr;

/// Borrow the keyword dictionary of a callback, if it got one.
fn borrowed<'py>(py: &'py Python, kwargs: Raw) -> Result<Option<Object<'py>>> {
    if kwargs.is_null() {
        return Ok(None);
    }
    unsafe { (py.0.incref)(kwargs) };
    py.object(kwargs, "keyword arguments").map(Some)
}

fn raw(kwargs: Option<&Object<'_>>) -> Raw {
    kwargs.map_or(ptr::null_mut(), |kwargs| kwargs.value)
}

/// The command with the decisions blob named by the commit `origin/main` holds now, and that
/// commit; `None` for every other command.
fn pin<'py>(
    py: &'py Python,
    function: &Object<'py>,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
) -> Result<Option<Option<(Object<'py>, Object<'py>)>>> {
    let command: Value = args.tuple_at(0)?.decode_json().unwrap_or(Value::Null);
    let parts: Vec<&str> = command
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let [git, "-C", repository, "cat-file", "blob", blob] = parts[..] else {
        return Ok(None);
    };
    let Some(path) = blob.strip_prefix("origin/main:") else {
        return Ok(None);
    };
    let name = [
        git,
        "-C",
        repository,
        "rev-parse",
        "--verify",
        "origin/main^{commit}",
    ];
    let name = py.arguments(&[&py.json(&name)?])?;
    let Some(named) = function.forward_keywords(&name, raw(kwargs))? else {
        return Ok(Some(None));
    };
    let text = named.attr("stdout")?.method("decode", &[])?;
    let commit = text.method("strip", &[])?;
    let blob = format!("{}:{path}", py.decode(&commit)?);
    let pinned = [git, "-C", repository, "cat-file", "blob", &blob];
    Ok(Some(Some((py.arguments(&[&py.json(&pinned)?])?, commit))))
}

/// `subprocess.run`, the one place the Keeper starts its git, gh and helper processes.
pub(in super::super) unsafe extern "C" fn run(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let kwargs = borrowed(py, kwargs)?;
        let none = py.module("builtins")?.attr("None")?;
        let commits = shared.tuple_at(2)?.method("get", &[])?;
        if commits.value != none.value {
            // Inside the decisions reader: it reads the blob of the commit it reports.
            match pin(py, &function, &args, kwargs.as_ref())? {
                Some(Some((pinned, commit))) => {
                    commits.method("append", &[&commit])?;
                    return function.forward_keywords(&pinned, raw(kwargs.as_ref()));
                }
                // Naming the commit failed, and that exception is the read's.
                Some(None) => return Ok(None),
                None => {}
            }
        }
        let direct = || function.forward_keywords(&args, raw(kwargs.as_ref()));
        let Some(context) = py.context(&shared.tuple_at(0)?)? else {
            return direct();
        };
        if !py.holds()? {
            return direct();
        }
        let identity = identity(py, "run", &args, kwargs.as_ref())?;
        let asked = (&function, &args, kwargs.as_ref());
        answer(py, &shared, &context, ("run", &identity), asked)
    })
}

/// The decisions document, the two HTTP evidence clients and the git-only readers: each is one
/// call, and what it starts belongs to it.
pub(in super::super) unsafe extern "C" fn read(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let label = py.decode(&data.tuple_at(2)?)?;
        let kwargs = borrowed(py, kwargs)?;
        let direct = || function.forward_keywords(&args, raw(kwargs.as_ref()));
        let Some(context) = py.context(&shared.tuple_at(0)?)? else {
            return direct();
        };
        if !py.holds()? {
            return direct();
        }
        let builtins = py.module("builtins")?;
        let reader = args.tuple_at(0)?;
        let none = builtins.attr("None")?;
        let identity = if label == DECISIONS {
            // A working-tree document is a file read; only the origin reader starts git.
            if !reader.attr("_from_origin")?.truth()? {
                return direct();
            }
            // The protected reader's one own read of this document serves the request.
            let path = builtins.method("repr", &[&reader.attr("_path")?])?;
            format!("{label} {}", py.decode(&path)?)
        } else {
            // What the reader was asked, without the adapter instance.
            let after = builtins.method("slice", &[&py.int(1)?, &none])?;
            let asked = args.method("__getitem__", &[&after])?;
            identity(py, &label, &asked, kwargs.as_ref())?
        };
        let asked = (&function, &args, kwargs.as_ref());
        answer(py, &shared, &context, (&label, &identity), asked)
    })
}

/// `DecisionsAdapter._read_document`, whose text from origin says which commit it was read at.
pub(in super::super) unsafe extern "C" fn pinned(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let variable = data.tuple_at(0)?;
        let commits = py.module("builtins")?.method("list", &[])?;
        let token = variable.method("set", &[&commits])?;
        let value = data.tuple_at(1)?.forward_keywords(&args, kwargs)?;
        let restore = || {
            variable.method("reset", &[&token])?;
            Ok(())
        };
        let Some(text) = value else {
            return py.preserve_error(restore);
        };
        restore()?;
        if !commits.truth()? {
            return Ok(Some(text));
        }
        let document = data.tuple_at(2)?.call(&[&text], &[])?;
        document.set("ref", &py.text("origin/main")?)?;
        let first = commits.method("__getitem__", &[&py.int(0)?])?;
        document.set("commit", &first)?;
        Ok(Some(document))
    })
}
