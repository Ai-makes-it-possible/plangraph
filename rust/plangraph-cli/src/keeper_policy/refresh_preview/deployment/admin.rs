//! Protected Keeper schema administration and backup verification.
use super::super as refresh;
use std::{collections::BTreeMap, path::Path};

/// Use the same configured interpreter for native administration as for the Keeper daemon.
pub(super) fn admin_python() -> refresh::Result<refresh::Python> {
    let executable = refresh::installation::executable(None)?;
    refresh::installation::load(&executable)
}

/// Keep migration credentials off command lines and out of errors.
pub(super) fn migration_dsn<'py>(
    py: &'py refresh::Python,
    path: &Path,
) -> refresh::Result<refresh::Object<'py>> {
    py.module("plangraph.keeper.cli_admin")?.method(
        "_migration_dsn",
        &[&py.text(path.to_str().ok_or("invalid migration DSN path")?)?],
    )
}

/// One native schema step and what its protected administration needs.
struct Step {
    version: u32,
    name: &'static str,
    path: &'static str,
    source: &'static [u8],
    install: &'static str,
    /// Table rights of the runtime role; `{role}` is its quoted name.
    grants: Option<&'static str>,
    down: Option<Down>,
}

/// How to take a step out again.
struct Down {
    uninstall: &'static str,
    /// Keys that keep the step in place, as one text value or null.
    blockers: &'static str,
}

const DEPLOYMENT: Step = Step {
    version: crate::keeper_deployment_schema::VERSION,
    name: "native_deployment_state",
    path: crate::keeper_deployment_schema::PATH,
    source: include_bytes!("../../../keeper_deployment_schema.rs"),
    install: crate::keeper_deployment_schema::INSTALL,
    grants: Some(
        "GRANT SELECT ON keeper_current_deployment TO {role};
         GRANT SELECT,INSERT,UPDATE ON keeper_deployment TO {role};
         GRANT SELECT,INSERT ON keeper_deployment_audit TO {role};
         GRANT SELECT,INSERT,UPDATE,DELETE ON keeper_deployed_edges TO {role};
         GRANT USAGE ON SEQUENCE keeper_deployment_audit_id_seq TO {role}",
    ),
    down: None,
};

const REVERT_CLOSE: Step = Step {
    version: crate::keeper_revert_schema::VERSION,
    name: "native_close_revert",
    path: crate::keeper_revert_schema::PATH,
    source: include_bytes!("../../../keeper_revert_schema.rs"),
    install: crate::keeper_revert_schema::INSTALL,
    grants: None,
    down: Some(Down {
        uninstall: crate::keeper_revert_schema::UNINSTALL,
        blockers: crate::keeper_revert_schema::ROLLBACK_BLOCKERS,
    }),
};

/// Install the deployment state step.
pub(crate) fn migrate(
    config: &Path,
    dsn_file: &Path,
    checkout: &Path,
    go: &[String],
    backup: &Path,
) -> refresh::Result<serde_json::Value> {
    run(&DEPLOYMENT, false, config, dsn_file, checkout, go, backup)
}

/// Install the close reversal step, or take it out again.
pub(crate) fn migrate_revert_close(
    rollback: bool,
    config: &Path,
    dsn_file: &Path,
    checkout: &Path,
    go: &[String],
    backup: &Path,
) -> refresh::Result<serde_json::Value> {
    run(
        &REVERT_CLOSE,
        rollback,
        config,
        dsn_file,
        checkout,
        go,
        backup,
    )
}

/// Validate the protected GO and change the native schema under the existing Keeper locks.
fn run(
    step: &Step,
    rollback: bool,
    config: &Path,
    dsn_file: &Path,
    checkout: &Path,
    go: &[String],
    backup: &Path,
) -> refresh::Result<serde_json::Value> {
    use crate::land::git;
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
    let tracked = crate::deploy_manifest::stamp::committed_blob(checkout, &main, step.path)
        .map_err(|_| "cannot read the migration source at protected main")?;
    if tracked.as_deref() != Some(step.source) {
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
    let cfg = py.module("plangraph.keeper.config")?.method(
        "load_config",
        &[&py.text(config.to_str().ok_or("invalid Keeper config path")?)?],
    )?;
    let ctx = py
        .module("plangraph.keeper.config")?
        .method("verifier_context", &[&cfg])?;
    let decisions = ctx.attr("decisions")?;
    let decision = py.text(decision)?;
    py.with(&decisions.method("snapshot", &[])?, |_| {
        let rows = decisions.method("_rows_strict", &[])?;
        let canonical = decisions.method("_canonical", &[&decision])?;
        if refresh::daemon::named::retired_decision(&py, &rows, &canonical)? {
            return Err("migration GO has been superseded or withdrawn".into());
        }
        let fields: BTreeMap<String, String> =
            decisions.method("fields", &[&decision])?.decode_json()?;
        let cell = fields
            .get("decision")
            .ok_or("migration GO must identify one protected decision")?;
        crate::land::migration_declaration(cell, slug, pr, head, step.version)
    })?;
    let db = py.module("plangraph.keeper.db")?;
    let opts = cfg.attr("db_options")?;
    let pg = py.module("plangraph.keeper.db_pg")?;
    let none = py.module("builtins")?.attr("None")?;
    let schema = db.method(
        "_pg_schema",
        &[&opts.method("get", &[&py.text("schema")?])?],
    )?;
    let schema = if schema.truth()? {
        schema
    } else {
        pg.method("derive_schema", &[&cfg.attr("db")?])?
    };
    let schema = pg.method("check_schema", &[&schema])?;
    let schema = py.decode(&schema)?;
    let dsn = migration_dsn(&py, dsn_file)?;
    let runtime_dsn = db.method(
        "_pg_dsn",
        &[&opts.method("get", &[&py.text("dsn")?, &none])?],
    )?;
    let runtime = pg.method("_connect", &[&runtime_dsn, &py.int(5000)?])?;
    let admin = pg.method("_connect", &[&dsn, &py.int(5000)?])?;
    let admin_info = admin.attr("info")?;
    let runtime_info = runtime.attr("info")?;
    for key in ["host", "port", "dbname"] {
        if connection_field(&py, &admin_info, key)? != connection_field(&py, &runtime_info, key)? {
            return Err("migration and runtime connections name different databases".into());
        }
    }
    let role = connection_field(&py, &runtime_info, "user")?;
    if role == connection_field(&py, &admin_info, "user")? {
        return Err("migration requires a separate DDL role".into());
    }
    let command = |sql: &str| admin.method("execute", &[&py.text(sql)?]);
    let scalar = |sql: &str| -> refresh::Result<Value> {
        command(sql)?
            .method("fetchone", &[])?
            .method("__getitem__", &[&py.int(0)?])?
            .decode_json()
    };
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
        let before = scalar("SELECT COALESCE(MAX(seq),0) FROM events")?;
        let version = scalar("SELECT COALESCE(MAX(version),0) FROM schema_migrations")?
            .as_u64()
            .ok_or("invalid Keeper schema version")?;
        let wanted = u64::from(step.version);
        let answer =
            |outcome| Ok(json!({"migration":step.version,"outcome":outcome,"event_seq":before}));
        if !rollback && version >= wanted {
            return answer("already_installed");
        }
        if rollback && version < wanted {
            return answer("not_installed");
        }
        if version != wanted - u64::from(!rollback) {
            return Err(if rollback {
                "a later migration is installed; roll that one back first".into()
            } else {
                "native migration requires a Keeper at the preceding schema version".into()
            });
        }
        let down = match &step.down {
            _ if !rollback => None,
            Some(down) => Some(down),
            None => return Err("this migration has no rollback".into()),
        };
        if let Some(down) = down {
            if let Value::String(keys) = scalar(down.blockers)? {
                return Err(format!(
                    "rollback refused: reverted items would lock again; close them first: {keys}"
                ));
            }
        }
        let output = backup_database(&py, &admin, &schema, backup)?;
        let seq = before
            .as_u64()
            .ok_or("invalid Keeper event high-water mark")?;
        if !output.lines().any(|line| {
            line.contains("verified=yes")
                && line
                    .split_whitespace()
                    .any(|word| word == format!("seq={seq}"))
        }) {
            return Err("verified backup does not match the Keeper event high-water mark".into());
        }
        if let Some(down) = down {
            command(down.uninstall)?;
            command(&format!(
                "DELETE FROM schema_migrations WHERE version={wanted}"
            ))?;
        } else {
            command(step.install)?;
            if let Some(grants) = step.grants {
                let role = format!("\"{}\"", role.replace('"', "\"\""));
                command(&grants.replace("{role}", &role))?;
            }
            command(&format!(
                "INSERT INTO schema_migrations (version,name,applied_at) VALUES
                ({wanted},'{}',to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))",
                step.name
            ))?;
        }
        if scalar("SELECT COALESCE(MAX(seq),0) FROM events")? != before {
            return Err("Keeper event high-water mark changed during migration".into());
        }
        let outcome = if rollback { "rolled_back" } else { "installed" };
        Ok(
            json!({"migration":step.version,"outcome":outcome,"event_seq":before,"backup":output.trim()}),
        )
    })();
    if result.is_ok() {
        command("COMMIT")?;
    } else {
        command("ROLLBACK")?;
    }
    result
}

/// Read libpq fields uniformly, including psycopg's integer port.
fn connection_field<'py>(
    py: &'py refresh::Python,
    info: &refresh::Object<'py>,
    field: &str,
) -> refresh::Result<String> {
    let value = info.attr(field)?;
    py.decode(&py.module("builtins")?.method("str", &[&value])?)
}

/// Use the existing verified backup tool with settings from the same DDL connection.
fn backup_database<'py>(
    py: &'py refresh::Python,
    admin: &refresh::Object<'py>,
    schema: &str,
    destination: &Path,
) -> refresh::Result<String> {
    use std::process::Command;
    let info = admin.attr("info")?;
    let parameters: BTreeMap<String, String> = info.method("get_parameters", &[])?.decode_json()?;
    let mut command = Command::new("pg-keeper-backup");
    command
        .args(["dump", "--verify", "--schema", schema, "--keep"])
        .arg(usize::MAX.to_string())
        .arg("--dir")
        .arg(destination);
    for (key, attr) in [
        ("PGHOST", "host"),
        ("PGPORT", "port"),
        ("PGUSER", "user"),
        ("PGDATABASE", "dbname"),
        ("PGPASSWORD", "password"),
    ] {
        command.env(key, connection_field(py, &info, attr)?);
    }
    command.env(
        "PGSSLMODE",
        parameters
            .get("sslmode")
            .map(String::as_str)
            .unwrap_or("prefer"),
    );
    let output = command
        .output()
        .map_err(|_| "pg-keeper-backup is unavailable")?;
    if !output.status.success() {
        return Err("Keeper backup or isolated restore verification failed".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "invalid Keeper backup receipt".into())
}

/// Verify the additive relations with the runtime role before starting the HTTP daemon.
pub(in super::super) fn verify_startup(py: &refresh::Python, config: &Path) -> refresh::Result<()> {
    if std::env::var_os("PG_KEEPER_REQUIRE_DEPLOYMENT_SCHEMA").is_none() {
        return Ok(());
    }
    let cfg = py.module("plangraph.keeper.config")?.method(
        "load_config",
        &[&py.text(config.to_str().ok_or("invalid Keeper config path")?)?],
    )?;
    let options = cfg.attr("db_options")?;
    let none = py.module("builtins")?.attr("None")?;
    let schema = options.method("get", &[&py.text("schema")?, &none])?;
    let dsn = options.method("get", &[&py.text("dsn")?, &none])?;
    let manager = py
        .module("plangraph.keeper.db")?
        .attr("read_transaction")?
        .call(&[&cfg.attr("db")?], &[("schema", &schema), ("dsn", &dsn)])?;
    py.with(&manager, |conn| {
        let version = conn
            .method(
                "execute",
                &[&py.text("SELECT COALESCE(MAX(version),0) FROM schema_migrations")?],
            )?
            .method("fetchone", &[])?
            .method("__getitem__", &[&py.int(0)?])?
            .decode_json::<u32>()?;
        if version < crate::keeper_deployment_schema::VERSION {
            return Err("Keeper deployment migration must run before native startup".into());
        }
        for relation in [
            "keeper_current_deployment",
            "keeper_deployed_edges",
            "keeper_deployment_audit",
        ] {
            conn.method(
                "execute",
                &[&py.text(&format!("SELECT 1 FROM {relation} LIMIT 0"))?],
            )?;
        }
        Ok(())
    })
}
