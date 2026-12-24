//! Read-only systemd queries shared by deploy status and train host readback.
use super::Scope;
use std::collections::BTreeMap;
use std::process::Command;

const SHOW_PROPERTIES: &str = "LoadState,ActiveState,UnitFileState,NeedDaemonReload,FragmentPath,InvocationID,Result,ExecMainStatus,ExecMainStartTimestampMonotonic,ExecMainExitTimestampMonotonic";

/// Persistent and runtime enablement both authorize a unit's automatic activation.
pub(crate) fn enabled(state: &str) -> bool {
    matches!(state, "enabled" | "enabled-runtime")
}

/// Evidence that a held unit has neither automatic activation nor activity.
pub(crate) fn held_inactive(file_state: Option<&str>, activity: Option<&str>) -> bool {
    activity == Some("inactive")
        && file_state.is_some_and(|state| {
            matches!(
                state,
                "disabled"
                    | "masked"
                    | "masked-runtime"
                    | "static"
                    | "alias"
                    | "linked"
                    | "linked-runtime"
                    | "indirect"
                    | "generated"
                    | "transient"
            )
        })
}

pub trait Systemctl {
    /// Read the properties of one installed unit from its manager.
    fn show(&self, scope: Scope, unit: &str) -> Result<String, String>;
}

/// The `systemctl show` call for one unit, for a caller that runs it under its own limit.
pub(crate) fn show_command(scope: Scope, unit: &str) -> Command {
    let mut command = Command::new("systemctl");
    if scope == Scope::User {
        command.arg("--user");
    }
    command.args(["show", "-p", SHOW_PROPERTIES, "--", unit]);
    command
}

pub struct HostSystemctl;

impl Systemctl for HostSystemctl {
    fn show(&self, scope: Scope, unit: &str) -> Result<String, String> {
        let output = show_command(scope, unit)
            .output()
            .map_err(|err| format!("systemctl show {unit}: {err}"))?;
        if !output.status.success() {
            return Err(format!("systemctl show {unit}: {}", output.status));
        }
        String::from_utf8(output.stdout).map_err(|err| format!("systemctl show {unit}: {err}"))
    }
}

pub(crate) struct Properties<'a>(BTreeMap<&'a str, &'a str>);

impl<'a> Properties<'a> {
    pub(crate) fn parse(text: &'a str) -> Self {
        Self(
            text.lines()
                .filter_map(|line| line.split_once('='))
                .collect(),
        )
    }

    pub(crate) fn get(&self, key: &str) -> Option<&'a str> {
        self.0
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty() && *value != "n/a")
    }
}
