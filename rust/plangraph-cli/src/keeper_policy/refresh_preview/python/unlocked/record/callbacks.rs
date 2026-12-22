//! `subprocess.run` and the recorded readers as the Keeper calls them.
use super::super::super::{batch::invoke, Object, Python, Raw, Result};
use super::keys::{identity, reads, words};
use super::{answer, at_most, bounded, copied, fetch_once, left, Context, DECISIONS, GIT, RUN};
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

/// The command with the decisions blob named by a commit of `origin/main`, its keywords with
/// the time that is left, and that commit; `None` for every other command. A request names the
/// commit of a repository once: a read it repeats is of the same one.
fn pin<'py>(
    py: &'py Python,
    start: &impl Fn(&Object<'py>, Raw) -> Result<Option<Object<'py>>>,
    args: &Object<'py>,
    kwargs: Option<&Object<'py>>,
    context: Option<&Context<'py>>,
) -> Result<Option<Option<Pinned<'py>>>> {
    let command = words(args)?;
    let parts: Vec<&str> = command.iter().map(String::as_str).collect();
    let [git, "-C", repository, "cat-file", "blob", blob] = parts[..] else {
        return Ok(None);
    };
    let Some(path) = blob.strip_prefix("origin/main:") else {
        return Ok(None);
    };
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let kept = py.text(&format!("commit {repository}"))?;
    let recorded = match context {
        Some(context) => context.outcomes.method("get", &[&kept])?,
        None => builtins.attr("None")?,
    };
    let commit = if recorded.value != none.value {
        recorded
    } else {
        let name = [
            git,
            "-C",
            repository,
            "rev-parse",
            "--verify",
            "origin/main^{commit}",
        ];
        let name = py.arguments(&[&py.json(&name)?])?;
        let Some(named) = start(&name, raw(kwargs))? else {
            return Ok(Some(None));
        };
        let text = named.attr("stdout")?.method("decode", &[])?;
        let commit = text.method("strip", &[])?;
        if let Some(context) = context {
            context.outcomes.method("__setitem__", &[&kept, &commit])?;
        }
        commit
    };
    let blob = format!("{}:{path}", py.decode(&commit)?);
    let pinned = [git, "-C", repository, "cat-file", "blob", &blob];
    let keywords = match kwargs {
        Some(kwargs) => py.module("builtins")?.method("dict", &[kwargs])?,
        None => py.dict()?,
    };
    // Naming the commit used part of the time this read was given.
    let name = py.text("timeout")?;
    let given = keywords.method("get", &[&name])?;
    let left = py
        .module("plangraph.keeper.timing")?
        .method("io_timeout", &[&given])?;
    keywords.method("__setitem__", &[&name, &left])?;
    Ok(Some(Some((
        py.arguments(&[&py.json(&pinned)?])?,
        keywords,
        commit,
    ))))
}

/// The arguments, keywords and commit of a pinned read.
type Pinned<'py> = (Object<'py>, Object<'py>, Object<'py>);

/// `subprocess.run`, the one place the Keeper starts its git, gh and helper processes.
pub(in super::super) unsafe extern "C" fn run(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let kwargs = borrowed(py, kwargs)?;
        let context = py.context(&shared.tuple_at(0)?)?;
        let id = context.as_ref().map_or(0, |context| context.id);
        let start = |args: &_, kwargs| bounded(py, id, &function, args, kwargs);
        let none = py.module("builtins")?.attr("None")?;
        let commits = shared.tuple_at(2)?.method("get", &[])?;
        if commits.value != none.value {
            // Inside the decisions reader: it reads the blob of the commit it reports.
            match pin(py, &start, &args, kwargs.as_ref(), context.as_ref())? {
                Some(Some((pinned, keywords, commit))) => {
                    commits.method("append", &[&commit])?;
                    return start(&pinned, keywords.value);
                }
                // Naming the commit failed, and that exception is the read's.
                Some(None) => return Ok(None),
                None => {}
            }
        }
        let direct = || start(&args, raw(kwargs.as_ref()));
        let Some(context) = context else {
            return direct();
        };
        let (repository, fetch) = reads(py, RUN, &args, raw(kwargs.as_ref()))?;
        // Inside a reader a process belongs to that read; only its fetch is noted.
        if context.id < 0 {
            let Some(repository) = repository.filter(|_| fetch) else {
                return direct();
            };
            let identity = identity(py, RUN, &args, kwargs.as_ref())?;
            return fetch_once(py, &context, &identity, &repository, direct);
        }
        if !fetch && !py.holds()? {
            return direct();
        }
        let identity = identity(py, RUN, &args, kwargs.as_ref())?;
        let asked = (&function, &args, kwargs.as_ref());
        answer(py, &shared, &context, (RUN, &identity, false), asked)
    })
}

/// Set on a process whose kill was sent: what is left is to collect it.
const KILLED: &str = "_keeper_killed";

/// `Popen.kill`, noted on the process.
pub(in super::super) unsafe extern "C" fn kill(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let yes = py.module("builtins")?.attr("True")?;
        args.tuple_at(0)?.set(KILLED, &yes)?;
        data.tuple_at(1)?.forward_keywords(&args, kwargs)
    })
}

/// `Popen.wait` and `Popen.communicate`, for a process a reader starts without `subprocess.run`.
pub(in super::super) unsafe extern "C" fn wait(data: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let shared = data.tuple_at(0)?;
        let function = data.tuple_at(1)?;
        let context = py.context(&shared.tuple_at(0)?)?;
        let Some(left) = context.and_then(|context| left(context.id)) else {
            return function.forward_keywords(&args, kwargs);
        };
        // Where the time stands in the positional arguments.
        let position: i64 = data.tuple_at(2)?.decode_json()?;
        let builtins = py.module("builtins")?;
        let keywords = copied(py, kwargs)?;
        let name = py.text("timeout")?;
        let count: i64 = builtins.method("len", &[&args])?.decode_json()?;
        let mut call = args.owned();
        let given = if count > position {
            let index = py.int(position as libc::c_long)?;
            let before = builtins.method("slice", &[&index])?;
            call = args.method("__getitem__", &[&before])?;
            args.tuple_at(position as isize)?
        } else {
            keywords.method("get", &[&name])?
        };
        // Zero ends a wait at once; only collecting a killed process gets a moment more.
        let process = args.tuple_at(0)?;
        let never = builtins.attr("False")?;
        let killed = builtins.method("getattr", &[&process, &py.text(KILLED)?, &never])?;
        let limit = if killed.truth()? { left.max(0.5) } else { left };
        let time = at_most(py, &given, limit)?;
        keywords.method("__setitem__", &[&name, &time])?;
        function.forward_keywords(&call, keywords.value)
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
        let context = py.context(&shared.tuple_at(0)?)?;
        let Some(context) = context.filter(|context| context.id > 0) else {
            return direct();
        };
        let held = py.holds()?;
        // Outside the lock only a reader that can fetch is kept, so a repeat does not.
        if !held && label != DECISIONS && label != GIT {
            return direct();
        }
        let builtins = py.module("builtins")?;
        let reader = args.tuple_at(0)?;
        let none = builtins.attr("None")?;
        let mut once = false;
        let identity = if label == DECISIONS {
            // A working-tree document is a file read; only the origin reader starts git.
            if !reader.attr("_from_origin")?.truth()? {
                return direct();
            }
            let path = reader.attr("_path")?;
            if held {
                // The protected reader's one own read of this document serves the request.
                once = true;
                let path = builtins.method("repr", &[&path])?;
                format!("{label} {}", py.decode(&path)?)
            } else {
                identity(py, &label, &py.arguments(&[&path])?, kwargs.as_ref())?
            }
        } else {
            // What the reader was asked, without the adapter instance.
            let after = builtins.method("slice", &[&py.int(1)?, &none])?;
            let asked = args.method("__getitem__", &[&after])?;
            identity(py, &label, &asked, kwargs.as_ref())?
        };
        let asked = (&function, &args, kwargs.as_ref());
        answer(py, &shared, &context, (&label, &identity, once), asked)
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
