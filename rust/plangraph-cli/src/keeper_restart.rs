use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const SERVICE: &str = "plangraph-keeper.service";
const BUS: &str = "org.freedesktop.systemd1";

/// Dispatch the legacy restart, same-schema deploy, or protected deployment schema rise.
pub fn run(args: &[String]) -> i32 {
    #[cfg(unix)]
    if args
        .first()
        .is_some_and(|flag| flag == "--deployment-state")
    {
        return deployment_state(&args[1..]).map_or_else(
            |error| {
                eprintln!("keeper-restart: {error}");
                1
            },
            |report| {
                println!("{report}");
                0
            },
        );
    }
    if let [option, config] = args {
        if option == "--deploy" {
            return match plangraph_cli::keeper_deploy::run(Path::new(config)) {
                Ok(()) => 0,
                Err(reason) => {
                    eprintln!("keeper-restart: {reason}");
                    1
                }
            };
        }
    }
    let [checkout, config, migration_dsn] = args else {
        eprintln!("usage: plangraph keeper-restart CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE | --deploy CONFIG");
        return 2;
    };
    match restart(
        Path::new(checkout),
        Path::new(config),
        Path::new(migration_dsn),
    ) {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("keeper-restart: {reason}");
            1
        }
    }
}

fn restart(checkout: &Path, config: &Path, migration_dsn: &Path) -> Result<(), String> {
    let checkout = checkout
        .canonicalize()
        .map_err(|e| format!("checkout: {e}"))?;
    if !checkout.join("src/plangraph/keeper/cli.py").is_file() {
        return Err("checkout has no keeper admin CLI".into());
    }
    let config = std::path::absolute(config).map_err(|e| format!("keeper configuration: {e}"))?;
    let migration_dsn =
        std::path::absolute(migration_dsn).map_err(|e| format!("migration DSN path: {e}"))?;
    checked(
        Command::new("systemctl").args(["--user", "daemon-reload"]),
        "reload keeper unit",
    )?;
    let unit = KeeperUnit::read()?;
    if !unit.directory.is_absolute()
        || unit.directory.canonicalize().ok().as_ref() != Some(&checkout)
    {
        return Err(
            "the keeper unit's effective WorkingDirectory must name the candidate checkout".into(),
        );
    }
    if !unit.config.is_absolute()
        || unit
            .config
            .canonicalize()
            .ok()
            .zip(config.canonicalize().ok())
            .is_none_or(|(configured, supplied)| configured != supplied)
    {
        return Err("the supplied keeper configuration must match the unit's ExecStart".into());
    }

    // The user manager supplies its own environment and applies the unit's
    // files and unsets in systemd order. Keep inline values off the command line.
    let mut inline = tempfile::NamedTempFile::new()
        .map_err(|e| format!("create keeper environment file: {e}"))?;
    for assignment in &unit.environment {
        let (name, value) = assignment
            .split_once('=')
            .ok_or("invalid keeper Environment assignment")?;
        writeln!(inline, "{name}={}", quoted(value))
            .map_err(|e| format!("write keeper environment file: {e}"))?;
    }
    let admin = || {
        let mut command = Command::new("systemd-run");
        command
            .args(["--user", "--wait", "--pipe", "--collect", "--quiet"])
            .arg(format!("--working-directory={}", unit.directory.display()))
            .arg(format!(
                "--property=EnvironmentFile={}",
                inline.path().display()
            ));
        for (file, optional) in &unit.files {
            let prefix = if *optional { "-" } else { "" };
            command.arg(format!("--property=EnvironmentFile={prefix}{file}"));
        }
        if !unit.unsets.is_empty() {
            let unsets = unit
                .unsets
                .iter()
                .map(|entry| quoted(entry))
                .collect::<Vec<_>>()
                .join(" ");
            command.arg(format!("--property=UnsetEnvironment={unsets}"));
        }
        command
            .arg("--")
            .arg(&unit.executable)
            .args(["-m", "plangraph.keeper.cli", "--config"])
            .arg(literal_arg(&unit.config)?)
            .arg("admin");
        Ok::<_, String>(command)
    };
    let migrate = || {
        let mut command = admin()?;
        command
            .args(["migrate", "--dsn-file"])
            .arg(literal_arg(&migration_dsn)?);
        Ok::<_, String>(command)
    };
    checked(migrate()?.arg("--dry-run"), "migration DSN validation")?;
    checked(&mut migrate()?, "schema migration")?;
    checked(admin()?.arg("check-schema"), "runtime schema verification")?;
    checked(
        Command::new("systemctl").args(["--user", "restart", SERVICE]),
        "service restart",
    )
}

struct KeeperUnit {
    directory: PathBuf,
    executable: String,
    config: PathBuf,
    environment: Vec<String>,
    files: Vec<(String, bool)>,
    unsets: Vec<String>,
}

impl KeeperUnit {
    fn read() -> Result<Self, String> {
        Self::read_mode(false)
    }

    /// Resolve the effective service with the expected legacy or native entry point.
    fn read_mode(native: bool) -> Result<Self, String> {
        let paths: Vec<String> = property(&bus(&[
            "call",
            BUS,
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "LoadUnit",
            "s",
            SERVICE,
        ])?)?;
        let [path] = paths.as_slice() else {
            return Err("could not resolve the keeper unit object path".into());
        };
        let properties = bus(&[
            "get-property",
            BUS,
            path,
            "org.freedesktop.systemd1.Service",
            "WorkingDirectory",
            "ExecStartEx",
            "Environment",
            "EnvironmentFiles",
            "UnsetEnvironment",
        ])?;
        let [directory, start, environment, files, unsets] = properties
            .lines()
            .collect::<Vec<_>>()
            .as_slice()
            .try_into()
            .map_err(|_| "incomplete keeper unit properties")?;
        let start: Vec<serde_json::Value> = property(start)?;
        let [entry] = start.as_slice() else {
            return Err("keeper unit must have a single ExecStart".into());
        };
        let executable = entry[0]
            .as_str()
            .filter(|path| Path::new(path).is_absolute())
            .ok_or("Keeper ExecStart must name an absolute executable")?;
        let argv: Vec<String> = serde_json::from_value(entry[1].clone())
            .map_err(|_| "could not read Keeper ExecStart arguments")?;
        let config = match argv.as_slice() {
            [argv0, module, daemon, config_flag, config]
                if !native
                    && argv0 == executable
                    && module == "-m"
                    && daemon == "plangraph.keeper.daemon"
                    && config_flag == "--config" =>
            {
                config
            }
            [argv0, policy, daemon, options @ ..]
                if native
                    && argv0 == executable
                    && policy == "keeper-policy"
                    && daemon == "serve-merge-refresh" =>
            {
                let (pairs, rest) = options.as_chunks::<2>();
                let mut configs = pairs.iter().filter(|pair| pair[0] == "--config");
                let config = configs
                    .next()
                    .ok_or("native Keeper ExecStart has no config")?;
                if !rest.is_empty() || configs.next().is_some() {
                    return Err("native Keeper ExecStart has invalid options".into());
                }
                &config[1]
            }
            _ => {
                return Err("Keeper ExecStart does not directly invoke the expected daemon".into())
            }
        };
        if config.contains('$') || entry[2].as_array().is_none_or(|flags| !flags.is_empty()) {
            return Err("Keeper ExecStart must use a literal configuration path".into());
        }
        Ok(Self {
            directory: property(directory)?,
            executable: executable.into(),
            config: config.into(),
            environment: property(environment)?,
            files: property(files)?,
            unsets: property(unsets)?,
        })
    }
}

fn bus(args: &[&str]) -> Result<String, String> {
    let output = Command::new("busctl")
        .args(["--user", "--json=short"])
        .args(args)
        .output()
        .map_err(|e| format!("read keeper unit: {e}"))?;
    if !output.status.success() {
        return Err(format!("read keeper unit: {}", output.status));
    }
    String::from_utf8(output.stdout).map_err(|_| "keeper unit properties are not UTF-8".into())
}

fn property<T: DeserializeOwned>(line: &str) -> Result<T, String> {
    #[derive(Deserialize)]
    struct Property<T> {
        data: T,
    }
    serde_json::from_str::<Property<T>>(line)
        .map(|value| value.data)
        .map_err(|_| "invalid keeper unit property".into())
}

fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn literal_arg(path: &Path) -> Result<String, String> {
    // systemd doubles a literal dollar in ExecStart arguments.
    path.to_str()
        .map(|path| path.replace('$', "$$"))
        .ok_or_else(|| "keeper path is not UTF-8".into())
}

fn checked(command: &mut Command, step: &str) -> Result<(), String> {
    let status = command.status().map_err(|e| format!("{step}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{step}: {status}"))
    }
}

/// Rehearse on a copy, or install the additive schema while the Keeper is quiesced.
#[cfg(unix)]
fn deployment_state(args: &[String]) -> Result<serde_json::Value, String> {
    use plangraph_cli::keeper_deployment_schema as deployment;
    match args {
        [mode, flag, keys, backup_dsn_flag, backup_dsn, checkout, config, dsn]
            if mode == "--dry-run" && flag == "--close-keys" && backup_dsn_flag == "--backup-dsn-file" =>
        {
            deployment_environment(Path::new(checkout))?;
            deployment::rehearse(Path::new(config), Path::new(keys), Path::new(dsn), Path::new(backup_dsn))
        }
        [mode, go_flag, decision, pr, slug, head, backup_flag, backup, backup_dsn_flag, backup_dsn, checkout, config, dsn]
            if mode == "--apply" && go_flag == "--go" && backup_flag == "--backup-dir" && backup_dsn_flag == "--backup-dsn-file" =>
        {
            deployment_environment(Path::new(checkout))?;
            require_merge_hold()?;
            let unit = KeeperUnit::read_mode(true)?;
            let current = std::env::current_exe().and_then(std::fs::canonicalize)
                .map_err(|_| "cannot resolve the running migration binary")?;
            if Path::new(&unit.executable).canonicalize().ok().as_ref() != Some(&current) {
                return Err("native Keeper ExecStart must use the running migration binary".into());
            }
            for (configured, supplied) in [(&unit.directory, checkout), (&unit.config, config)] {
                let supplied = Path::new(supplied).canonicalize().map_err(|_| "invalid migration path")?;
                if configured.canonicalize().ok().as_ref() != Some(&supplied) {
                    return Err("migration checkout and configuration must match the native Keeper unit".into());
                }
            }
            let service = Command::new("systemctl")
                .args(["--user","show","-p","ActiveState","--value",SERVICE]).output()
                .map_err(|_| "cannot read Keeper unit state")?;
            if !service.status.success() || service.stdout != b"inactive\n" {
                return Err("Keeper traffic must be quiesced and the Keeper unit inactive".into());
            }
            let report = deployment::migrate(Path::new(config), Path::new(dsn), Path::new(backup_dsn), Path::new(checkout),
                &[decision.clone(), pr.clone(), slug.clone(), head.clone()], Path::new(backup))?;
            println!("{report}");
            let startup = checked(Command::new("systemctl").args(["--user", "start", SERVICE]),
                "start Keeper after native migration")
                .and_then(|()| plangraph_cli::keeper_deploy::verify_migration_startup()
                    .map_err(|error| format!("verify native Keeper startup: {error}")));
            if let Err(reason) = startup {
                let recovery = match checked(
                    Command::new("systemctl").args(["--user", "stop", SERVICE]),
                    "keep Keeper quiesced after failed migration startup",
                ) {
                    Ok(()) => "Keeper remains offline for protected recovery".into(),
                    Err(stop) => format!("{stop}. Keeper may still be running"),
                };
                return Err(format!("Keeper schema change is committed. {reason}. {recovery}"));
            }
            Ok(serde_json::json!({"migration": deployment::VERSION,"startup":"verified"}))
        }
        _ => Err("usage: keeper-restart --deployment-state --dry-run --close-keys FILE --backup-dsn-file FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE | --deployment-state --apply --go DECISION PR REPOSITORY HEAD --backup-dir DIR --backup-dsn-file FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE".into()),
    }
}

/// Use the nominated checkout's frozen Keeper modules without changing shared deployment settings.
#[cfg(unix)]
fn deployment_environment(checkout: &Path) -> Result<(), String> {
    let checkout = checkout
        .canonicalize()
        .map_err(|_| "cannot open candidate Keeper checkout")?;
    if !checkout.join("src/plangraph/keeper/cli.py").is_file() {
        return Err("checkout has no Keeper admin CLI".into());
    }
    let python_path = std::env::join_paths(
        std::iter::once(checkout.join("src")).chain(
            std::env::var_os("PYTHONPATH")
                .iter()
                .flat_map(std::env::split_paths),
        ),
    )
    .map_err(|_| "invalid Keeper Python module path")?;
    std::env::set_var("PYTHONPATH", python_path);
    std::env::set_var("PYTHONDONTWRITEBYTECODE", "1");
    std::env::set_var(
        "PG_KEEPER_POLICY_BIN",
        std::env::current_exe().map_err(|_| "cannot locate the candidate Keeper binary")?,
    );
    Ok(())
}

/// Keep both automatic close doors held during the schema change.
#[cfg(unix)]
fn require_merge_hold() -> Result<(), String> {
    let home = std::env::var_os("HOME").ok_or("Keeper home is unavailable")?;
    std::fs::symlink_metadata(Path::new(&home).join(".config/plangraph/merge-close.off"))
        .map_err(|_| "merge-close hold marker is required")?;
    for unit in ["pg-merge-close.timer", "pg-merge-close-continue.timer"] {
        let state = Command::new("systemctl")
            .args([
                "--user",
                "show",
                "-p",
                "ActiveState",
                "-p",
                "UnitFileState",
                unit,
            ])
            .output()
            .map_err(|_| "cannot read merge-close timer state")?;
        let output = String::from_utf8_lossy(&state.stdout);
        if !state.status.success()
            || !output.lines().any(|line| line == "ActiveState=inactive")
            || !output.lines().any(|line| {
                matches!(
                    line,
                    "UnitFileState=disabled" | "UnitFileState=masked" | "UnitFileState=static"
                )
            })
        {
            return Err(format!("{unit} must be inactive with no enablement"));
        }
    }
    Ok(())
}
