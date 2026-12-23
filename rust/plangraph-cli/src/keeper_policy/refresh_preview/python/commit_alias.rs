//! Let the ordinary check of a `commit+ci` row read ids recorded before a history rewrite.
//! Only a refused row is checked again, with the project's commit map applied to its Git calls.
//! CI is still asked about the recorded commit, and an unreadable map keeps the refusal.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_commit_map::{is_oid, storage, Aliases};
use serde_json::Value;
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Mutex};

#[cfg(test)]
#[path = "commit_alias_tests.rs"]
mod tests;

static VERIFY: MethodDef = method(c"native_alias_verify", verify);
static GIT: MethodDef = method(c"native_alias_git", git_call);
static PULL: MethodDef = method(c"native_alias_pull", pull_lookup);
const INSTALLED: &str = "_native_commit_aliases";
/// The adapter methods the verifier hands a commit id to.
const GIT_METHODS: [&str; 5] = [
    "commit_exists",
    "is_ancestor",
    "trailers",
    "merge_plan_items",
    "merge_commit_of",
];

/// Where the project's commit map comes from.
pub(super) enum Source {
    /// The Keeper's own database, named by `PG_DSN` and `PG_SCHEMA`.
    Keeper(BTreeMap<String, String>),
    #[cfg(test)]
    Pairs(Vec<(String, String)>),
    #[cfg(test)]
    Broken,
}

static SOURCE: Mutex<Option<Source>> = Mutex::new(None);

thread_local! {
    /// The map of the row this thread is checking a second time.
    static SCOPE: RefCell<Option<Rc<Aliases>>> = const { RefCell::new(None) };
}

/// Apply one map to the Git calls of this thread until dropped.
struct Scope;

impl Scope {
    fn enter(aliases: Rc<Aliases>) -> Self {
        SCOPE.with(|scope| scope.replace(Some(aliases)));
        Self
    }

    fn current() -> Option<Rc<Aliases>> {
        SCOPE.with(|scope| scope.borrow().clone())
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        SCOPE.with(|scope| scope.replace(None));
    }
}

/// Read one project's map. A Keeper without database settings has none.
fn load(project: &str) -> std::result::Result<Aliases, String> {
    let env = match SOURCE
        .lock()
        .map_err(|_| "commit map source unusable")?
        .as_ref()
    {
        Some(Source::Keeper(env)) if env.contains_key("PG_DSN") => env.clone(),
        Some(Source::Keeper(_)) | None => return Ok(Aliases::default()),
        #[cfg(test)]
        Some(Source::Pairs(pairs)) => {
            return Aliases::from_pairs(pairs.iter().map(|(old, new)| (old, new)))
        }
        #[cfg(test)]
        Some(Source::Broken) => return Err("test map cannot be read".into()),
    };
    // The lock is released here, so one slow database read holds no other row.
    storage::read(&env, project, false)
}

impl Python {
    /// Name the database the running Keeper server uses, then wrap its evidence check.
    pub(in super::super) fn bind_commit_aliases(&self, server: &Object<'_>) -> Result<()> {
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        let config = server.attr_or_none("config")?;
        let options = config.attr_or_none("db_options")?;
        if options.truth()? {
            let options: Value = options.decode_json()?;
            for (option, name) in [("dsn", "PG_DSN"), ("schema", "PG_SCHEMA")] {
                if let Some(value) = options[option].as_str() {
                    env.insert(name.into(), value.into());
                }
            }
        }
        if env.contains_key("PG_DSN") && !env.contains_key("PG_SCHEMA") {
            let path = config.attr("db")?;
            let schema = self
                .module("plangraph.keeper.db_pg")?
                .method("derive_schema", &[&path])?;
            env.insert("PG_SCHEMA".into(), self.decode(&schema)?);
        }
        self.install_commit_aliases(Source::Keeper(env))
    }

    /// Select the map source and wrap the verifier once per interpreter.
    pub(super) fn install_commit_aliases(&self, source: Source) -> Result<()> {
        *SOURCE.lock().map_err(|_| "commit map source unusable")? = Some(source);
        let evidence = self.module("plangraph.keeper.evidence")?;
        if evidence.attr_or_none(INSTALLED)?.truth()? {
            return Ok(());
        }
        self.wrap_method(&evidence.attr("CommitCiVerifier")?, "verify", &VERIFY)?;
        let git = self
            .module("plangraph.keeper.evidence_git")?
            .attr("GitAdapter")?;
        for name in GIT_METHODS {
            self.wrap_method(&git, name, &GIT)?;
        }
        let ci = self
            .module("plangraph.keeper.evidence_ci")?
            .attr("CIAdapter")?;
        self.wrap_method(&ci, "merged_pr_for", &PULL)?;
        evidence.set(INSTALLED, &self.module("builtins")?.attr("True")?)
    }

    /// Replace a class method by a native one that receives the original as its payload.
    fn wrap_method(
        &self,
        class: &Object<'_>,
        name: &str,
        native: &'static MethodDef,
    ) -> Result<()> {
        let wrapper = self.scoped_callable(native, &class.attr(name)?)?;
        let bound = self
            .module("functools")?
            .method("partialmethod", &[&wrapper])?;
        class.set(name, &bound)
    }

    /// The call's arguments with every mapped commit id replaced.
    fn translated<'py>(&'py self, args: &Object<'py>, aliases: &Aliases) -> Result<Object<'py>> {
        let builtins = self.module("builtins")?;
        let count: usize = builtins.method("len", &[args])?.decode_json()?;
        let text = builtins.attr("str")?;
        let mut values = Vec::with_capacity(count);
        for index in 0..count {
            let value = args.tuple_at(index as isize)?;
            let replacement = if builtins.method("isinstance", &[&value, &text])?.truth()? {
                let given = self.decode(&value)?;
                aliases
                    .resolve(&given)
                    .filter(|new| is_oid(&given) && *new != given)
                    .map(|new| self.text(new))
                    .transpose()?
            } else {
                None
            };
            values.push(replacement.unwrap_or(value));
        }
        self.arguments(&values.iter().collect::<Vec<_>>())
    }

    /// Build the verifier's refusal for the recorded evidence reference.
    fn refusal<'py>(&'py self, detail: &str, reference: &Object<'py>) -> Result<Object<'py>> {
        let result = self
            .module("plangraph.keeper.evidence_types")?
            .attr("Result")?;
        result.call(
            &[
                &self.module("builtins")?.attr("False")?,
                &self.text(detail)?,
                reference,
            ],
            &[],
        )
    }
}

/// Every commit id the check of this row reads before it asks Git anything.
fn recorded(context: &Object<'_>, commit: &str) -> Result<Vec<String>> {
    let mut ids = vec![commit.to_owned()];
    let floor = context.attr_or_none("bind_floor_sha")?;
    let floors = context.attr_or_none("bind_floor_shas")?;
    if floor.truth()? {
        ids.extend(floor.decode_json::<Value>()?.as_str().map(str::to_owned));
    }
    if floors.truth()? {
        let floors: Value = floors.decode_json()?;
        let floors = floors.as_object().into_iter().flat_map(|map| map.values());
        ids.extend(floors.filter_map(|sha| sha.as_str().map(str::to_owned)));
    }
    Ok(ids)
}

/// Keep a passing answer; check a refused row once more through the project's map.
unsafe extern "C" fn verify(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(first) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if first.attr("ok")?.truth()? {
            return Ok(Some(first));
        }
        let none = py.module("builtins")?.attr("None")?;
        let field = |index, name: &str| -> Result<Option<String>> {
            let value = args
                .tuple_at(index)?
                .method("get", &[&py.text(name)?, &none])?;
            Ok(value.decode_json::<Value>()?.as_str().map(str::to_owned))
        };
        // A malformed row has already been refused by the verifier.
        let (Ok(Some(project)), Ok(Some(commit))) = (field(1, "project"), field(2, "commit"))
        else {
            return Ok(Some(first));
        };
        let reference = first.attr("ref")?;
        let aliases = match py.native(|| load(&project)) {
            Ok(aliases) => Rc::new(aliases),
            Err(_) => {
                let detail: String = first.attr("detail")?.decode_json()?;
                let detail = format!(
                    "{detail}; commit map unavailable, so a rewritten commit id cannot be resolved"
                );
                return py.refusal(&detail, &reference).map(Some);
            }
        };
        if aliases.resolve(&commit).is_none() {
            let detail = format!("commit {commit} was removed by the history rewrite");
            return py.refusal(&detail, &reference).map(Some);
        }
        let ids = recorded(&args.tuple_at(3)?, &commit)?;
        if !ids.iter().any(|sha| aliases.mentions(sha)) {
            return Ok(Some(first));
        }
        let _scope = Scope::enter(aliases);
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Hand the Git adapter the rewritten names while a row is checked a second time.
unsafe extern "C" fn git_call(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let args = match Scope::current() {
            Some(aliases) => py.translated(&args, &aliases)?,
            None => args,
        };
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// The forge recorded the merge id from before the rewrite; ask for that one first.
unsafe extern "C" fn pull_lookup(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if let Some(aliases) = Scope::current() {
            let merge = py.decode(&args.tuple_at(2)?)?;
            for before in aliases.originals(&merge) {
                let call = py.arguments(&[
                    &args.tuple_at(0)?,
                    &args.tuple_at(1)?,
                    &py.text(before)?,
                    &args.tuple_at(3)?,
                ])?;
                let Some(found) = original.forward_preserving_error(&call, || Ok(()))? else {
                    return Ok(None);
                };
                if found.truth()? {
                    return Ok(Some(found));
                }
            }
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}
