//! Local Keeper administration of audited filter-repo commit aliases.

use crate::runner::download::{sha256_bytes, valid_hash};
use postgres::{Config, IsolationLevel, NoTls, Transaction};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

const USAGE: &str = "usage: plangraph keeper commit-remap load --schema SCHEMA --project PROJECT --map FILE [--apply]\n       plangraph keeper commit-remap resolve --schema SCHEMA --project PROJECT SHA\n       plangraph keeper commit-remap after-main --schema SCHEMA --project PROJECT --repo DIR SHA MAIN_SHA";

const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS commit_aliases (
    project text NOT NULL,
    old_sha text NOT NULL,
    new_sha text NOT NULL,
    map_sha256 text NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    PRIMARY KEY (project, map_sha256, old_sha)
)";

#[derive(Default)]
struct Aliases(BTreeMap<String, String>);

impl Aliases {
    /// Add one mapping without erasing a prior rewrite or letting an identity row mask it.
    fn add(&mut self, old: &str, new: &str) -> Result<(), String> {
        if let Some(prior) = self.0.get(old) {
            if prior == new || old == new {
                return Ok(());
            }
            if prior != old {
                return Err(format!("conflicting commit aliases for {old}"));
            }
        }
        self.0.insert(old.to_owned(), new.to_owned());
        Ok(())
    }

    /// Follow recorded rewrites to a surviving commit or report that it was removed.
    fn resolve<'a>(&'a self, sha: &'a str) -> Result<Option<&'a str>, String> {
        let mut visited = BTreeSet::new();
        let mut current = sha;
        while let Some(next) = self.0.get(current) {
            if next == current {
                break;
            }
            if zero(next) {
                return Ok(None);
            }
            if !visited.insert(current) {
                return Err(format!("commit alias cycle reachable from {sha}"));
            }
            current = next;
        }
        Ok(Some(current))
    }
}

struct CommitMap {
    digest: String,
    pairs: BTreeMap<String, String>,
}

impl CommitMap {
    /// Parse the exact bytes that will be attributed to the SHA-256 digest.
    fn read(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("read commit map: {error}"))?;
        let text = std::str::from_utf8(&bytes).map_err(|_| "commit map must be UTF-8")?;
        let mut lines = text.lines();
        if lines
            .next()
            .is_none_or(|line| line.split_whitespace().ne(["old", "new"]))
        {
            return Err("commit map must start with an old/new header".into());
        }
        let mut pairs = BTreeMap::new();
        for (index, line) in lines.enumerate() {
            let mut cells = line.split_whitespace();
            let (Some(old), Some(new), None) = (cells.next(), cells.next(), cells.next()) else {
                return Err(format!("invalid commit-map row {}", index + 2));
            };
            if old.len() != new.len() || !commit_sha(old) || zero(old) || !commit_sha(new) {
                return Err(format!("invalid commit-map SHA at row {}", index + 2));
            }
            if pairs.insert(old.to_owned(), new.to_owned()).is_some() {
                return Err(format!("duplicate commit-map source at row {}", index + 2));
            }
        }
        if pairs.is_empty() {
            return Err("commit map is empty".into());
        }
        Ok(Self {
            digest: sha256_bytes(&bytes),
            pairs,
        })
    }
}

/// Accept full lowercase SHA-1 and SHA-256 object names.
fn commit_sha(value: &str) -> bool {
    valid_hash(value)
        || (pg_worker_core::lane_delete::valid_sha(value)
            && value.bytes().all(|byte| !byte.is_ascii_uppercase()))
}

/// Recognize filter-repo's marker for a removed commit.
fn zero(sha: &str) -> bool {
    sha.bytes().all(|byte| byte == b'0')
}

/// Require an existing, explicitly named Keeper schema and a qualified project scope.
fn validate_scope(schema: &str, project: &str) -> Result<(), String> {
    if !matches!(schema.as_bytes().first(), Some(b'a'..=b'z'))
        || schema.len() > 63
        || schema.starts_with("pg_")
        || !schema
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("invalid Keeper PostgreSQL schema name".into());
    }
    if project.is_empty()
        || !project
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        return Err("invalid Keeper project name".into());
    }
    Ok(())
}

/// Read one project's recorded mappings without touching other project histories.
fn aliases(tx: &mut Transaction<'_>, project: &str) -> Result<Aliases, String> {
    let mut aliases = Aliases::default();
    let present: bool = tx
        .query_one("SELECT to_regclass('commit_aliases') IS NOT NULL", &[])
        .map_err(|_| "inspect the Keeper alias table")?
        .get(0);
    if present {
        for row in tx
            .query(
                "SELECT old_sha, new_sha FROM commit_aliases WHERE project = $1",
                &[&project],
            )
            .map_err(|_| "read Keeper commit aliases")?
        {
            aliases.add(row.get(0), row.get(1))?;
        }
    }
    Ok(aliases)
}

/// Compare recorded evidence against the combined mapping without modifying the evidence.
fn preview(
    tx: &mut Transaction<'_>,
    project: &str,
    aliases: &Aliases,
) -> Result<(i64, BTreeSet<String>), String> {
    let rows = tx
        .query(
            "SELECT e.ref, count(*) FROM evidence AS e JOIN items AS i ON i.key = e.key
             WHERE i.project = $1 GROUP BY e.ref",
            &[&project],
        )
        .map_err(|_| "read Keeper evidence for the selected project")?;
    let mut mapped = 0;
    let mut unmapped = BTreeSet::new();
    for row in rows {
        let payload: Value =
            serde_json::from_str(row.get(0)).map_err(|_| "invalid JSON in Keeper evidence")?;
        let Some(sha) = payload["commit"].as_str().filter(|sha| commit_sha(sha)) else {
            continue;
        };
        if aliases.0.contains_key(sha) && aliases.resolve(sha)?.is_some() {
            mapped += row.get::<_, i64>(1);
        } else {
            unmapped.insert(sha.to_owned());
        }
    }
    Ok((mapped, unmapped))
}

/// Preview or atomically record the complete source map, including identity and removed rows.
fn load(
    tx: &mut Transaction<'_>,
    project: &str,
    map: &CommitMap,
    apply: bool,
) -> Result<Value, String> {
    if apply {
        tx.query_one(
            "SELECT pg_advisory_xact_lock(hashtext('keeper.commit_aliases'), hashtext(current_schema()))",
            &[],
        )
        .map_err(|_| "lock the Keeper alias table")?;
        tx.batch_execute(CREATE_TABLE)
            .map_err(|_| "create the Keeper alias table")?;
    }
    let mut aliases = aliases(tx, project)?;
    for (old, new) in &map.pairs {
        aliases.add(old, new)?;
    }
    for old in aliases.0.keys() {
        aliases.resolve(old)?;
    }
    let (mapped_rows, unmapped) = preview(tx, project, &aliases)?;
    let inserted = if apply {
        let (old, new): (Vec<&str>, Vec<&str>) = map
            .pairs
            .iter()
            .map(|(old, new)| (old.as_str(), new.as_str()))
            .unzip();
        tx.execute(
            "INSERT INTO commit_aliases (project, old_sha, new_sha, map_sha256)
             SELECT $1, old_sha, new_sha, $2 FROM unnest($3::text[], $4::text[]) AS pairs(old_sha, new_sha)
             ON CONFLICT (project, map_sha256, old_sha) DO NOTHING",
            &[&project, &map.digest, &old, &new],
        )
        .map_err(|_| "record the Keeper commit map")?
    } else {
        0
    };
    Ok(json!({
        "project": project,
        "map_sha256": map.digest,
        "applied": apply,
        "pairs": map.pairs.len(),
        "inserted": inserted,
        "mapped_rows": mapped_rows,
        "unmapped": unmapped,
    }))
}

/// Resolve both pinned commit operands before asking Git to inspect the rewritten history.
fn after_main(aliases: &Aliases, repo: &Path, sha: &str, main: &str) -> Result<Value, String> {
    let resolved_sha = aliases.resolve(sha)?;
    let resolved_main = aliases.resolve(main)?;
    let ancestor = match (resolved_sha, resolved_main) {
        (Some(sha), Some(main)) => crate::land::git::is_ancestor(repo, sha, main)?,
        _ => false,
    };
    Ok(json!({"resolved_sha": resolved_sha, "resolved_main": resolved_main, "ancestor": ancestor}))
}

/// Dispatch a local administration operation without logging connection details.
fn execute(env: &BTreeMap<String, String>, args: &[String]) -> Result<Value, String> {
    let [mode, schema_flag, schema, project_flag, project, tail @ ..] = args else {
        return Err(USAGE.into());
    };
    if schema_flag != "--schema" || project_flag != "--project" {
        return Err(USAGE.into());
    }
    validate_scope(schema, project)?;
    let (map, apply) = match (mode.as_str(), tail) {
        ("load", [flag, path]) if flag == "--map" => {
            (Some(CommitMap::read(Path::new(path))?), false)
        }
        ("load", [flag, path, apply]) if flag == "--map" && apply == "--apply" => {
            (Some(CommitMap::read(Path::new(path))?), true)
        }
        ("resolve", [sha]) if commit_sha(sha) && !zero(sha) => (None, false),
        ("after-main", [flag, _, sha, main])
            if flag == "--repo" && [sha, main].iter().all(|sha| commit_sha(sha) && !zero(sha)) =>
        {
            (None, false)
        }
        _ => return Err(USAGE.into()),
    };
    let mut config: Config = env
        .get("PG_DSN")
        .ok_or("PG_DSN required for local Keeper administration")?
        .parse()
        .map_err(|_| "invalid Keeper PostgreSQL DSN")?;
    let mut client = config
        .connect_timeout(Duration::from_secs(5))
        .connect(NoTls)
        .map_err(|_| "connect to Keeper PostgreSQL")?;
    let mut tx = client
        .build_transaction()
        .isolation_level(if apply {
            IsolationLevel::ReadCommitted
        } else {
            IsolationLevel::RepeatableRead
        })
        .read_only(!apply)
        .start()
        .map_err(|_| "begin Keeper database transaction")?;
    tx.query_one(
        "SELECT set_config('search_path', quote_ident($1), true)",
        &[&schema],
    )
    .map_err(|_| "select Keeper PostgreSQL schema")?;
    tx.batch_execute("SET LOCAL lock_timeout = '5s'; SET LOCAL statement_timeout = '30s'")
        .map_err(|_| "set Keeper database timeouts")?;
    let keeper_present: bool = tx
        .query_one(
            "SELECT to_regclass('items') IS NOT NULL AND to_regclass('evidence') IS NOT NULL",
            &[],
        )
        .map_err(|_| "inspect Keeper database schema")?
        .get(0);
    if !keeper_present {
        return Err(format!(
            "schema {schema} is missing Keeper items or evidence"
        ));
    }
    let result = match (map, tail) {
        (Some(map), _) => load(&mut tx, project, &map, apply)?,
        (None, [sha]) => {
            json!({"project": project, "sha": sha, "resolved_sha": aliases(&mut tx, project)?.resolve(sha)?})
        }
        (None, [_, repo, sha, main]) => {
            after_main(&aliases(&mut tx, project)?, Path::new(repo), sha, main)?
        }
        _ => return Err(USAGE.into()),
    };
    tx.commit()
        .map_err(|_| "finish Keeper database transaction")?;
    Ok(result)
}

/// Report one commit-map operation as JSON, or refuse with the failed stage.
pub fn run(env: &BTreeMap<String, String>, args: &[String]) -> i32 {
    match execute(env, args) {
        Ok(result) => {
            println!("{result}");
            0
        }
        Err(error) => {
            eprintln!("keeper commit-remap: {error}");
            2
        }
    }
}
