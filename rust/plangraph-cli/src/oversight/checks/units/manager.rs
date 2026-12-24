//! Read-only queries of the user and system unit managers.
use crate::deploy_manifest::Scope;
use crate::oversight::probe::Probe;
use std::collections::BTreeSet;

/// Name the systemd scope as it is spelled in baseline entries.
pub(super) fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::User => "user",
        Scope::System => "system",
    }
}

/// Query the requested systemd manager and require a successful exit.
pub(in crate::oversight::checks) fn systemctl(
    probe: &dyn Probe,
    scope: Scope,
    args: &[&str],
) -> Result<String, String> {
    let mut command = vec![match scope {
        Scope::User => "--user",
        Scope::System => "--system",
    }];
    command.extend(args);
    let output = probe.run("systemctl", &command)?;
    if output.code != Some(0) {
        return Err(format!("systemctl {} did not succeed", args.join(" ")));
    }
    Ok(output.stdout)
}

/// List units known to the requested manager.
pub(super) fn installed_units(probe: &dyn Probe, scope: Scope) -> Result<Vec<String>, String> {
    let units = systemctl(
        probe,
        scope,
        &[
            "list-units",
            "--all",
            "--plain",
            "--no-legend",
            "--no-pager",
        ],
    )?;
    Ok(units
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

/// Return the scoped unit names used by the failure baseline and its evaluator.
pub(in crate::oversight) fn failed_units(probe: &dyn Probe) -> Result<BTreeSet<String>, String> {
    let mut units = BTreeSet::new();
    for scope in [Scope::User, Scope::System] {
        for name in failed_in_scope(probe, scope)? {
            units.insert(format!("{}/{name}", scope_label(scope)));
        }
    }
    Ok(units)
}

/// Read failed unit names from one unit manager, rejecting malformed output.
pub(in crate::oversight) fn failed_in_scope(
    probe: &dyn Probe,
    scope: Scope,
) -> Result<Vec<String>, String> {
    let text = systemctl(
        probe,
        scope,
        &["--failed", "--plain", "--no-legend", "--no-pager"],
    )?;
    text.lines()
        .filter(|row| !row.trim().is_empty())
        .map(|row| {
            let mut fields = row.split_whitespace();
            let name = fields.next().ok_or("invalid failed unit")?;
            if fields.nth(1) != Some("failed") {
                return Err("unexpected failed-unit response".into());
            }
            Ok(name.to_owned())
        })
        .collect()
}
