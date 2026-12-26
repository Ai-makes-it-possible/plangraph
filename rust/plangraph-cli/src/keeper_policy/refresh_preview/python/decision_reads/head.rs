//! Tie the document a request read to a commit and ask for that commit again before COMMIT.
use super::{
    super::{batch::invoke, delivery::refused, MethodCall, MethodDef, Object, Python, Raw, Result},
    scoped,
};
use std::ptr;

static COMMIT: MethodDef = super::method(c"native_decision_commit", commit);
static DOCUMENT: MethodDef = keywords(c"native_decision_document", document);
static TAKEN: MethodDef = keywords(c"native_decision_taken", taken);

const FETCH_FAILED: &str = "DecisionsFetchFailed";
pub(super) const UNREAD: &str = "DecisionsOriginUnreadable";
const UNREADABLE: &str = "could not read the decisions file (DecisionsFetchFailed)";
const UNCHECKED: &str = "the decisions could not be checked, send it again";
const THREE_MOVES: &str = "the decisions changed three times while this request ran, send it again";
const MOVED_LATE: &str = "the decisions changed while this request ran, send it again";
/// The limit of the one question asked while the request holds the lock.
pub(in crate::keeper_policy::refresh_preview::python) const UNDER_LOCK_SECONDS: i32 = 5;
/// The class of this code's own signal, kept where the commit hook finds it.
const SIGNAL: &str = "_NativeDecisionsMoved";

const fn keywords(
    name: &'static std::ffi::CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 0x0001 | 0x0002, // METH_VARARGS | METH_KEYWORDS
        doc: ptr::null(),
    }
}

/// Wrap the adapter's reads and the database's transaction control.
pub(super) fn install(py: &Python) -> Result<()> {
    let adapters = py.module("plangraph.keeper.evidence_decisions")?;
    let adapter = adapters.attr("DecisionsAdapter")?;
    super::wrap(py, &adapter, "_read_document", &DOCUMENT)?;
    super::wrap(py, &adapter, "_document", &TAKEN)?;
    let database = py.module("plangraph.keeper.db_pg")?;
    let builtins = py.module("builtins")?;
    // Not an `Exception`: it passes every handler and only rolls back.
    let bases = py.arguments(&[&builtins.attr("BaseException")?])?;
    let signal = builtins.method("type", &[&py.text(SIGNAL)?, &bases, &py.dict()?])?;
    database.set(SIGNAL, &signal)?;
    super::wrap(py, &database.attr("PgConnection")?, "_control", &COMMIT)
}

/// The class raised when the head moved; nothing else raises it.
pub(super) fn moved_signal(py: &Python) -> Result<Object<'_>> {
    py.module("plangraph.keeper.db_pg")?.attr(SIGNAL)
}

/// Serve a request's read from a named commit, so the commit check knows what was read.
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
        // The answer must not retry its preload under the lock. Other verbs can retry strictly.
        let failed = scoped(|scope| {
            if scope.keep_failed_read {
                scope.failed
            } else {
                scope.failed.take().filter(|_| !strict)
            }
        });
        if let Some(Some(class)) = failed {
            return unreadable(py, class);
        }
        match read_at_a_commit(py, &adapter)? {
            Ok(Document { head, text, .. }) => {
                // The first commit stays: a later read of a newer one counts as moved.
                scoped(|scope| {
                    scope.head.get_or_insert(head);
                });
                Ok(Some(text))
            }
            Err(class) => {
                scoped(|scope| scope.failed = strict.then_some(class));
                unreadable(py, class)
            }
        }
    })
}

/// Note that the running verb took the document: only then does its commit ask for the head.
unsafe extern "C" fn taken(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        let reply = original.forward_keywords(&args, keywords)?;
        let adapter = args.tuple_at(0)?.value as usize;
        if reply.is_some() {
            scoped(|scope| scope.used |= scope.armed && scope.adapter == adapter);
        }
        Ok(reply)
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

/// Where git runs for the document, the document's name there, and the environment.
struct Beside<'py> {
    py: &'py Python,
    directory: String,
    name: String,
    environment: Object<'py>,
}

impl<'py> Beside<'py> {
    fn new(py: &'py Python, adapter: &Object<'py>) -> Result<Self> {
        let adapters = py.module("plangraph.keeper.evidence_decisions")?;
        let environment = adapters.method("_origin_git_env", &[])?;
        let path = adapter.attr("_path")?.method("resolve", &[])?;
        let builtins = py.module("builtins")?;
        let parent = builtins.method("str", &[&path.attr("parent")?])?;
        Ok(Self {
            py,
            directory: py.decode(&parent)?,
            name: py.decode(&path.attr("name")?)?,
            environment,
        })
    }

    /// Run one git command as the origin reader does; `None` when it fails.
    fn git(&self, args: &[&str], seconds: i32) -> Result<Option<Object<'py>>> {
        let py = self.py;
        let command: Vec<&str> = ["git", "-C", &self.directory]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let timing = py.module("plangraph.keeper.timing")?;
        let timeout = timing.method("io_timeout", &[&py.int(seconds.into())?])?;
        let yes = py.module("builtins")?.attr("True")?;
        let run = py.module("subprocess")?.attr("run")?;
        let done = run.call_with_keywords_preserving(
            &[&py.json(&command)?],
            &[
                ("check", &yes),
                ("capture_output", &yes),
                ("env", &self.environment),
                ("timeout", &timeout),
            ],
        )?;
        let Some(done) = done else {
            py.clear_exception();
            return Ok(None);
        };
        let decode = done.attr("stdout")?.attr("decode")?;
        let text = decode.call_preserving_error(&[], || Ok(()))?;
        if text.is_none() {
            py.clear_exception();
        }
        Ok(text)
    }
}

/// Run `work` with all its git commands inside one limit of `seconds`.
fn within<'py, T>(
    py: &'py Python,
    seconds: &Object<'py>,
    work: impl FnOnce(&dyn Fn() -> Result<bool>) -> Result<T>,
) -> Result<T> {
    let timing = py.module("plangraph.keeper.timing")?;
    let budget = timing.method("io_budget", &[seconds])?;
    py.with(&budget, |_| {
        let one = py.int(1)?;
        work(&|| Ok(!timing.method("io_timeout", &[&one])?.truth()?))
    })
}

/// A protected document and the origin to check before using it for a write.
pub(in crate::keeper_policy::refresh_preview::python) struct Document<'py> {
    head: String,
    pub(in crate::keeper_policy::refresh_preview::python) text: Object<'py>,
    origin: Beside<'py>,
}

impl Document<'_> {
    /// Confirm the observed commit without another fetch or credential lookup.
    pub(in crate::keeper_policy::refresh_preview::python) fn is_current(&self) -> Result<bool> {
        let py = self.origin.py;
        within(py, &py.int(UNDER_LOCK_SECONDS.into())?, |over| {
            Ok(self
                .origin
                .remote_head(over)?
                .is_ok_and(|head| head == self.head))
        })
    }
}

/// One read of the document and of the commit that holds it, inside the adapter's time limit.
/// A failure is the name of the origin reader's error for the step that failed.
pub(in crate::keeper_policy::refresh_preview::python) fn read_at_a_commit<'py>(
    py: &'py Python,
    adapter: &Object<'py>,
) -> Result<std::result::Result<Document<'py>, &'static str>> {
    let timing = py.module("plangraph.keeper.timing")?;
    let limit = timing.method("io_timeout", &[&adapter.attr("_read_timeout_s")?])?;
    within(py, &limit, |over| {
        let at = Beside::new(py, adapter)?;
        if at.git(&["rev-parse", "--show-toplevel"], 30)?.is_none() {
            return Ok(Err(UNREAD));
        }
        let fetch = [
            "fetch",
            "origin",
            "+refs/heads/main:refs/remotes/origin/main",
        ];
        if at.git(&fetch, 60)?.is_none() {
            return Ok(Err(FETCH_FAILED));
        }
        let main = ["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"];
        let Some(head) = at.git(&main, 30)? else {
            return Ok(Err(UNREAD));
        };
        let head = py.decode(&head)?.trim().to_owned();
        let blob = format!("{head}:./{}", at.name);
        let Some(text) = at.git(&["cat-file", "blob", &blob], 30)? else {
            return Ok(Err(UNREAD));
        };
        Ok(if over()? {
            Err(UNREAD)
        } else {
            Ok(Document {
                head,
                text,
                origin: at,
            })
        })
    })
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

type Head = std::result::Result<String, (&'static str, &'static str)>;

impl Beside<'_> {
    /// The remote's main now, using the environment prepared for this origin.
    fn remote_head(&self, over: &dyn Fn() -> Result<bool>) -> Result<Head> {
        let ask = ["ls-remote", "origin", "refs/heads/main"];
        let head = match self.git(&ask, UNDER_LOCK_SECONDS)? {
            // The pattern also matches longer names that end in it.
            Some(out) => self
                .py
                .decode(&out)?
                .lines()
                .find_map(|line| line.strip_suffix("\trefs/heads/main"))
                .map(str::to_owned),
            None => None,
        };
        // Asked after an answer too: git's own clock starts late, so it can answer past the limit.
        Ok(if over()? {
            Err(("conflict", UNCHECKED))
        } else {
            head.ok_or(("evidence_unverified", UNREADABLE))
        })
    }
}

/// Before a request that took the decisions commits, make sure they still stand.
unsafe extern "C" fn commit(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if scoped(|scope| scope.armed) != Some(true) || py.decode(&args.tuple_at(1)?)? != "commit" {
            return original.forward_keywords(&args, ptr::null_mut());
        }
        let used = scoped(|scope| scope.head.clone().filter(|_| scope.used)).flatten();
        let used = match used {
            Some(head) if !recording_a_refusal(py)? => Some(head),
            _ => None,
        };
        if let Some(used) = used {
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
        let done = original.forward_keywords(&args, ptr::null_mut())?;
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
