//! Tie the document a request read to a commit and ask for that commit again before COMMIT.
use super::{
    super::{batch::invoke, delivery::refused, MethodCall, MethodDef, Object, Python, Raw, Result},
    ledger, scoped,
};
use std::{collections::BTreeMap, ptr, sync::LazyLock};
mod fence;
mod protected;
pub(in crate::keeper_policy::refresh_preview) use protected::{configured_origin, ProofMode};

static COMMIT: MethodDef = keywords(c"native_decision_commit", fence::commit);
static DOCUMENT: MethodDef = keywords(c"native_decision_document", document);
static TAKEN: MethodDef = keywords(c"native_decision_taken", taken);
static ROWS: MethodDef = keywords(c"native_decision_rows", rows);
static FIELDS: MethodDef = keywords(c"native_decision_fields", fields);
static CUTOFF: MethodDef = keywords(c"native_decision_cutoff", cutoff);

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
    super::wrap(py, &adapter, "_rows", &ROWS)?;
    super::wrap(py, &adapter, "fields", &FIELDS)?;
    super::wrap(py, &adapter, "seat_waiver_cutoff", &CUTOFF)?;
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
        let check_rows = checks_rows(&adapter);
        let decision = scoped(|scope| {
            if scope.adapter == adapter.value as usize {
                scope.decision.clone()
            } else {
                None
            }
        })
        .flatten();
        if let Some(config) = ledger::config(&adapter)? {
            return match ledger::document(py, &config) {
                Ok((head, text)) => {
                    let Some(text) =
                        decision_prose_for(py, &text, decision.as_deref(), check_rows)?
                    else {
                        return Ok(None);
                    };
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
                let Some(text) = decision_prose_for(py, &text, decision.as_deref(), check_rows)?
                else {
                    scoped(|scope| scope.failed = strict.then_some(UNREAD));
                    return Ok(None);
                };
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

/// Preserve frozen row and header interpretation after validating the same pinned bytes.
fn decision_prose_for<'py>(
    py: &'py Python,
    text: &Object<'py>,
    decision: Option<&str>,
    check_rows: bool,
) -> Result<Option<Object<'py>>> {
    let text = py.decode(text)?;
    let log = match crate::decision_ledger::DecisionLog::parse(&text) {
        Ok(log) => log,
        Err(reason) => {
            eprintln!("keeper: {reason}");
            return unreadable(py, UNREAD);
        }
    };
    let agreed = if let Some(id) = decision {
        decision_agrees(py, &log, id)?
    } else {
        check_rows || (log.same_authority_tables() && log.retired() == log.legacy_retired())
    };
    if !agreed {
        eprintln!("keeper: historical and validated decisions disagree or lack active authority");
        return unreadable(py, UNREAD);
    }
    py.text(&text).map(Some)
}

/// Preserve the named row, its historical fields and its retirement in both readers.
fn decision_agrees(
    py: &Python,
    log: &crate::decision_ledger::DecisionLog<'_>,
    id: &str,
) -> Result<bool> {
    use crate::decision_ledger::{is_retired, self_retired};
    use crate::keeper_policy::refresh_preview::decision_row::{named_fields, DecisionRowViews};
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let canonical = module
        .attr("DecisionsAdapter")?
        .method("_canonical", &[&py.text(id)?])?;
    let Some(id): Option<String> = canonical.decode_json()? else {
        return Ok(false);
    };
    let views = DecisionRowViews::parse(py, &module, log)?;
    let Ok(line) = views.unique(&id) else {
        return Ok(false);
    };
    if is_retired(&log.authorization_retired(), &id)
        || self_retired(line.split('|').nth(3).unwrap_or_default())
        || views.frozen_retired(py, &module, &canonical)?
    {
        return Ok(false);
    }
    Ok(named_fields(py, &module, log.raw(), &canonical)?
        == named_fields(py, &module, &log.adapter_prose(), &canonical)?)
}

/// The wrappers apply only to the adapter pinned by this request.
fn checks_rows(adapter: &Object<'_>) -> bool {
    scoped(|scope| scope.check_rows && scope.adapter == adapter.value as usize).unwrap_or(false)
}

fn pinned_text(py: &Python, adapter: &Object<'_>) -> Result<String> {
    let yes = py.module("builtins")?.attr("True")?;
    let text = adapter.attr("_document")?.call(&[], &[("_strict", &yes)])?;
    py.decode(&text)
}

/// Filter each historical row before a predicate can consume it as evidence.
unsafe extern "C" fn rows(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let reply = original.forward_keywords(&args, keywords)?;
        let adapter = args.tuple_at(0)?;
        if !checks_rows(&adapter) {
            return Ok(reply);
        }
        let Some(rows) = reply else {
            return Ok(None);
        };
        checked_rows(py, &rows, &pinned_text(py, &adapter)?).map(Some)
    })
}

fn checked_rows<'py>(py: &'py Python, rows: &Object<'py>, text: &str) -> Result<Object<'py>> {
    use crate::decision_ledger::{is_retired, self_retired, DecisionLog};
    use crate::keeper_policy::refresh_preview::decision_row::DecisionRowViews;

    let log = DecisionLog::parse(text)?;
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let views = DecisionRowViews::parse(py, &module, &log)?;
    let retired = log.authorization_retired();
    let historic: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    let filtered = rows.method("copy", &[])?;
    for id in historic.keys() {
        let safe = views.unique(id).is_ok_and(|line| {
            !is_retired(&retired, id) && !self_retired(line.split('|').nth(3).unwrap_or_default())
        });
        if !safe {
            filtered.method("pop", &[&py.text(id)?])?;
        }
    }
    Ok(filtered)
}

/// Named fields must agree when they are read for the actual evidence ID.
unsafe extern "C" fn fields(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        if checks_rows(&adapter) {
            let text = pinned_text(py, &adapter)?;
            let log = crate::decision_ledger::DecisionLog::parse(&text)?;
            let id = py.decode(&args.tuple_at(1)?)?;
            if !decision_agrees(py, &log, &id)? {
                return Ok(Some(py.dict()?));
            }
        }
        original.forward_keywords(&args, keywords)
    })
}

/// Compare only the cutoff rule when a merged-seat waiver actually reads it.
unsafe extern "C" fn cutoff(original: Raw, args: Raw, keywords: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let adapter = args.tuple_at(0)?;
        if checks_rows(&adapter) {
            static RULE: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(r"^\s*\|\s*`?3\.37`?\s*\|").unwrap());
            let text = pinned_text(py, &adapter)?;
            let log = crate::decision_ledger::DecisionLog::parse(&text)?;
            let range = |line: &str| line.as_bytes().as_ptr_range();
            if !log
                .legacy_lines()
                .filter(|line| RULE.is_match(line))
                .map(range)
                .eq(log.lines().filter(|line| RULE.is_match(line)).map(range))
            {
                return unreadable(py, UNREAD);
            }
        }
        original.forward_keywords(&args, keywords)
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
    environment: Option<Object<'py>>,
}

impl<'py> Beside<'py> {
    fn new(py: &'py Python, adapter: &Object<'py>) -> Result<Self> {
        Self::configured(py, adapter, false)
    }

    fn configured(py: &'py Python, adapter: &Object<'py>, native: bool) -> Result<Self> {
        let environment = if native {
            None
        } else {
            let adapters = py.module("plangraph.keeper.evidence_decisions")?;
            Some(adapters.method("_origin_git_env", &[])?)
        };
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
        let Some(environment) = &self.environment else {
            let deadline = std::time::Duration::try_from_secs_f64(timeout.decode_json::<f64>()?)
                .map_err(|error| error.to_string())?;
            let global = std::env::var("GIT_CONFIG_GLOBAL").ok();
            return crate::decision_ledger::transfer::isolated_data_origin_bytes(
                std::path::Path::new(&self.directory),
                args,
                deadline,
                global.as_deref(),
            )
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|text| py.text(&text))
            .transpose();
        };
        let yes = py.module("builtins")?.attr("True")?;
        let run = py.module("subprocess")?.attr("run")?;
        let done = run.call_with_keywords_preserving(
            &[&py.json(&command)?],
            &[
                ("check", &yes),
                ("capture_output", &yes),
                ("env", environment),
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
    pub(in crate::keeper_policy::refresh_preview) head: String,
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
    read_origin(py, adapter)
}

/// Pin the Git log at the tip returned by the current fetch.
fn read_origin<'py>(
    py: &'py Python,
    adapter: &Object<'py>,
) -> Result<std::result::Result<Document<'py>, &'static str>> {
    let timing = py.module("plangraph.keeper.timing")?;
    let limit = timing.method("io_timeout", &[&adapter.attr("_read_timeout_s")?])?;
    within(py, &limit, |over| {
        let at = Beside::new(py, adapter)?;
        if at.git(&["rev-parse", "--show-toplevel"], 30.0)?.is_none() {
            return Ok(Err(UNREAD));
        }
        let head = match at.fetch_tip(60.0)? {
            Ok(head) => head,
            Err(reason) => return Ok(Err(reason)),
        };
        let Some(text) = at.blob(&head)? else {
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

const TRACKING_MAIN: &str = "refs/remotes/origin/main";

impl<'py> Beside<'py> {
    /// Trust the tip reported by this fetch even if a concurrent fetch moves the tracking ref.
    fn fetch_tip(&self, seconds: f64) -> Result<std::result::Result<String, &'static str>> {
        let Some(output) = self.git(
            &[
                "fetch",
                "--porcelain",
                "--verbose",
                "--no-tags",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
            seconds,
        )?
        else {
            return Ok(Err(FETCH_FAILED));
        };
        let output = self.py.decode(&output)?;
        Ok(output
            .lines()
            .find_map(|line| {
                let (update, reference) = line.rsplit_once(' ')?;
                let (_, tip) = update.rsplit_once(' ')?;
                (reference == TRACKING_MAIN && crate::land::chain::full_sha(tip))
                    .then(|| tip.to_owned())
            })
            .ok_or(UNREAD))
    }

    /// Read the configured log byte for byte at the pinned commit.
    fn blob(&self, head: &str) -> Result<Option<Object<'py>>> {
        self.git(&["cat-file", "blob", &self.blob_spec(head)], 30.0)
    }

    /// Address the configured log relative to Git's working directory.
    fn blob_spec(&self, head: &str) -> String {
        format!("{head}:./{}", self.name)
    }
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
#[path = "head_tests.rs"]
mod tests;
