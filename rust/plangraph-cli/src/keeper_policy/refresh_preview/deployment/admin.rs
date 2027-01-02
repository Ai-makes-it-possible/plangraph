//! Protected Keeper schema administration and backup verification.
use super::super as refresh;
use std::path::Path;
mod database;
pub(super) use database::{backup_database, MigrationDatabase};
use database::{connection_field, redact_connection};

/// Use the same configured interpreter for native administration as for the Keeper daemon.
pub(super) fn admin_python() -> refresh::Result<refresh::Python> {
    let executable = refresh::installation::executable(None)?;
    refresh::installation::load(&executable)
}

/// Load the runtime configuration used to identify the database and schema.
pub(super) fn load_config<'py>(
    py: &'py refresh::Python,
    path: &Path,
) -> refresh::Result<refresh::Object<'py>> {
    py.module("plangraph.keeper.config")?.method(
        "load_config",
        &[&py.text(path.to_str().ok_or("invalid Keeper config path")?)?],
    )
}

/// Run `work` with Python's error output held back, since a traceback can carry connection values.
/// `shown` picks from the whole printed text what a failure may tell.
fn privately<T>(
    py: &refresh::Python,
    shown: impl FnOnce(&str) -> Option<String>,
    work: impl FnOnce() -> refresh::Result<T>,
) -> refresh::Result<T> {
    let sink = py.module("io")?.method("StringIO", &[])?;
    let redirect = py
        .module("contextlib")?
        .method("redirect_stderr", &[&sink])?;
    let failure = match py.with(&redirect, |_| Ok(work()))? {
        Ok(done) => return Ok(done),
        Err(failure) => failure,
    };
    // A failed method call puts its name in front.
    if !failure.contains("Keeper Python failed to ") {
        return Err(failure);
    }
    let printed = py.decode(&sink.method("getvalue", &[])?)?;
    Err(match shown(&printed) {
        Some(reason) => format!("{failure} ({reason})"),
        None => failure,
    })
}

/// The first `Class: message` line of a printed traceback; the root cause precedes later exceptions.
fn exception_line(printed: &str) -> Option<&str> {
    printed.lines().find(|line| {
        !line.is_empty() && !line.starts_with([' ', '\t']) && !line.starts_with("Traceback ")
    })
}

/// The class of the first exception, without the message.
fn exception_class(printed: &str) -> Option<String> {
    exception_line(printed).map(|line| line.split(':').next().unwrap_or_default().to_owned())
}

/// Bind the declaration to one active row and preserve both header interpretations.
fn migration_go_cell(
    py: &refresh::Python,
    document: &str,
    decision: &refresh::Object<'_>,
    ledger: Option<&refresh::Object<'_>>,
    slug: &str,
) -> refresh::Result<String> {
    let log = crate::decision_ledger::DecisionLog::parse(document)?;
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let canonical = module
        .attr("DecisionsAdapter")?
        .method("_canonical", &[decision])?;
    let id: Option<String> = canonical.decode_json()?;
    let id = id.ok_or("migration GO must identify one protected decision")?;
    let number = id
        .strip_prefix("D-")
        .and_then(|digits| digits.parse().ok())
        .ok_or("migration GO must identify one protected decision")?;
    if log.authorization_retired().contains(&number) {
        return Err("migration GO has been superseded or withdrawn".into());
    }
    use refresh::decision_row::{named_fields, DecisionRowViews};
    let views = DecisionRowViews::parse(py, &module, &log)?;
    let line = views
        .unique(&id)
        .map_err(|_| "migration GO must identify one protected decision")?;
    if let Some(conn) = ledger {
        require_router_author(py, conn, number, line)?;
        let project = slug.rsplit('/').next().unwrap_or(slug);
        if !crate::decision_ledger::row_cells(line)
            .is_some_and(|(_, scope)| scope == slug || scope == project)
        {
            return Err("migration GO must belong to the repository project".into());
        }
        py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)
    } else {
        let mut historical = named_fields(py, &module, document, &canonical)?;
        let validated = named_fields(py, &module, &log.adapter_prose(), &canonical)?;
        if historical != validated {
            return Err("migration GO has incompatible decision table headers".into());
        }
        historical
            .remove("decision")
            .ok_or_else(|| "migration GO must identify one protected decision".into())
    }
}

#[cfg(all(test, unix))]
#[test]
fn migration_go_requires_agreed_identity_headers_and_retirement() {
    use refresh::daemon::test_support::interpreter_for;
    let Some(py) = interpreter_for(
        module_path!(),
        "migration_go_requires_agreed_identity_headers_and_retirement",
    ) else {
        return;
    };
    let id = py.text("D-42").unwrap();
    let choose = |text: &str| migration_go_cell(&py, text, &id, None, "fixture/demo");
    let header = "| id | project | Decision | By |\n";
    let row = "| D-42 | demo | GO for fixture migration | router |\n";
    assert_eq!(
        choose(&format!("{header}{row}")).unwrap(),
        "GO for fixture migration"
    );
    let shadowed_header =
        format!("{header}~~~\n```\n| id | project | Decision | Why |\n```\n~~~\n{row}");
    assert_eq!(
        choose(&shadowed_header).unwrap_err(),
        "migration GO has incompatible decision table headers"
    );
    let duplicate = format!("{header}{row}~~~\n```\n{row}~~~\n");
    assert_eq!(
        choose(&duplicate).unwrap_err(),
        "migration GO must identify one protected decision"
    );
    let retired = format!("{header}{row}~~~\n```\n| D-43 | demo | Withdraws D-42 |\n~~~\n");
    assert_eq!(
        choose(&retired).unwrap_err(),
        "migration GO has been superseded or withdrawn"
    );
}

/// Require the authenticated author of the selected native GO to have the router role.
fn require_router_author(
    py: &refresh::Python,
    conn: &refresh::Object<'_>,
    number: u64,
    line: &str,
) -> refresh::Result<()> {
    use refresh::python::decision_rows::store;
    let refusal = "migration GO must be recorded by a router principal";
    let author: Option<String> = store::select(
        py,
        conn,
        "SELECT COALESCE((SELECT to_json(recorded_by)::text FROM decision_rows
        WHERE id=? AND line=? AND kind='go'),'null')",
        &[&py.json(&number)?, &py.text(line)?],
    )?;
    let author = author.filter(|name| !name.is_empty()).ok_or(refusal)?;
    let principal = py
        .module("plangraph.keeper.auth")?
        .method("get_principal", &[conn, &py.text(&author)?])?;
    if !principal.truth()? {
        return Err(refusal.into());
    }
    py.module("plangraph.keeper.store")?
        .attr("Store")?
        .method("_require_role", &[&principal, &py.text("router")?])
        .map(|_| ())
        .map_err(|_| refusal.into())
}

/// Validate the protected GO and install the native schema under the existing Keeper locks.
pub(crate) fn migrate(
    config: &Path,
    dsn_file: &Path,
    backup_dsn_file: &Path,
    checkout: &Path,
    go: &[String],
    backup: &Path,
) -> refresh::Result<serde_json::Value> {
    use crate::{
        keeper_deployment_schema::{grants, INSTALLS, LATEST, VERSION},
        land::git,
    };
    use serde_json::{json, Value};
    let [decision, pr, slug, head] = go else {
        return Err("expected decision, PR, repository, GO head".into());
    };
    let main = git::out(checkout, &["rev-parse", "refs/remotes/origin/main"])?;
    if git::out(checkout, &["rev-parse", "HEAD"])? != main
        || git::out(checkout, &["merge-base", head, &main])? != *head
    {
        return Err(
            "candidate checkout must be protected main containing the reviewed GO head".into(),
        );
    }
    let tracked = crate::deploy_manifest::stamp::committed_blob(
        checkout,
        &main,
        crate::keeper_deployment_schema::PATH,
    )
    .map_err(|_| "cannot read the migration source at protected main")?;
    if tracked.as_deref() != Some(include_bytes!("../../../keeper_deployment_schema.rs").as_slice())
    {
        return Err("candidate Keeper binary and protected migration source differ".into());
    }
    if !git::out(
        checkout,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--",
            "src/plangraph",
        ],
    )?
    .is_empty()
    {
        return Err("candidate Keeper source tree must match protected main".into());
    }
    let py = admin_python()?;
    let cfg = load_config(&py, config)?;
    let database = MigrationDatabase::connect(&py, &cfg, dsn_file, backup_dsn_file)?;
    use refresh::python::decision_rows::{self, store};
    let from_ledger = decision_rows::source(&py, &cfg)? == "keeper";
    let ctx = py
        .module("plangraph.keeper.config")?
        .method("verifier_context", &[&cfg])?;
    let decisions = ctx.attr("decisions")?;
    let decision = py.text(decision)?;
    let check_go = |ledger: Option<&refresh::Object<'_>>| {
        let raw = decisions
            .attr("_document")?
            .call(&[], &[("_strict", &py.int(1)?)])?;
        let document = py.decode(&raw)?;
        let cell = migration_go_cell(&py, &document, &decision, ledger, slug)?;
        crate::land::migration_declaration(cell.trim(), slug, pr, head, LATEST)
    };
    if !from_ledger {
        py.with(&decisions.method("snapshot", &[])?, |_| check_go(None))?;
    }
    let pg = py.module("plangraph.keeper.db_pg")?;
    let admin = &database.admin;
    let schema = &database.schema;
    let role = &database.runtime_user;
    if *role == connection_field(&py, &admin.attr("info")?, "user")? {
        return Err("migration requires a separate DDL role".into());
    }
    let command = |sql: &str| admin.method("execute", &[&py.text(sql)?]);
    let scalar = |sql: &str| scalar::<Value>(&py, admin, sql);
    // Mask before the line is picked: a login value can hold a line break.
    let masked =
        |printed: &str| exception_line(&redact_connection(&database, printed)).map(str::to_owned);
    privately(&py, masked, || {
        command("BEGIN")?;
        let result = (|| {
            command(&format!("SET LOCAL search_path TO \"{schema}\""))?;
            for (name, var) in [
                ("_SINGLETON_LOCK", "singleton"),
                ("_MIGRATE_LOCK", "migration"),
                ("_WRITE_LOCK", "writer"),
            ] {
                let value = pg.attr(name)?.decode_json::<i64>()?;
                if scalar(&format!(
                    "SELECT pg_try_advisory_xact_lock({value}, hashtext(current_schema()))"
                ))? != true
                {
                    return Err(format!("Keeper {var} lock is active"));
                }
            }
            if from_ledger {
                let conn = pg.method("PgConnection", &[admin, &py.text(schema)?])?;
                if !store::installed(&py, &conn)? {
                    return Err("decision ledger migration is missing; set decision_source=log and use a protected migration GO to install it".into());
                }
                let document = store::document(&py, &conn, &store::head(&py, &conn)?)?;
                py.with(&decisions.method("snapshot", &[])?, |_| {
                    decisions
                        .attr("_local")?
                        .attr("snapshot")?
                        .method("__setitem__", &[&py.text("text")?, &py.text(&document)?])?;
                    check_go(Some(&conn))
                })?;
            }
            let before = scalar("SELECT COALESCE(MAX(seq),0) FROM events")?;
            let version = scalar("SELECT COALESCE(MAX(version),0) FROM schema_migrations")?
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .ok_or("invalid Keeper schema version")?;
            if version == LATEST {
                return Ok(
                    json!({"migration":LATEST,"outcome":"already_installed","event_seq":before}),
                );
            }
            if version != VERSION - 1
                && !INSTALLS.iter().any(|(installed, ..)| *installed == version)
            {
                return Err(
                    "native migration requires a Keeper at the preceding schema version".into(),
                );
            }
            let output = backup_database(&database, backup)?;
            let seq = before
                .as_u64()
                .ok_or("invalid Keeper event high-water mark")?;
            if !output.lines().any(|line| {
                line.split_whitespace().any(|word| word == "verified=yes")
                    && line
                        .split_whitespace()
                        .any(|word| word == format!("seq={seq}"))
            }) {
                return Err(
                    "verified backup does not match the Keeper event high-water mark".into(),
                );
            }
            let role = format!("\"{}\"", role.replace('"', "\"\""));
            for &(target, name, sql) in INSTALLS.iter().filter(|entry| entry.0 > version) {
                command(sql)?;
                command(&grants(target, &role)?)?;
                command(&format!("INSERT INTO schema_migrations (version,name,applied_at) VALUES
                ({target},'{name}',to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))"))?;
            }
            if scalar("SELECT COALESCE(MAX(seq),0) FROM events")? != before {
                return Err("Keeper event high-water mark changed during migration".into());
            }
            Ok(
                json!({"migration":LATEST,"outcome":"installed","event_seq":before,
                "backup": output.trim()}),
            )
        })();
        match result {
            Ok(report) => {
                command("COMMIT")?;
                Ok(report)
            }
            Err(reason) => {
                if command("ROLLBACK").is_err() {
                    return Err(format!(
                        "{reason}. Keeper migration rollback could not be confirmed"
                    ));
                }
                Err(reason)
            }
        }
    })
}

/// Read a scalar without formatting its value into a diagnostic.
fn scalar<T: serde::de::DeserializeOwned>(
    py: &refresh::Python,
    connection: &refresh::Object<'_>,
    sql: &str,
) -> refresh::Result<T> {
    connection
        .method("execute", &[&py.text(sql)?])?
        .method("fetchone", &[])?
        .method("__getitem__", &[&py.int(0)?])?
        .decode_json()
}
