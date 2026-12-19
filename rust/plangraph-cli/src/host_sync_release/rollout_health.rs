//! Read-only rollout health probes.
use pg_worker_core::{host_command, redact};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsStr,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

/// Retry one failed probe after a short pause, returning only the second failure.
pub(super) fn retry<T>(
    step: &str,
    mut probe: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    probe().or_else(|error| {
        eprintln!("RETRY host-sync {step}: {}", redact::redact(&error));
        std::thread::sleep(Duration::from_secs(1));
        probe()
    })
}

/// Run one bounded command on the candidate checkout and surface its sanitized failure.
pub(super) fn command(repo: &Path, program: &OsStr, args: &[&str]) -> Result<String, String> {
    capture(repo, Command::new(program).args(args))
}

/// Run a fully configured health command within the rollout probe budget.
fn capture(repo: &Path, command: &mut Command) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = host_command::capture(
        command.current_dir(repo).stdin(Stdio::null()),
        Duration::from_secs(30),
    )
    .map_err(|error| format!("{program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Exercise each installed executable at its harmless CLI entry point.
pub(super) fn binary_health(repo: &Path, bin: &Path, names: &[String]) -> Result<(), String> {
    let isolated = retry("binary-health setup", || {
        tempfile::tempdir().map_err(|e| e.to_string())
    })?;
    for name in names {
        retry("binary-health", || {
            binary_probe(repo, &bin.join(name), isolated.path(), name)
        })?;
    }
    Ok(())
}

/// Invoke one installed binary using its read-only entry point.
fn binary_probe(repo: &Path, exe: &Path, isolated: &Path, name: &str) -> Result<(), String> {
    let probe = name.strip_suffix(".exe").unwrap_or(name);
    let (args, usage_exit) = match probe {
        "pg-spawnd" => {
            command(repo, exe.as_os_str(), &["health", "probe", "--json"])?;
            return Ok(());
        }
        "pg-disk-hygiene" | "pg-worktree-sweep" | "flow-watchdog" | "pg-process-cwds" => {
            (&["--help"][..], 1)
        }
        "pg-keeper-backup" => (&["--help"][..], 2),
        "pg-ctx" | "turn-budget-hook" => (&["--help"][..], 0),
        "pg-host-readiness" => (&["--child-start"][..], 0),
        "plangraph" | "plangraph-spawn" | "pg-telemetry" => (&["--version"][..], 0),
        // Readback already checks executable digests for tools without a supported smoke verb.
        _ => return Ok(()),
    };
    let output = host_command::capture(
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .current_dir(isolated)
            .env_clear()
            .env("HOME", isolated)
            .env("USERPROFILE", isolated),
        Duration::from_secs(30),
    )
    .map_err(|e| format!("{name}: {e}"))?;
    if !output.status.success() && output.status.code() != Some(usage_exit) {
        return Err(format!(
            "{name} exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// Read Keeper identity and check the expected reader when configured.
pub(super) fn keeper_health(
    repo: &Path,
    argv: &[String],
    principal: Option<&str>,
) -> Result<(), String> {
    let args = argv[1..].iter().map(String::as_str).collect::<Vec<_>>();
    let output = command(repo, OsStr::new(&argv[0]), &args)?;
    principal.map_or(Ok(()), |name| verify_reader(output.as_bytes(), name))
}

/// Check the Keeper server authenticated the expected host reader.
pub(super) fn verify_reader(output: &[u8], principal: &str) -> Result<(), String> {
    let reader: serde_json::Value =
        serde_json::from_slice(output).map_err(|_| "Keeper whoami returned invalid JSON")?;
    if reader["name"] != principal || reader["role"] != "reader" {
        return Err("Keeper whoami principal or reader role mismatch".into());
    }
    Ok(())
}

/// Plan a research seat with the configured spawner's own routing and harness admission.
/// The route stops before launch preparation needs a Cargo target.
pub(super) fn research_route(argv: &[String]) -> Option<Vec<String>> {
    let verb = argv.iter().skip(1).position(|arg| arg == "spawn")? + 1;
    let mut route = argv[..verb].to_vec();
    route.extend(["route", "--role", "research", "--json", "--card"].map(str::to_owned));
    // The spawner requires a positive estimate. A route check sends no model request.
    route.push(
        serde_json::json!({"task": "Verify host rollout research routing", "estimate_tokens": 1})
            .to_string(),
    );
    Some(route)
}

/// Require an eligible local research route, or execute a site-supplied probe wrapper.
pub(super) fn spawn_health(repo: &Path, argv: &[String]) -> Result<(), String> {
    let route = research_route(argv);
    let argv = route.as_deref().unwrap_or(argv);
    let mut command = spawn_command(repo, argv)?;
    if route.is_none() {
        return capture(repo, &mut command).map(|_| ());
    }
    let output = capture(repo, command.env("PLANGRAPH_OWN_HARNESS", "on"))?;
    let plan: serde_json::Value = serde_json::from_str(&output)
        .map_err(|error| format!("invalid research route: {error}"))?;
    if plan["first_leg"]["id"].as_str().is_none_or(str::is_empty)
        || plan["first_leg"]["harness"]
            .as_str()
            .is_none_or(str::is_empty)
    {
        return Err("no eligible research leg on this host".into());
    }
    Ok(())
}

/// Prepend the release source to both inherited and explicitly wrapped Python paths.
fn spawn_command(repo: &Path, argv: &[String]) -> Result<Command, String> {
    let pythonpath = |existing: Option<&OsStr>| {
        env::join_paths(
            std::iter::once(repo.join("src")).chain(
                existing
                    .into_iter()
                    .flat_map(env::split_paths)
                    .filter(|path| !path.as_os_str().is_empty()),
            ),
        )
        .map_err(|error| format!("release Python path: {error}"))
    };
    let mut command = Command::new(&argv[0]);
    command.env(
        "PYTHONPATH",
        pythonpath(env::var_os("PYTHONPATH").as_deref())?,
    );
    let wrapper = Path::new(&argv[0]).file_name() == Some(OsStr::new("env"));
    if wrapper {
        let (offset, inherit_pythonpath) = env_assignments(&argv[1..])?;
        let start = offset + 1;
        let end = argv[start..]
            .iter()
            .position(|arg| !arg.contains('='))
            .map_or(argv.len(), |offset| start + offset);
        let effective = (start..end).rev().find_map(|index| {
            argv[index]
                .strip_prefix("PYTHONPATH=")
                .map(|path| (index, path))
        });
        let inherited = inherit_pythonpath
            .then(|| env::var_os("PYTHONPATH"))
            .flatten();
        let (at, old, after) = effective
            .map_or((end, inherited.as_deref(), end), |(index, path)| {
                (index, Some(OsStr::new(path)), index + 1)
            });
        let mut assignment = std::ffi::OsString::from("PYTHONPATH=");
        assignment.push(pythonpath(old)?);
        command
            .args(&argv[1..at])
            .arg(assignment)
            .args(&argv[after..]);
        return Ok(command);
    }
    command.args(&argv[1..]);
    Ok(command)
}

/// Locate the assignment prefix after env's switches and their operands.
fn env_assignments(mut args: &[String]) -> Result<(usize, bool), String> {
    let total = args.len();
    let mut inherit_pythonpath = true;
    while let Some(arg) = args.first() {
        if arg == "--" {
            args = &args[1..];
            break;
        }
        if arg == "-" || !arg.starts_with('-') {
            break;
        }
        let (width, inherits) = env_switches(arg, args.get(1).map(String::as_str))?;
        args = &args[width..];
        inherit_pythonpath &= inherits;
    }
    // GNU env treats a lone dash after the options as an empty environment.
    if args.first().is_some_and(|arg| arg == "-") {
        args = &args[1..];
        inherit_pythonpath = false;
    }
    Ok((total - args.len(), inherit_pythonpath))
}

/// Walk a short option cluster or a single long option, consuming one required operand.
fn env_switches(arg: &str, following: Option<&str>) -> Result<(usize, bool), String> {
    let (long, short) = if let Some(option) = arg.strip_prefix("--") {
        let (name, value) = option
            .split_once('=')
            .map_or((option, None), |(name, value)| (name, Some(value)));
        (Some((env_long_option(name)?, value)), "")
    } else {
        (None, &arg[1..])
    };
    let mut inherit_pythonpath = true;
    let options = long
        .into_iter()
        .chain(short.char_indices().map(|(index, flag)| {
            let rest = &short[index + flag.len_utf8()..];
            (flag, (!rest.is_empty()).then_some(rest))
        }));
    for (flag, value) in options {
        match flag {
            'S' => return Err("spawn env: split-string obscures the command boundary".into()),
            'i' => inherit_pythonpath = false,
            'u' | 'C' | 'a' => {
                let operand = value
                    .or(following)
                    .ok_or("spawn env: missing option argument")?;
                inherit_pythonpath &= flag != 'u' || operand != "PYTHONPATH";
                return Ok((if value.is_some() { 1 } else { 2 }, inherit_pythonpath));
            }
            '0' | 'v' | 's' => {}
            _ => return Err(format!("spawn env: unsupported option {arg}")),
        }
    }
    Ok((1, inherit_pythonpath))
}

/// Resolve GNU env's unambiguous long option prefixes.
fn env_long_option(name: &str) -> Result<char, String> {
    let options = [
        ("argv0", 'a'),
        ("block-signal", 's'),
        ("chdir", 'C'),
        ("debug", 'v'),
        ("default-signal", 's'),
        ("help", 'h'),
        ("ignore-environment", 'i'),
        ("ignore-signal", 's'),
        ("list-signal-handling", 's'),
        ("null", '0'),
        ("split-string", 'S'),
        ("unset", 'u'),
        ("version", 'V'),
    ];
    let mut prefixes = options
        .iter()
        .filter(|(option, _)| option.starts_with(name));
    if let Some(&(option, flag)) = prefixes.next() {
        if option == name || prefixes.next().is_none() {
            return Ok(flag);
        }
    }
    Err(format!("spawn env: unknown or ambiguous option --{name}"))
}

/// Capture failed unit names without systemd's optional status glyph.
pub(super) fn failed_units(repo: &Path) -> Result<BTreeSet<String>, String> {
    let result = command(
        repo,
        OsStr::new("systemctl"),
        &[
            "--user",
            "list-units",
            "--state=failed",
            "--plain",
            "--full",
            "--no-legend",
            "--no-pager",
        ],
    )?;
    Ok(result
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let unit = match fields.next()? {
                "●" | "×" => fields.next()?,
                unit => unit,
            };
            Some(unit.to_owned())
        })
        .collect())
}

#[cfg(test)]
mod env_assignment_tests {
    use super::env_assignments;

    /// Env options end before assignments even when options are clustered or abbreviated.
    #[test]
    fn env_options_preserve_the_requested_inheritance_and_command_boundary() {
        for (options, inherit) in [
            (vec!["-u", "PYTHONPATH"], false),
            (vec!["--unset=PYTHONPATH"], false),
            (vec!["-i"], false),
            (vec!["-u", "OTHER"], true),
            (vec!["--chdir", "/fixture", "--"], true),
            (vec!["-iu", "PYTHONPATH"], false),
            (vec!["-vuPYTHONPATH"], false),
            (vec!["--unse", "PYTHONPATH"], false),
            (vec!["--chd=/fixture"], true),
            (vec!["--ignore-s", "--"], true),
            (vec!["--", "-"], false),
        ] {
            let args: Vec<String> = options
                .iter()
                .copied()
                .chain(["X=y", "program", "PYTHONPATH=argument"])
                .map(String::from)
                .collect();
            assert_eq!(env_assignments(&args).unwrap(), (options.len(), inherit));
        }
    }

    /// Split strings hide the argument boundary in both the short and long option forms.
    #[test]
    fn env_rejects_split_strings_in_clusters_and_long_prefixes() {
        for option in ["-iSprogram", "-vS", "--split=program", "--s"] {
            let error = env_assignments(&[option.into(), "program".into()]).unwrap_err();
            assert!(error.contains("split-string"), "{option}: {error}");
        }
    }
}
