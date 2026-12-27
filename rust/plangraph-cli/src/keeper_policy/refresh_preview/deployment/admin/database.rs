//! Migration credentials, target identity and verified backups.
use super::{exception_class, privately, refresh, scalar};
use std::{collections::BTreeMap, path::Path};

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
pub(in super::super) struct MigrationDatabase<'py> {
    pub(super) admin: refresh::Object<'py>,
    pub(super) runtime_user: String,
    pub(super) schema: String,
    backup_env: Vec<(&'static str, String)>,
    /// Names and passwords of the migration and runtime logins, masked in every printed reason.
    other_logins: Vec<String>,
}

const TARGET_FIELDS: [(&str, &str); 3] =
    [("host", "host"), ("port", "port"), ("dbname", "database")];

impl<'py> MigrationDatabase<'py> {
    /// Check the backup login and establish the migration connection before changing the schema.
    pub(in super::super) fn connect(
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

/// Read libpq fields uniformly, including psycopg's integer port.
pub(super) fn connection_field<'py>(
    py: &'py refresh::Python,
    info: &refresh::Object<'py>,
    field: &str,
) -> refresh::Result<String> {
    let value = info.attr(field)?;
    py.decode(&py.module("builtins")?.method("str", &[&value])?)
}

/// Use the same verified backup operation for rehearsal and protected installation.
pub(in super::super) fn backup_database(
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
pub(super) fn redact_connection(database: &MigrationDatabase<'_>, text: &str) -> String {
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
