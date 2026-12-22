//! `subprocess.run` and the recorded reads as the Keeper calls them.
use super::super::super::{batch::invoke, Object, Python, Raw, Result};
use super::keys::{classify, process_key, Kind};
use super::{answer, Call, REQUESTS};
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

/// How often this attempt has now made the call `shape`.
fn occurrence(id: i64, shape: &str) -> usize {
    REQUESTS
        .with(id, |state| {
            let count = state.ran.entry(shape.to_owned()).or_default();
            *count += 1;
            *count
        })
        .unwrap_or(0)
}

/// Read an optional keyword as text.
fn named(py: &Python, kwargs: Option<&Object<'_>>, name: &str) -> Result<Option<String>> {
    let Some(kwargs) = kwargs else {
        return Ok(None);
    };
    let value = kwargs.method("get", &[&py.text(name)?])?;
    if !value.truth()? {
        return Ok(None);
    }
    let text = py.module("builtins")?.method("str", &[&value])?;
    py.decode(&text).map(Some)
}

/// `subprocess.run`, the one place the Keeper starts its git, gh and helper processes.
pub(in super::super) unsafe extern "C" fn run(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let kwargs = borrowed(py, kwargs)?;
        let direct = |raw: Option<&Object<'_>>| {
            function.forward_keywords(&args, raw.map_or(ptr::null_mut(), |raw| raw.value))
        };
        let Some(context) = py.context(&shared.tuple_at(0)?)? else {
            return direct(kwargs.as_ref());
        };
        let command: Value = args
            .tuple_at(0)
            .ok()
            .and_then(|command| command.decode_json().ok())
            .unwrap_or(Value::Null);
        let cwd = named(py, kwargs.as_ref(), "cwd")?;
        let input = named(py, kwargs.as_ref(), "input")?;
        let kind = classify(&command, cwd.as_deref(), input.as_deref());
        let key = match &kind {
            Kind::Push => return direct(kwargs.as_ref()),
            Kind::Fetch {
                repository,
                main: true,
            } => format!("fetch-main {repository}"),
            // Inside a recorded read the other processes belong to that read.
            _ if context.id < 0 => return direct(kwargs.as_ref()),
            // Run again where the answer may have moved since.
            Kind::Fetch { .. } | Kind::Read { fixed: false, .. } => {
                let shape = process_key(py, &args, kwargs.as_ref())?;
                format!("{} {shape}", occurrence(context.id, &shape))
            }
            _ => process_key(py, &args, kwargs.as_ref())?,
        };
        let call = Call {
            key,
            read: false,
            kind,
            running: None,
        };
        answer(
            py,
            &shared,
            &context,
            call,
            &function,
            &args,
            kwargs.as_ref(),
        )
    })
}

/// The decisions document and the two HTTP evidence clients: one read per request each.
pub(in super::super) unsafe extern "C" fn read(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let label = py.decode(&data.tuple_at(2)?)?;
        let kwargs = borrowed(py, kwargs)?;
        let context = py.context(&shared.tuple_at(0)?)?;
        let Some(context) = context.filter(|context| context.id > 0) else {
            let raw = kwargs
                .as_ref()
                .map_or(ptr::null_mut(), |kwargs| kwargs.value);
            return function.forward_keywords(&args, raw);
        };
        // The document path, the status URL, or the task and project.
        let target = match label.as_str() {
            "decisions" => vec![args.tuple_at(0)?],
            "forgejo" => vec![args.tuple_at(1)?],
            _ => vec![args.tuple_at(1)?, args.tuple_at(2)?],
        };
        let repr = py.module("builtins")?.attr("repr")?;
        let mut key = label;
        for part in target {
            key.push(' ');
            key.push_str(&py.decode(&repr.call(&[&part], &[])?)?);
        }
        let call = Call {
            key,
            read: true,
            kind: Kind::Other,
            running: None,
        };
        answer(
            py,
            &shared,
            &context,
            call,
            &function,
            &args,
            kwargs.as_ref(),
        )
    })
}
