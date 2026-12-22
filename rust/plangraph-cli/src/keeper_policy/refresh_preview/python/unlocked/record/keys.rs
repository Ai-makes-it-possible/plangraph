//! What makes two deferred calls of one request the identical call.
use super::super::super::{Object, Python, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Every Python frame that leads to this call, by code object and instruction.
fn call_site(py: &Python) -> Result<String> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let id = builtins.attr("id")?;
    let mut frame = py.module("sys")?.method("_getframe", &[])?;
    let mut site = String::new();
    while frame.value != none.value {
        let code = id.call(&[&frame.attr("f_code")?], &[])?;
        let at = py.arguments(&[&code, &frame.attr("f_lasti")?])?;
        site.push_str(&py.decode(&builtins.method("repr", &[&at])?)?);
        frame = frame.attr("f_back")?;
    }
    Ok(site)
}

/// The digest of the reader, its call site, its arguments, folder, environment and input.
/// Only the time it was given is left out.
pub(super) fn identity<'py>(
    py: &'py Python,
    label: &str,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
) -> Result<String> {
    let builtins = py.module("builtins")?;
    let repr =
        |value: &Object<'py>| -> Result<String> { py.decode(&builtins.method("repr", &[value])?) };
    let named = match kwargs {
        Some(kwargs) => builtins.method("dict", &[kwargs])?,
        None => py.dict()?,
    };
    let none = builtins.attr("None")?;
    named.method("pop", &[&py.text("timeout")?, &none])?;
    let input = named.method("pop", &[&py.text("input")?, &none])?;
    let mut fed = repr(&input)?;
    if input.value != none.value {
        // The ref-refresh helper passes its remaining time inside the request text.
        let request = builtins.method("str", &[&input])?;
        if let Ok(mut request) = serde_json::from_str::<Value>(&py.decode(&request)?) {
            if let Some(fields) = request.as_object_mut() {
                fields.remove("timeout");
            }
            fed = json!(request).to_string();
        }
    }
    let os = py.module("os")?;
    let cwd = named.method("get", &[&py.text("cwd")?])?;
    let folder = match cwd.value == none.value {
        true => repr(&os.method("getcwd", &[])?)?,
        false => String::new(),
    };
    let env = named.method("get", &[&py.text("env")?])?;
    let inherited = match env.value == none.value {
        true => {
            let entries = os.attr("environ")?.method("items", &[])?;
            repr(&builtins.method("sorted", &[&entries])?)?
        }
        false => String::new(),
    };
    let rest = builtins.method("sorted", &[&named.method("items", &[])?])?;
    let mut digest = Sha256::new();
    for part in [
        label,
        &call_site(py)?,
        &repr(args)?,
        &repr(&rest)?,
        &fed,
        &folder,
        &inherited,
    ] {
        digest.update(part.len().to_le_bytes());
        digest.update(part.as_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::super::super::super::super::daemon::test_support::interpreter_for;
    use super::super::super::super::{batch::invoke, Raw};
    use super::super::{keywords, MethodDef};
    use super::*;

    static PROBE: MethodDef = keywords(c"test_identity", probe);

    /// The identity of a call of the last argument, as the recorder computes it.
    unsafe extern "C" fn probe(label: Raw, args: Raw, keywords: Raw) -> Raw {
        invoke(label, args, |py, label, args| {
            unsafe { (py.0.incref)(keywords) };
            let keywords = py.object(keywords, "keywords")?;
            let last = py.int(-1)?;
            let asked = py.arguments(&[&args.method("__getitem__", &[&last])?])?;
            let identity = identity(py, &py.decode(&label)?, &asked, Some(&keywords))?;
            py.text(&identity).map(Some)
        })
    }

    #[test]
    fn only_the_identical_call_has_the_same_identity() {
        let Some(py) = interpreter_for(
            module_path!(),
            "only_the_identical_call_has_the_same_identity",
        ) else {
            return;
        };
        let functools = py.module("functools").unwrap();
        let builtins = py.module("builtins").unwrap();
        // Two Python wrappers are two call sites.
        let run = |label: &str, command: &str, named: &Value, wrapper: &str| {
            let label = py.text(label).unwrap();
            let native = py.scoped_callable(&PROBE, &label).unwrap();
            let call = functools.method(wrapper, &[&native]).unwrap();
            let call = match wrapper {
                "partialmethod" => {
                    let bases = py.arguments(&[&builtins.attr("object").unwrap()]).unwrap();
                    let name = py.text("Caller").unwrap();
                    let owner = builtins
                        .method("type", &[&name, &bases, &py.dict().unwrap()])
                        .unwrap();
                    owner.set("call", &call).unwrap();
                    owner.call(&[], &[]).unwrap().attr("call").unwrap()
                }
                _ => call,
            };
            let args = py.arguments(&[&py.text(command).unwrap()]).unwrap();
            let named = py.json(named).unwrap();
            let value = call.forward_keywords(&args, named.value).unwrap();
            py.decode(&value.unwrap()).unwrap()
        };
        let base = json!({"cwd": "/a", "env": {"A": "1"}, "timeout": 5,
                          "input": "{\"repo\": \"r\", \"timeout\": 3}"});
        let changed = |name: &str, value: Value| {
            let mut named = base.clone();
            named[name] = value;
            named
        };
        let first = run("run", "a", &base, "partialmethod");
        let timed = changed("input", json!("{\"repo\": \"r\", \"timeout\": 1}"));
        let mut again = timed.clone();
        again["timeout"] = json!(9);
        assert_eq!(run("run", "a", &again, "partialmethod"), first);
        for (what, identity) in [
            ("reader", run("git", "a", &base, "partialmethod")),
            ("argument", run("run", "b", &base, "partialmethod")),
            (
                "folder",
                run("run", "a", &changed("cwd", json!("/b")), "partialmethod"),
            ),
            (
                "environment",
                run(
                    "run",
                    "a",
                    &changed("env", json!({"A": "2"})),
                    "partialmethod",
                ),
            ),
            (
                "input",
                run(
                    "run",
                    "a",
                    &changed("input", json!("{\"repo\": \"s\"}")),
                    "partialmethod",
                ),
            ),
            ("call site", run("run", "a", &base, "singledispatch")),
        ] {
            assert_ne!(identity, first, "{what}");
        }
        // Without its own, a call has the process's environment.
        let inherited = run("run", "a", &json!({}), "partialmethod");
        let environ = py.module("os").unwrap().attr("environ").unwrap();
        let entry = py.text("PG_IDENTITY_PROBE").unwrap();
        environ.method("__setitem__", &[&entry, &entry]).unwrap();
        assert_ne!(run("run", "a", &json!({}), "partialmethod"), inherited);
    }
}
