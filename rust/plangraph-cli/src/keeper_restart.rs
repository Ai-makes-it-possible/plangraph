use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const SERVICE: &str = "plangraph-keeper.service";
const BUS: &str = "org.freedesktop.systemd1";
const NOT_THE_DAEMON: &str =
    "keeper ExecStart must directly invoke the keeper daemon with a literal configuration path";

pub fn run(args: &[String]) -> i32 {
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
            .arg(&unit.python)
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
    // A candidate without the native step has no relation to create.
    if checkout
        .join(plangraph_cli::land::keeper_schema::NATIVE_PATH)
        .is_file()
    {
        plangraph_cli::keeper_policy::project_spec_gate::migrate::apply(&migration_dsn, None)?;
    }
    checked(admin()?.arg("check-schema"), "runtime schema verification")?;
    checked(
        Command::new("systemctl").args(["--user", "restart", SERVICE]),
        "service restart",
    )
}

struct KeeperUnit {
    directory: PathBuf,
    python: String,
    config: PathBuf,
    environment: Vec<String>,
    files: Vec<(String, bool)>,
    unsets: Vec<String>,
}

impl KeeperUnit {
    fn read() -> Result<Self, String> {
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
        let program = entry[0]
            .as_str()
            .filter(|program| Path::new(program).is_absolute())
            .ok_or("keeper ExecStart must name an absolute program")?;
        let argv: Vec<String> = serde_json::from_value(entry[1].clone())
            .map_err(|_| "could not read keeper ExecStart arguments")?;
        if argv.first().is_none_or(|argv0| argv0 != program)
            || entry[2].as_array().is_none_or(|flags| !flags.is_empty())
        {
            return Err(NOT_THE_DAEMON.into());
        }
        let mut unit = Self {
            directory: property(directory)?,
            python: String::new(),
            config: PathBuf::new(),
            environment: property(environment)?,
            files: property(files)?,
            unsets: property(unsets)?,
        };
        let (python, config) = unit.invocation(&argv)?;
        if config.contains('$') {
            return Err(NOT_THE_DAEMON.into());
        }
        (unit.python, unit.config) = (python, config.into());
        Ok(unit)
    }

    /// The interpreter and configuration of the two daemon forms: the Python module, or the
    /// shipped `serve-merge-refresh` command, which picks its interpreter from `--python`, else
    /// `PG_KEEPER_PYTHON`, else the system one.
    fn invocation<'a>(&self, argv: &'a [String]) -> Result<(String, &'a str), String> {
        match argv {
            [python, module, daemon, flag, config]
                if module == "-m" && daemon == "plangraph.keeper.daemon" && flag == "--config" =>
            {
                Ok((python.clone(), config))
            }
            [_, group, verb, options @ ..]
                if group == "keeper-policy" && verb == "serve-merge-refresh" =>
            {
                let (pairs, rest) = options.as_chunks::<2>();
                let value = |name: &str| {
                    let pair = pairs.iter().find(|[flag, _]| flag == name);
                    pair.map(|[_, value]| value.as_str())
                };
                let known = pairs.iter().all(|[flag, _]| {
                    matches!(flag.as_str(), "--config" | "--cursor-state" | "--python")
                });
                let config = value("--config")
                    .filter(|_| known && rest.is_empty())
                    .ok_or(NOT_THE_DAEMON)?;
                let python = match value("--python") {
                    Some(python) => python.into(),
                    None => self
                        .variable("PG_KEEPER_PYTHON")?
                        .unwrap_or_else(|| "/usr/bin/python3".into()),
                };
                Ok((python, config))
            }
            _ => Err(NOT_THE_DAEMON.into()),
        }
    }

    /// A variable as the unit gives it to the daemon; its files override `Environment=`.
    fn variable(&self, name: &str) -> Result<Option<String>, String> {
        if self.unsets.iter().any(|unset| unset == name) {
            return Ok(None);
        }
        let assigned = |line: &str| {
            let value = line.trim().strip_prefix(name)?.strip_prefix('=')?;
            Some(value.trim_matches(['"', '\'']).to_owned())
        };
        let mut found = self
            .environment
            .iter()
            .filter_map(|line| assigned(line))
            .last();
        for (file, optional) in &self.files {
            match std::fs::read_to_string(file) {
                Ok(text) => found = text.lines().filter_map(assigned).last().or(found),
                Err(_) if *optional => {}
                Err(error) => return Err(format!("keeper environment file: {error}")),
            }
        }
        Ok(found.filter(|value| !value.is_empty()))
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
