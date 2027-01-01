//! The keeper Postgres schema version of a git revision, read from the frozen tree.
//!
//! An increase in the startup minimum holds ordinary refresh and release. An increase in either the
//! minimum or the latest installable version requires `MIGRATION <version>` in the GO for the train
//! (LE-KEEPER-SCHEMA-TRAIN-LANDS-WITHOUT-MIGRATION-FIELD).
//!
//! The frozen registry is read by `registry_version` of `schema_pg.py` (a Python AST read that never
//! executes the file). The retired batch land gate reads only that registry. The active gate also
//! reads the additive native migration. The binary carries its own copy of the registry reader (like the workflow
//! pin of `go_verify`) and runs only that function in an isolated interpreter, so it needs no checkout of
//! `plangraph` on the Python path and never runs code of the revision under test.
use super::git;
use crate::keeper_deployment_schema as native;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Stdio};

/// The file whose `MIGRATIONS` registry defines the version.
pub const SCHEMA_PATH: &str = "src/plangraph/keeper/schema_pg.py";

/// Give operators the restart command for the schema being installed.
pub(super) fn restart_command(version: u32) -> &'static str {
    if (native::VERSION..=native::LATEST).contains(&version) {
        "plangraph keeper-restart --deployment-state --apply --go DECISION PR REPOSITORY HEAD --backup-dir DIR --backup-dsn-file FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE"
    } else {
        "plangraph keeper-restart CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE"
    }
}

/// The text of that file as built into this binary; only its `registry_version` function is run.
const READER_SOURCE: &str = include_str!("../../../../src/plangraph/keeper/schema_pg.py");

/// Read the schema version shipped with this binary through the registry's own reader.
pub(crate) fn compiled_version() -> Result<u32, String> {
    parse_latest(&|| crate::base_fresh::python_command(None), READER_SOURCE)
        .map(|legacy| legacy.max(native::VERSION))
}

/// Reads `{"reader": <file text>, "text": <registry text>}` from stdin, runs `registry_version` of the first
/// on the second and prints the version, or exits with the reason.
const LOADER: &str = "import ast, json, sys\nrequest = json.load(sys.stdin)\nnode = next(n for n in ast.parse(request['reader']).body if isinstance(n, ast.FunctionDef) and n.name == 'registry_version')\nnamespace = {'ast': ast}\nexec(compile(ast.Module([node], []), 'registry_version', 'exec'), namespace)\ntry:\n    print(namespace['registry_version'](request['text']))\nexcept ValueError as exc:\n    sys.exit(str(exc))\n";

/// The version of the registry in `text` (the contents of `SCHEMA_PATH`), asked of the shared reader.
pub fn parse_latest(python: &dyn Fn() -> Command, text: &str) -> Result<u32, String> {
    let request = serde_json::json!({"reader": READER_SOURCE, "text": text}).to_string();
    let mut child = python()
        .args(["-I", "-c", LOADER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("the keeper registry reader is unavailable: {e}"))?;
    pg_worker_core::host_command::feed_stdin(
        &mut child
            .stdin
            .take()
            .ok_or("no stdin for the registry reader")?,
        request.as_bytes(),
    )
    .map_err(|e| format!("the keeper registry reader: {e}"))?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u32>()
        .map_err(|e| format!("the keeper registry reader printed no version: {e}"))
}

/// The startup minimum at `rev`, or 0 when an existing commit has no schema file.
pub fn at(repo: &Path, rev: &str, python: &dyn Fn() -> Command) -> Result<u32, String> {
    versions_at(repo, rev, python, SchemaFields::Required).map(|(version, _)| version)
}

enum SchemaFields {
    Required,
    Both,
}

/// Read the startup minimum and, for migration approval, the installable version.
fn versions_at(
    repo: &Path,
    rev: &str,
    python: &dyn Fn() -> Command,
    fields: SchemaFields,
) -> Result<(u32, u32), String> {
    git::out(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("{rev} is not a commit of this repository"))?;
    let spec = format!("{rev}:{SCHEMA_PATH}");
    if !git::run(repo, None, &["cat-file", "-e", &spec])?
        .status
        .success()
    {
        return Ok((0, 0));
    }
    let text = String::from_utf8_lossy(&git::bytes(repo, &["show", &spec])?).into_owned();
    let legacy = parse_latest(python, &text)
        .map_err(|e| format!("keeper migration version is unreadable at {rev}: {e}"))?;
    let path = format!("{rev}:{}", native::PATH);
    if !git::run(repo, None, &["cat-file", "-e", &path])?
        .status
        .success()
    {
        return Ok((legacy, legacy));
    }
    let content = git::bytes(repo, &["show", &path])?;
    let unreadable =
        |name| format!("native Keeper migration version {name} is unreadable at {rev}");
    let source = std::str::from_utf8(&content).map_err(|_| unreadable("declaration"))?;
    let read = |name| {
        source
            .lines()
            .find_map(|line| {
                let rest = line.strip_prefix("pub const ")?.strip_prefix(name)?;
                (rest.is_empty() || rest.starts_with(|ch: char| ch == ':' || ch.is_whitespace()))
                    .then_some(rest)
            })
            .map(|value| {
                value
                    .strip_prefix(": u32 = ")
                    .and_then(|value| value.strip_suffix(';'))
                    .and_then(|value| value.parse::<u32>().ok())
                    .ok_or_else(|| unreadable(name))
            })
            .transpose()
    };
    let version = read("VERSION")?.ok_or_else(|| unreadable("VERSION"))?;
    if version <= legacy {
        return Err(format!(
            "native Keeper migration version {version} overlaps the legacy registry at {rev}"
        ));
    }
    let latest = match fields {
        SchemaFields::Required => version,
        SchemaFields::Both => read("LATEST")?.unwrap_or(version),
    };
    if latest < version {
        return Err(format!(
            "native Keeper migration LATEST {latest} is below VERSION {version} at {rev}"
        ));
    }
    Ok((version, latest))
}

/// The schema evidence at the train's pinned revisions. Older evidence uses one version per revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeeperSchema {
    pub base: u32,
    pub head: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_version: Option<u32>,
}

impl KeeperSchema {
    /// Read both versions and use the original evidence fields for the installable version.
    pub(super) fn between(
        repo: &Path,
        base: &str,
        head: &str,
        python: &dyn Fn() -> Command,
    ) -> Result<Self, String> {
        let (base_version, base) = versions_at(repo, base, python, SchemaFields::Both)?;
        let (head_version, head) = versions_at(repo, head, python, SchemaFields::Both)?;
        Ok(Self {
            base,
            head,
            base_version: (base_version != base).then_some(base_version),
            head_version: (head_version != head).then_some(head_version),
        })
    }

    /// Refuse a decrease in either version, even when the other increases.
    pub(super) fn regression(&self) -> Option<String> {
        let base_version = self.base_version.unwrap_or(self.base);
        let head_version = self.head_version.unwrap_or(self.head);
        [
            ("VERSION", base_version, head_version),
            ("LATEST", self.base, self.head),
        ]
        .into_iter()
        .find_map(|(name, before, after)| {
            (after < before)
                .then(|| format!("keeper migration regressed from {before} to {after} ({name})"))
        })
    }

    /// The installable version to name in an approval when either version has risen.
    pub(super) fn migration(&self) -> Option<u32> {
        let base_version = self.base_version.unwrap_or(self.base);
        let head_version = self.head_version.unwrap_or(self.head);
        (self.head > self.base || head_version > base_version).then_some(self.head)
    }
}

/// The migration to approve, or an error if either version regresses.
pub fn rise(
    repo: &Path,
    base: &str,
    head: &str,
    python: &dyn Fn() -> Command,
) -> Result<Option<u32>, String> {
    let schema = KeeperSchema::between(repo, base, head, python)?;
    schema
        .regression()
        .map_or_else(|| Ok(schema.migration()), Err)
}

/// `land-train keeper-schema --repo DIR --base SHA --head SHA [--project PROJECT] [--go-statement TEXT --pr N --slug OWNER/NAME]`:
/// the two evidence fields of a train as one JSON line, `{"keeper_schema": {"base": N, "head": M},
/// "migration": K|null}`. `base_version` and `head_version` carry startup minima that differ from the
/// installable versions. `migration` comes from the GO statement, bound to this pull request and head.
pub(super) fn run_cli(
    flags: &std::collections::BTreeMap<String, String>,
    python: &dyn Fn() -> Command,
) -> Result<Vec<String>, String> {
    let need = |k: &str| flags.get(k).ok_or_else(|| format!("missing --{k}"));
    let repo = Path::new(need("repo")?);
    let project = flags.get("project").map(String::as_str).or_else(|| {
        flags
            .get("slug")
            .map(|slug| slug.rsplit('/').next().unwrap_or(slug))
    });
    let aliases = project
        .map(crate::keeper_commit_map::Aliases::configured)
        .transpose()?
        .unwrap_or_default();
    let head_rev = aliases.required(need("head")?)?;
    let base_rev = aliases.required(need("base")?)?;
    let schema = KeeperSchema::between(repo, base_rev, head_rev, python)?;
    let migration = match flags.get("go-statement") {
        Some(text) => {
            let pr = need("pr")?
                .parse::<u64>()
                .map_err(|e| format!("--pr: {e}"))?;
            let full = git::out(repo, &["rev-parse", &format!("{head_rev}^{{commit}}")])?;
            super::go_statement::migration_for(text, need("slug")?, pr, &full, &aliases)?
        }
        None => None,
    };
    Ok(vec![serde_json::json!({
        "keeper_schema": schema,
        "migration": migration,
    })
    .to_string()])
}
