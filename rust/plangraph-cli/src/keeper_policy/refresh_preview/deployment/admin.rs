//! Protected Keeper schema administration and backup verification.
use super::super as refresh;
use std::{collections::BTreeMap, path::Path};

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

/// Use the same owner, file mode and libpq format checks for both DSN files.
fn read_dsn<'py>(
    py: &'py refresh::Python,
    path: &Path,
    login: &str,
) -> refresh::Result<refresh::Object<'py>> {
    let path = py.text(path.to_str().ok_or("invalid DSN file path")?)?;
    py.module("plangraph.keeper.cli_admin")?.method("_migration_dsn", &[&path])
        .map_err(|_| format!("cannot read {login} DSN file (expected valid connection settings in a regular file owned by the caller with mode 0600)"))
}

/// Keep the validated database, schema and backup environment together.
pub(super) struct MigrationDatabase<'py> {
    admin: refresh::Object<'py>,
    runtime_user: String,
    schema: String,
    backup_env: Vec<(&'static str, String)>,
    /// Names and passwords of the migration and runtime logins, masked in every printed reason.
    other_logins: Vec<String>,
}

const TARGET_FIELDS: [(&str, &str); 3] =
    [("host", "host"), ("port", "port"), ("dbname", "database")];

impl<'py> MigrationDatabase<'py> {
    /// Check the backup login and establish the migration connection before changing the schema.
    pub(super) fn connect(
        py: &'py refresh::Python,
        cfg: &refresh::Object<'py>,
        dsn_file: &Path,
        backup_dsn_file: &Path,
    ) -> refresh::Result<Self> {
        privately(py, exception_class, || {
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
            let schema = py.decode(&pg.method("check_schema", &[&schema])?)?;
            let runtime_dsn = db.method(
                "_pg_dsn",
                &[&opts.method("get", &[&py.text("dsn")?, &none])?],
            )?;
            let migration_dsn = read_dsn(py, dsn_file, "migration")?;
            let backup_dsn = read_dsn(py, backup_dsn_file, "backup")?;
            let connect = |dsn: &refresh::Object<'py>, login| {
                pg.method("_connect", &[dsn, &py.int(5000)?])
                    .map_err(|_| format!("cannot connect with the {login} login"))
            };
            let runtime = connect(&runtime_dsn, "runtime")?;
            let admin = connect(&migration_dsn, "migration")?;
            let admin_info = admin.attr("info")?;
            let runtime_info = runtime.attr("info")?;
            let declared: BTreeMap<String, String> = py
                .module("psycopg.conninfo")?
                .method("conninfo_to_dict", &[&backup_dsn])?
                .decode_json()?;
            for (field, name) in TARGET_FIELDS {
                let expected = connection_field(py, &admin_info, field)?;
                if connection_field(py, &runtime_info, field)? != expected {
                    return Err(format!(
                        "migration and runtime connections name a different {name}"
                    ));
                }
                if let Some(value) = declared.get(field).filter(|value| !value.is_empty()) {
                    let matches = match field {
                        "port" => value.split(',').any(|port| {
                            port.is_empty()
                                || port.parse::<u16>().ok() == expected.parse::<u16>().ok()
                        }),
                        "host" => value
                            .split(',')
                            .any(|host| host.is_empty() || host == expected),
                        _ => *value == expected,
                    };
                    if !matches {
                        return Err(format!("backup DSN names a different {name}"));
                    }
                }
            }
            let backup = connect(&backup_dsn, "backup")?;
            let info = backup.attr("info")?;
            for (field, name) in TARGET_FIELDS {
                if connection_field(py, &info, field)? != connection_field(py, &admin_info, field)?
                {
                    return Err(format!("backup DSN names a different {name}"));
                }
            }
            let can_create: bool = scalar(
                py, &backup,
                "SELECT rolcreatedb OR rolsuper FROM pg_catalog.pg_roles WHERE rolname = session_user",
            )?;
            if !can_create {
                return Err(
                    "backup login cannot create a database for restore verification".into(),
                );
            }
            let mut backup_env = Vec::with_capacity(6);
            for (name, attr) in [
                ("PGHOST", "host"),
                ("PGPORT", "port"),
                ("PGUSER", "user"),
                ("PGDATABASE", "dbname"),
                ("PGPASSWORD", "password"),
            ] {
                backup_env.push((name, connection_field(py, &info, attr)?));
            }
            let parameters: BTreeMap<String, String> =
                info.method("get_parameters", &[])?.decode_json()?;
            backup_env.push((
                "PGSSLMODE",
                parameters
                    .get("sslmode")
                    .map(String::as_str)
                    .unwrap_or("prefer")
                    .to_owned(),
            ));
            let mut other_logins = Vec::with_capacity(4);
            for info in [&admin_info, &runtime_info] {
                for attr in ["user", "password"] {
                    other_logins.push(connection_field(py, info, attr)?);
                }
            }
            Ok(Self {
                admin,
                runtime_user: connection_field(py, &runtime_info, "user")?,
                schema,
                backup_env,
                other_logins,
            })
        })
    }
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
        keeper_deployment_schema::{INSTALL, VERSION},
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
        crate::land::migration_declaration(cell, slug, pr, head, VERSION)
    })?;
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
            let before = scalar("SELECT COALESCE(MAX(seq),0) FROM events")?;
            let version = scalar("SELECT COALESCE(MAX(version),0) FROM schema_migrations")?;
            if version == VERSION {
                return Ok(
                    json!({"migration":VERSION,"outcome":"already_installed","event_seq":before}),
                );
            }
            if version != VERSION - 1 {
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
            command(INSTALL)?;
            let role = format!("\"{}\"", role.replace('"', "\"\""));
            command(&format!(
                "GRANT SELECT ON keeper_current_deployment TO {role};
             GRANT SELECT,INSERT,UPDATE ON keeper_deployment TO {role};
             GRANT SELECT,INSERT ON keeper_deployment_audit TO {role};
             GRANT SELECT,INSERT,UPDATE,DELETE ON keeper_deployed_edges TO {role};
             GRANT USAGE ON SEQUENCE keeper_deployment_audit_id_seq TO {role}"
            ))?;
            command(&format!("INSERT INTO schema_migrations (version,name,applied_at) VALUES
            ({VERSION},'native_deployment_state',to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))"))?;
            if scalar("SELECT COALESCE(MAX(seq),0) FROM events")? != before {
                return Err("Keeper event high-water mark changed during migration".into());
            }
            Ok(
                json!({"migration":VERSION,"outcome":"installed","event_seq":before,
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

/// Read libpq fields uniformly, including psycopg's integer port.
fn connection_field<'py>(
    py: &'py refresh::Python,
    info: &refresh::Object<'py>,
    field: &str,
) -> refresh::Result<String> {
    let value = info.attr(field)?;
    py.decode(&py.module("builtins")?.method("str", &[&value])?)
}

/// Use the same verified backup operation for rehearsal and protected installation.
pub(super) fn backup_database(
    database: &MigrationDatabase<'_>,
    destination: &Path,
) -> refresh::Result<String> {
    use std::process::Command;
    let output = Command::new("pg-keeper-backup")
        .args(["dump", "--verify", "--schema", &database.schema, "--keep"])
        .arg(usize::MAX.to_string())
        .arg("--dir")
        .arg(destination)
        .env_remove("PG_DSN")
        .env_remove("PGHOSTADDR")
        .env_remove("PGSERVICE")
        .envs(
            database
                .backup_env
                .iter()
                .map(|(name, value)| (name, value)),
        )
        .output()
        .map_err(|_| "pg-keeper-backup is unavailable")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = redact_connection(database, stderr.trim());
        return Err(if reason.is_empty() {
            format!("pg-keeper-backup failed ({})", output.status)
        } else {
            reason
        });
    }
    let receipt = String::from_utf8(output.stdout).map_err(|_| "invalid Keeper backup receipt")?;
    if !receipt
        .split_whitespace()
        .any(|word| word == "verified=yes")
    {
        return Err("Keeper backup did not confirm the isolated restore".into());
    }
    Ok(receipt)
}

/// Retain an error text while masking any libpq fields and login names it echoes.
fn redact_connection(database: &MigrationDatabase<'_>, text: &str) -> String {
    let mut values: Vec<_> = database
        .backup_env
        .iter()
        .map(|(_, value)| value)
        .chain(&database.other_logins)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_unstable_by_key(|value| std::cmp::Reverse(value.len()));
    values.into_iter().fold(text.to_owned(), |text, value| {
        text.replace(value, "[REDACTED]")
    })
}

/// Verify the additive relations with the runtime role before starting the HTTP daemon.
pub(in super::super) fn verify_startup(py: &refresh::Python, config: &Path) -> refresh::Result<()> {
    if std::env::var_os("PG_KEEPER_REQUIRE_DEPLOYMENT_SCHEMA").is_none() {
        return Ok(());
    }
    let cfg = load_config(py, config)?;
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
