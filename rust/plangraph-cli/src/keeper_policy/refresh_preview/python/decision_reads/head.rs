//! Tie the document a request read to a commit and ask for that commit again before COMMIT.
use super::{
    super::{batch::invoke, delivery::refused, MethodCall, MethodDef, Object, Python, Raw, Result},
    scoped,
};
use std::ptr;

static COMMIT: MethodDef = super::method(c"native_decision_commit", commit);
static DOCUMENT: MethodDef = MethodDef {
    name: c"native_decision_document".as_ptr(),
    call: MethodCall { keywords: document },
    flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
    doc: ptr::null(),
};

const UNREADABLE: &str = "could not read the decisions file (DecisionsFetchFailed)";
const THREE_MOVES: &str = "the decisions changed three times while this request ran, send it again";
const MOVED_LATE: &str = "the decisions changed while this request ran, send it again";
const READ_ERRORS: [&str; 2] = ["DecisionsFetchFailed", "DecisionsOriginUnreadable"];

/// Wrap the adapter's read and the database's transaction control.
pub(super) fn install(py: &Python) -> Result<()> {
    let adapters = py.module("plangraph.keeper.evidence_decisions")?;
    let adapter = adapters.attr("DecisionsAdapter")?;
    super::wrap(py, &adapter, "_read_document", &DOCUMENT)?;
    let database = py.module("plangraph.keeper.db_pg")?;
    super::wrap(py, &database.attr("PgConnection")?, "_control", &COMMIT)
}

/// Serve a request's read from a named commit, so the commit check knows what was used.
unsafe extern "C" fn document(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        if scoped(|scope| scope.adapter) != Some(adapter.value as usize) {
            return original.forward_keywords(&args, keywords);
        }
        let strict = !keywords.is_null() && {
            unsafe { (py.0.incref)(keywords) };
            let keywords = py.object(keywords, "read options")?;
            let get = keywords.attr("get")?;
            get.call(&[&py.text("_strict")?], &[])?.truth()?
        };
        // The snapshot asks leniently only right after a strict failure: do not fetch twice.
        if let Some(Some(class)) = scoped(|scope| scope.failed.take()) {
            if !strict {
                return unreadable(py, class);
            }
        }
        let errors = py.module("plangraph.keeper.evidence_decisions")?;
        let classes = [errors.attr(READ_ERRORS[0])?, errors.attr(READ_ERRORS[1])?];
        if original.forward_keywords(&args, keywords)?.is_none() {
            let pending = |class: &Object<'_>| unsafe { (py.0.error_matches)(class.value) != 0 };
            let failed = classes.iter().position(pending).filter(|_| strict);
            scoped(|scope| scope.failed = failed.map(|index| READ_ERRORS[index]));
            return Ok(None);
        }
        let Some((head, text)) = pinned(py, &adapter)? else {
            return unreadable(py, READ_ERRORS[1]);
        };
        // The first commit stays: a later read of a newer one counts as moved.
        scoped(|scope| {
            scope.head.get_or_insert(head);
        });
        Ok(Some(text))
    })
}

/// Raise one of the origin reader's errors, as its own failed read would.
fn unreadable<'py>(py: &'py Python, class: &str) -> Result<Option<Object<'py>>> {
    let kind = py
        .module("plangraph.keeper.evidence_decisions")?
        .attr(class)?;
    let error = kind.call(&[], &[])?;
    unsafe { (py.0.set_exception)(kind.value, error.value) };
    Ok(None)
}

/// The commit of origin/main and the document as that commit holds it.
fn pinned<'py>(py: &'py Python, adapter: &Object<'py>) -> Result<Option<(String, Object<'py>)>> {
    let path = adapter.attr("_path")?.method("resolve", &[])?;
    let name = py.decode(&path.attr("name")?)?;
    let thirty = py.int(30)?;
    let head = ["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"];
    let Some(head) = git(py, &path, &head, &thirty)? else {
        return Ok(None);
    };
    let head = py.decode(&head)?.trim().to_owned();
    let blob = format!("{head}:./{name}");
    let text = git(py, &path, &["cat-file", "blob", &blob], &thirty)?;
    Ok(text.map(|text| (head, text)))
}

/// Run one git command beside the document as the origin reader does; `None` when it fails.
fn git<'py>(
    py: &'py Python,
    path: &Object<'py>,
    args: &[&str],
    seconds: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let builtins = py.module("builtins")?;
    let parent = builtins.method("str", &[&path.attr("parent")?])?;
    let parent = py.decode(&parent)?;
    let command: Vec<&str> = ["git", "-C", &parent]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let adapters = py.module("plangraph.keeper.evidence_decisions")?;
    let environment = adapters.method("_origin_git_env", &[])?;
    let timing = py.module("plangraph.keeper.timing")?;
    let timeout = timing.method("io_timeout", &[seconds])?;
    let yes = builtins.attr("True")?;
    let run = py.module("subprocess")?.attr("run")?;
    let done = run.call_with_keywords_preserving(
        &[&py.json(&command)?],
        &[
            ("check", &yes),
            ("capture_output", &yes),
            ("env", &environment),
            ("timeout", &timeout),
        ],
    )?;
    let Some(done) = done else {
        py.clear_exception();
        return Ok(None);
    };
    let out = done.attr("stdout")?;
    let decode = out.attr("decode")?;
    let Some(text) = decode.call_preserving_error(&[], || Ok(()))? else {
        py.clear_exception();
        return Ok(None);
    };
    Ok(Some(text))
}

/// Whether the Keeper is recording a refusal, which grants nothing.
fn recording_a_refusal(py: &Python) -> Result<bool> {
    let handled = py.module("sys")?.method("exc_info", &[])?.tuple_at(1)?;
    let refusal = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let builtins = py.module("builtins")?;
    builtins
        .method("isinstance", &[&handled, &refusal])?
        .truth()
}

/// The remote's main now, asked with the time limit of the read.
fn remote_head(py: &Python, adapter: &Object<'_>) -> Result<Option<String>> {
    let path = adapter.attr("_path")?.method("resolve", &[])?;
    let limit = adapter.attr("_read_timeout_s")?;
    let ask = ["ls-remote", "origin", "refs/heads/main"];
    let Some(out) = git(py, &path, &ask, &limit)? else {
        return Ok(None);
    };
    Ok(py
        .decode(&out)?
        .split_whitespace()
        .next()
        .map(str::to_owned))
}

/// Before a request that used the decisions commits, make sure they still stand.
unsafe extern "C" fn commit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let used = scoped(|scope| scope.head.clone().filter(|_| scope.armed)).flatten();
        let used = match used {
            Some(head) if py.decode(&args.tuple_at(1)?)? == "commit" => head,
            _ => return original.forward_keywords(&args, ptr::null_mut()),
        };
        if recording_a_refusal(py)? {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let Some(address) = scoped(|scope| scope.adapter) else {
            return original.forward_keywords(&args, ptr::null_mut());
        };
        // The server holds its adapter for as long as it serves.
        unsafe { (py.0.incref)(address as Raw) };
        let adapter = py.object(address as Raw, "decisions adapter")?;
        let Some(now) = remote_head(py, &adapter)? else {
            return refused(py, "evidence_unverified", UNREADABLE);
        };
        if now == used {
            let done = original.forward_keywords(&args, ptr::null_mut())?;
            scoped(|scope| scope.committed |= done.is_some());
            return Ok(done);
        }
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
                // Not an `Exception`: it passes every handler and only rolls back.
                let builtins = py.module("builtins")?;
                let kind = builtins.attr("BaseException")?;
                unsafe { (py.0.set_exception)(kind.value, builtins.attr("None")?.value) };
                Ok(None)
            }
        }
    })
}
