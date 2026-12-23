//! Change the native Keeper schema through the running binary while the Keeper is quiesced.
use super::{checked, KeeperUnit, SERVICE};
use plangraph_cli::{keeper_deployment_schema as deployment, keeper_revert_schema as revert};
use serde_json::{json, Value};
use std::{io::Write, path::Path, process::Command};

const DEPLOYMENT_USAGE: &str = "usage: keeper-restart --deployment-state --dry-run --close-keys FILE CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE | --deployment-state --apply --go DECISION PR REPOSITORY HEAD --backup-dir DIR CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE";
const REVERT_USAGE: &str = "usage: keeper-restart --revert-close --apply|--rollback --go DECISION PR REPOSITORY HEAD --backup-dir DIR CHECKOUT KEEPER_CONFIG MIGRATION_DSN_FILE";

/// Handle the two native schema forms; `None` leaves the arguments to the other restarts.
pub(super) fn run(args: &[String]) -> Option<Result<Value, String>> {
    match args.split_first() {
        Some((flag, rest)) if flag == "--deployment-state" => Some(deployment_state(rest)),
        Some((flag, rest)) if flag == "--revert-close" => Some(revert_close(rest)),
        _ => None,
    }
}

/// Rehearse on a copy, or install the deployment state.
fn deployment_state(args: &[String]) -> Result<Value, String> {
    match args {
        [mode, flag, keys, checkout, config, dsn]
            if mode == "--dry-run" && flag == "--close-keys" =>
        {
            deployment_environment(Path::new(checkout))?;
            // The rehearsal opens only the copy's runtime reader.
            deployment::rehearse(Path::new(config), Path::new(keys), Path::new(dsn))
        }
        [mode, go_flag, decision, pr, slug, head, backup_flag, backup, checkout, config, dsn]
            if mode == "--apply" && go_flag == "--go" && backup_flag == "--backup-dir" =>
        {
            let go = [decision.clone(), pr.clone(), slug.clone(), head.clone()];
            held(checkout, config, || {
                deployment::migrate(
                    Path::new(config),
                    Path::new(dsn),
                    Path::new(checkout),
                    &go,
                    Path::new(backup),
                )
            })?;
            Ok(json!({"migration": deployment::VERSION,"startup":"verified"}))
        }
        _ => Err(DEPLOYMENT_USAGE.into()),
    }
}

/// Install the close reversal step, or take it out again.
fn revert_close(args: &[String]) -> Result<Value, String> {
    match args {
        [mode, go_flag, decision, pr, slug, head, backup_flag, backup, checkout, config, dsn]
            if matches!(mode.as_str(), "--apply" | "--rollback")
                && go_flag == "--go"
                && backup_flag == "--backup-dir" =>
        {
            let go = [decision.clone(), pr.clone(), slug.clone(), head.clone()];
            held(checkout, config, || {
                revert::migrate(
                    mode == "--rollback",
                    Path::new(config),
                    Path::new(dsn),
                    Path::new(checkout),
                    &go,
                    Path::new(backup),
                )
            })?;
            Ok(json!({"migration": revert::VERSION,"startup":"verified"}))
        }
        _ => Err(REVERT_USAGE.into()),
    }
}

/// Run a migration between the quiesced-Keeper checks and a verified start.
fn held(
    checkout: &str,
    config: &str,
    migrate: impl FnOnce() -> Result<Value, String>,
) -> Result<(), String> {
    deployment_environment(Path::new(checkout))?;
    require_merge_hold()?;
    let unit = KeeperUnit::read_mode(true)?;
    let current = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|_| "cannot resolve the running migration binary")?;
    if Path::new(&unit.executable).canonicalize().ok().as_ref() != Some(&current) {
        return Err("native Keeper ExecStart must use the running migration binary".into());
    }
    for (configured, supplied) in [(&unit.directory, checkout), (&unit.config, config)] {
        let supplied = Path::new(supplied)
            .canonicalize()
            .map_err(|_| "invalid migration path")?;
        if configured.canonicalize().ok().as_ref() != Some(&supplied) {
            return Err(
                "migration checkout and configuration must match the native Keeper unit".into(),
            );
        }
    }
    let service = Command::new("systemctl")
        .args(["--user", "show", "-p", "ActiveState", "--value", SERVICE])
        .output()
        .map_err(|_| "cannot read Keeper unit state")?;
    if !service.status.success() || service.stdout != b"inactive\n" {
        return Err("Keeper traffic must be quiesced and the Keeper unit inactive".into());
    }
    let receipt = migrate()?;
    // The schema has changed, so the service starts before anything else can go wrong.
    let startup = checked(
        Command::new("systemctl").args(["--user", "start", SERVICE]),
        "start Keeper after native migration",
    )
    .and_then(|()| plangraph_cli::keeper_deploy::verify_migration_startup());
    // A full or closed standard output loses the receipt, never the command.
    let _ = writeln!(std::io::stdout(), "{receipt}");
    if let Err(reason) = startup {
        return Err(
            match checked(
                Command::new("systemctl").args(["--user", "stop", SERVICE]),
                "keep Keeper quiesced after failed migration startup",
            ) {
                Ok(()) => format!("{reason}; Keeper remains offline for protected recovery"),
                Err(stop) => format!("{reason}; {stop}; Keeper may still be running"),
            },
        );
    }
    Ok(())
}

/// Use the nominated checkout's frozen Keeper modules without changing shared deployment settings.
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
