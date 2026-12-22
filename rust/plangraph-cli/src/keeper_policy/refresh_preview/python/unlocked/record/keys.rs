//! What makes two recorded calls of one request the identical call, and what a call reads.
use super::super::super::{Object, Python, Raw, Result};
use super::{DECISIONS, FAMILIES, PLAN, RUN};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The command of a `subprocess.run` call, empty for anything but a list of texts.
pub(super) fn words(args: &Object<'_>) -> Result<Vec<String>> {
    let command: Value = args.tuple_at(0)?.decode_json().unwrap_or(Value::Null);
    let words = command.as_array().into_iter().flatten();
    Ok(words
        .filter_map(|word| word.as_str().map(str::to_owned))
        .collect())
}

/// Whether the command is the helper that refreshes a merged default ref.
pub(super) fn refreshes(command: &[String]) -> bool {
    matches!(command, [.., policy, verb]
        if policy == "keeper-policy" && verb == "refresh-merged-default-ref")
}

/// The git directory all worktrees of the repository at `directory` share, or `directory`.
fn repository(directory: &Path) -> PathBuf {
    let directory = directory
        .canonicalize()
        .unwrap_or_else(|_| directory.to_owned());
    for candidate in directory.ancestors() {
        let marker = candidate.join(".git");
        if marker.is_dir() {
            return marker;
        }
        if let Ok(link) = std::fs::read_to_string(&marker) {
            let own = candidate.join(link.trim().trim_start_matches("gitdir:").trim());
            let common = std::fs::read_to_string(own.join("commondir"))
                .map_or_else(|_| own.clone(), |common| own.join(common.trim()));
            return common.canonicalize().unwrap_or(common);
        }
        if candidate.join("HEAD").is_file() && candidate.join("objects").is_dir() {
            return candidate.to_owned();
        }
    }
    directory
}

/// A lookup whose refusal is the reader's own to raise: `None`, with nothing left pending.
fn quietly<'py>(
    py: &'py Python,
    function: &Object<'py>,
    args: &[&Object<'py>],
) -> Result<Option<Object<'py>>> {
    let value = function.call_preserving_error(args, || Ok(()))?;
    if value.is_none() {
        py.clear_exception();
    }
    Ok(value)
}

/// The repository a git reader was asked about, where it can be told.
pub(super) fn named<'py>(
    py: &'py Python,
    label: &str,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let asked = args.tuple_at(1)?;
    let path = match label {
        // The project's checkout, resolved as the function itself does.
        PLAN => {
            let resolve = py.module("plangraph.keeper.context_sources")?;
            let resolve = resolve.attr("_repo_ref")?;
            match quietly(py, &resolve, &[&args.tuple_at(0)?, &asked])? {
                Some(found) => Some(found.tuple_at(0)?),
                None => None,
            }
        }
        FAMILIES => {
            let store = args.tuple_at(0)?;
            match quietly(py, &store.attr("_merge_project")?, &[&asked])? {
                Some(project) => {
                    let git = store.method("_adapter", &[&py.text("git")?])?;
                    quietly(py, &git.attr("repo_path")?, &[&project])?
                }
                None => None,
            }
        }
        _ => Some(asked),
    };
    Ok(match path {
        Some(path) if path.truth()? => Some(path),
        _ => None,
    })
}

/// The repository a call reads, if it reads one, and whether the call itself is a fetch.
pub(super) fn reads<'py>(
    py: &'py Python,
    label: &str,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<(Option<PathBuf>, bool)> {
    let text = |value: &Object<'py>| -> Result<String> {
        py.decode(&py.module("builtins")?.method("str", &[value])?)
    };
    if label == DECISIONS {
        let path = PathBuf::from(text(&args.tuple_at(0)?.attr("_path")?)?);
        return Ok((path.parent().map(repository), false));
    }
    // The HTTP readers read no repository; the git readers name theirs.
    if label != RUN {
        if matches!(label, "forgejo" | "semaphore") {
            return Ok((None, false));
        }
        let Some(named) = named(py, label, args)? else {
            return Ok((None, false));
        };
        let named = PathBuf::from(text(&named)?);
        return Ok((Some(repository(&named)), false));
    }
    let named = |name: &str| -> Result<Option<String>> {
        if kwargs.is_null() {
            return Ok(None);
        }
        unsafe { (py.0.incref)(kwargs) };
        let kwargs = py.object(kwargs, "keyword arguments")?;
        let value = kwargs.method("get", &[&py.text(name)?])?;
        value.truth()?.then(|| text(&value)).transpose()
    };
    let command = words(args)?;
    // These helpers work on the repository their input names, not on their folder's.
    let checks = matches!(&command[..], [.., policy, verb]
        if policy == "keeper-policy" && verb == "local-check");
    if checks || refreshes(&command) {
        let request: Value = named("input")?
            .and_then(|input| serde_json::from_str(&input).ok())
            .unwrap_or_default();
        let named = request["repo"].as_str().map(Path::new);
        return Ok((named.map(repository), !checks));
    }
    let mut directory = PathBuf::from(named("cwd")?.unwrap_or_else(|| ".".into()));
    let mut fetch = false;
    let mut rest = command.iter();
    let git = rest
        .next()
        .is_some_and(|program| Path::new(program).file_name() == Some("git".as_ref()));
    while let Some(word) = rest.next().filter(|_| git) {
        match word.as_str() {
            "-C" => directory.extend(rest.next()),
            "-c" => {
                rest.next();
            }
            option if option.starts_with('-') => {}
            subcommand => {
                fetch = subcommand == "fetch";
                break;
            }
        }
    }
    Ok((Some(repository(&directory)), fetch))
}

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
    if label == RUN && input.value != none.value && refreshes(&words(args)?) {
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
    // Only a process runs in a folder; a reader must not need the daemon's.
    let folder = match label == RUN && cwd.value == none.value {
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
    use super::super::super::super::super::daemon::test_support::{git, interpreter_for};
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
    fn every_path_into_a_repository_names_the_same_repository() {
        let root = tempfile::tempdir().unwrap();
        let checkout = root.path().join("checkout");
        std::fs::create_dir_all(checkout.join("below")).unwrap();
        git(&checkout, &["init", "-q", "-b", "main"]);
        git(&checkout, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&checkout, &["worktree", "add", "-q", "../worktree"]);
        git(root.path(), &["init", "-q", "--bare", "bare.git"]);
        let shared = checkout.join(".git").canonicalize().unwrap();
        for path in ["checkout", "checkout/below", "worktree"] {
            assert_eq!(repository(&root.path().join(path)), shared, "{path}");
        }
        let bare = root.path().join("bare.git").canonicalize().unwrap();
        assert_eq!(repository(&bare), bare);
    }

    #[test]
    fn a_local_check_reads_the_repository_its_input_names() {
        let Some(py) = interpreter_for(
            module_path!(),
            "a_local_check_reads_the_repository_its_input_names",
        ) else {
            return;
        };
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        let command = ["plangraph", "keeper-policy", "local-check"];
        let args = py.arguments(&[&py.json(&command).unwrap()]).unwrap();
        let input = json!({"repo": root.path()}).to_string();
        let kwargs = py.json(&json!({"input": input})).unwrap();
        let shared = root.path().join(".git").canonicalize().unwrap();
        assert_eq!(
            reads(&py, RUN, &args, kwargs.value).unwrap(),
            (Some(shared), false)
        );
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
            let words: Vec<&str> = command.split(' ').collect();
            let args = py.arguments(&[&py.json(&words).unwrap()]).unwrap();
            let named = py.json(named).unwrap();
            let value = call.forward_keywords(&args, named.value).unwrap();
            py.decode(&value.unwrap()).unwrap()
        };
        let base = json!({"cwd": "/a", "env": {"A": "1"}, "timeout": 5, "input": "{\"t\": 1}"});
        let changed = |name: &str, value: Value| {
            let mut named = base.clone();
            named[name] = value;
            named
        };
        let first = run("run", "a", &base, "partialmethod");
        let later = changed("timeout", json!(9));
        assert_eq!(run("run", "a", &later, "partialmethod"), first);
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
                "input byte",
                run(
                    "run",
                    "a",
                    &changed("input", json!("{\"t\":1}")),
                    "partialmethod",
                ),
            ),
            ("call site", run("run", "a", &base, "singledispatch")),
        ] {
            assert_ne!(identity, first, "{what}");
        }
        // Only the ref-refresh helper carries its deadline inside its input.
        let helper = "plangraph keeper-policy refresh-merged-default-ref";
        let given = |seconds: u32| {
            let input = json!({"repo": "r", "timeout": seconds}).to_string();
            json!({"input": input})
        };
        assert_eq!(
            run("run", helper, &given(3), "partialmethod"),
            run("run", helper, &given(1), "partialmethod")
        );
        assert_ne!(
            run("run", "a", &given(3), "partialmethod"),
            run("run", "a", &given(1), "partialmethod")
        );
        // Without its own, a call has the process's environment.
        let inherited = run("run", "a", &json!({}), "partialmethod");
        let environ = py.module("os").unwrap().attr("environ").unwrap();
        let entry = py.text("PG_IDENTITY_PROBE").unwrap();
        environ.method("__setitem__", &[&entry, &entry]).unwrap();
        assert_ne!(run("run", "a", &json!({}), "partialmethod"), inherited);
    }
}
