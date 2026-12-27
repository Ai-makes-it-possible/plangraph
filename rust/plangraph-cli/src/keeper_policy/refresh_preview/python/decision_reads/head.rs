//! Tie the document a request read to a commit and ask for that commit again before COMMIT.
use super::{
    super::{batch::invoke, delivery::refused, MethodCall, MethodDef, Object, Python, Raw, Result},
    ledger, scoped,
};
use std::ptr;
mod fence;

static COMMIT: MethodDef = keywords(c"native_decision_commit", fence::commit);
static DOCUMENT: MethodDef = keywords(c"native_decision_document", document);
static TAKEN: MethodDef = keywords(c"native_decision_taken", taken);

const FETCH_FAILED: &str = "DecisionsFetchFailed";
const UNREAD: &str = "DecisionsOriginUnreadable";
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
    super::wrap(py, &database.attr("PgConnection")?, "execute", &COMMIT)
}

/// The class raised when the head moved; nothing else raises it.
pub(super) fn moved_signal(py: &Python) -> Result<Object<'_>> {
    py.module("plangraph.keeper.db_pg")?.attr(SIGNAL)
}

/// Serve a request's read from a named commit, so the commit check knows what was read.
unsafe extern "C" fn document(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        if let Some(config) = ledger::config(&adapter)? {
            return match ledger::document(py, &config) {
                Ok((head, text)) => {
                    scoped(|scope| {
                        scope.head.get_or_insert(head);
                        scope.used |= scope.armed;
                    });
                    Ok(Some(text))
                }
                Err(_) => unreadable(py, FETCH_FAILED),
            };
        }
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
        let adapter = args.tuple_at(0)?.value as usize;
        let reply = original.forward_keywords(&args, keywords)?;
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
    fn git(&self, args: &[&str], seconds: f64) -> Result<Option<Object<'py>>> {
        let py = self.py;
        let command: Vec<&str> = ["git", "-C", &self.directory]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        let timing = py.module("plangraph.keeper.timing")?;
        let timeout = timing.method("io_timeout", &[&py.json(&seconds)?])?;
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
pub(in crate::keeper_policy::refresh_preview) struct Document<'py> {
    head: String,
    pub(in crate::keeper_policy::refresh_preview) text: Object<'py>,
    origin: Origin<'py>,
}

/// The authority that supplied a document and can confirm its current position.
enum Origin<'py> {
    Git(Beside<'py>),
    Keeper(&'py Python, Object<'py>),
}

impl Document<'_> {
    /// Confirm the observed commit without another fetch or credential lookup.
    pub(in crate::keeper_policy::refresh_preview::python) fn is_current(&self) -> Result<bool> {
        match &self.origin {
            Origin::Git(origin) => {
                let py = origin.py;
                within(py, &py.int(UNDER_LOCK_SECONDS.into())?, |over| {
                    Ok(origin
                        .remote_head(over)?
                        .is_ok_and(|head| head == self.head))
                })
            }
            Origin::Keeper(py, config) => {
                use super::super::decision_rows::{connection, store};
                py.with(&connection(py, config)?, |conn| {
                    Ok(ledger::stamp(&store::head(py, &conn)?) == self.head)
                })
            }
        }
    }
}

/// One read of the document and of the commit that holds it, inside the adapter's time limit.
/// A failure is the name of the origin reader's error for the step that failed.
pub(in crate::keeper_policy::refresh_preview::python) fn read_at_a_commit<'py>(
    py: &'py Python,
    adapter: &Object<'py>,
) -> Result<std::result::Result<Document<'py>, &'static str>> {
    if let Some(config) = ledger::config(adapter)? {
        return Ok(ledger::document(py, &config)
            .map(|(head, text)| Document {
                head,
                text,
                origin: Origin::Keeper(py, config),
            })
            .map_err(|_| FETCH_FAILED));
    }
    read_origin(py, adapter, false)
}

/// Pin the Git log and report whether it was read from a fresh fetch.
pub(in crate::keeper_policy::refresh_preview) fn read_origin<'py>(
    py: &'py Python,
    adapter: &Object<'py>,
    allow_cached: bool,
) -> Result<std::result::Result<Document<'py>, &'static str>> {
    let timing = py.module("plangraph.keeper.timing")?;
    let limit = timing.method("io_timeout", &[&adapter.attr("_read_timeout_s")?])?;
    let fetch_limit = if allow_cached {
        // Leave half the startup budget for reading the tracking ref if a fetch stalls.
        (limit.decode_json::<f64>()? / 2.0).min(60.0)
    } else {
        60.0
    };
    within(py, &limit, |over| {
        let at = Beside::new(py, adapter)?;
        if at.git(&["rev-parse", "--show-toplevel"], 30.0)?.is_none() {
            return Ok(Err(UNREAD));
        }
        let fetch = [
            "fetch",
            "origin",
            "+refs/heads/main:refs/remotes/origin/main",
        ];
        if at.git(&fetch, fetch_limit)?.is_none() {
            if !allow_cached {
                return Ok(Err(FETCH_FAILED));
            }
            eprintln!("keeper: decisions origin/main fetch failed at startup; checking the last fetched tracking ref");
        }
        let main = ["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"];
        let Some(head) = at.git(&main, 30.0)? else {
            return Ok(Err(UNREAD));
        };
        let head = py.decode(&head)?.trim().to_owned();
        let blob = format!("{head}:./{}", at.name);
        let Some(text) = at.git(&["cat-file", "blob", &blob], 30.0)? else {
            return Ok(Err(UNREAD));
        };
        Ok(if over()? {
            Err(UNREAD)
        } else {
            Ok(Document {
                head,
                text,
                origin: Origin::Git(at),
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
        let head = match self.git(&ask, UNDER_LOCK_SECONDS.into())? {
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        keeper_policy::refresh_preview::daemon::test_support::interpreter_with, land::git,
    };
    use std::fs;

    /// Startup reads the last tracking commit when a stalled fetch consumes its own budget.
    #[test]
    fn startup_uses_the_tracking_ref_after_a_stalled_fetch() {
        let Some(py) = interpreter_with(
            module_path!(),
            "startup_uses_the_tracking_ref_after_a_stalled_fetch",
            |child| {
                let bin = tempfile::tempdir().unwrap();
                let git =
                    pg_worker_core::env_check::find_cli("git", std::env::var_os("PATH").as_deref())
                        .unwrap();
                pg_worker_core::executable_test_support::write_private_executable(
                    bin.path().join("git"),
                    format!("#!/bin/sh\ncase \" $* \" in *' fetch '*) exec sleep 8;; esac\nexec \"{}\" \"$@\"\n", git.display()),
                );
                let path = std::env::var_os("PATH").unwrap();
                child.env(
                    "PATH",
                    std::env::join_paths(
                        std::iter::once(bin.path().to_owned()).chain(std::env::split_paths(&path)),
                    )
                    .unwrap(),
                );
                bin
            },
        ) else {
            return;
        };

        let repo = tempfile::tempdir().unwrap();
        let path = repo.path().join("decisions.md");
        let log = "| D-42 | demo | Cached decision. | fixture | |\n";
        fs::write(&path, log).unwrap();
        for args in [
            &["init", "-qb", "main"][..],
            &["add", "decisions.md"],
            &["commit", "-qm", "fixture"],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            git::out(repo.path(), args).unwrap();
        }
        let expected_head = git::out(repo.path(), &["rev-parse", "HEAD"]).unwrap();
        let adapter = py
            .module("types")
            .unwrap()
            .method("SimpleNamespace", &[])
            .unwrap();
        let path = py
            .module("pathlib")
            .unwrap()
            .method("Path", &[&py.text(path.to_str().unwrap()).unwrap()])
            .unwrap();
        adapter.set("_path", &path).unwrap();
        adapter.set("_read_timeout_s", &py.int(4).unwrap()).unwrap();
        let document = read_origin(&py, &adapter, true).unwrap().unwrap();
        assert_eq!(document.head, expected_head);
        assert_eq!(py.decode(&document.text).unwrap(), log);
    }
}
