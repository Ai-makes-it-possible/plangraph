//! Alarm when a host holds no recent verified Keeper dump, or no restore test passed lately.
//! The keeper host's ledger says which dumps passed; a copy host only ever gives a dump name
//! to a verified copy. A host that cannot be read alarms once that has lasted as long as a
//! dump may age.

use super::{Context, Observation};

pub(super) const ID: &str = "keeper.backup";

/// Read the newest verified dump on this host and on every copy host.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    #[cfg(unix)]
    {
        unix::evaluate(ctx)
    }
    #[cfg(not(unix))]
    {
        let _ = ctx;
        Err("the keeper backup check requires Unix".into())
    }
}

#[cfg(unix)]
mod unix {
    use super::{Context, Observation};
    use crate::oversight::finding::{Severity, Signal};
    use pg_keeper_backup::{copy, ledger::LEDGER_NAME, names};
    use pg_worker_core::{host_command::ssh, hosts::HostRegistry};
    use serde::{Deserialize, Serialize};
    use std::collections::{BTreeMap, BTreeSet};

    const RESTORE_LIMIT: i64 = 31 * 86_400;
    /// Map key and finding subject of this host; copy hosts use their names.
    const LOCAL: &str = "keeper-host";

    #[derive(Clone, Deserialize, Serialize)]
    struct Seen {
        read_at: i64,
        alarm: Option<String>,
    }

    struct Local {
        newest: Option<i64>,
        restored: Option<i64>,
    }

    fn at(stamp: &str) -> Option<i64> {
        names::unix_secs(stamp).and_then(|secs| i64::try_from(secs).ok())
    }

    /// The ledger's newest passed restore test, and the newest such dump still in the folder.
    fn local(ctx: &Context<'_>) -> Result<Local, String> {
        let dir = ctx.home.join(".local/share/plangraph/backups");
        let present: BTreeSet<String> = ctx
            .probe
            .list_dir(&dir)?
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        let text = ctx
            .probe
            .read_file(&dir.join(LEDGER_NAME))?
            .unwrap_or_default();
        let mut seen = Local {
            newest: None,
            restored: None,
        };
        for line in String::from_utf8_lossy(&text).lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let Some(stamp) = fields.first().and_then(|stamp| at(stamp)) else {
                continue;
            };
            if !fields.contains(&"verified=yes") {
                continue;
            }
            seen.restored = seen.restored.max(Some(stamp));
            if fields
                .iter()
                .filter_map(|field| field.strip_prefix("file="))
                .any(|file| present.contains(file))
            {
                seen.newest = seen.newest.max(Some(stamp));
            }
        }
        Ok(seen)
    }

    /// The copy hosts from the backup's settings file. That file also holds the database
    /// password, so only the one key is taken and no error quotes the content.
    fn copy_hosts(ctx: &Context<'_>) -> Result<Vec<String>, String> {
        let path = ctx.home.join(".config/plangraph/keeper-backup.env");
        let text = ctx.probe.read_file(&path)?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|line| {
                line.trim()
                    .strip_prefix(copy::HOSTS_SETTING)?
                    .strip_prefix('=')
            })
            .next_back()
            .map(copy::host_names)
            .unwrap_or_default())
    }

    /// The newest dump name in a copy host's folder.
    fn remote(
        ctx: &Context<'_>,
        registry: &HostRegistry,
        name: &str,
    ) -> Result<Option<i64>, String> {
        let place = copy::place(registry, name)?;
        let mut command = ssh(&place.route).map_err(|e| e.to_string())?;
        command.arg(format!("ls -1A -- {}", place.dir));
        let args: Vec<_> = command.get_args().filter_map(|arg| arg.to_str()).collect();
        let out = ctx.probe.run("ssh", &args)?;
        if out.code != Some(0) {
            return Err("the dump folder cannot be listed over ssh".into());
        }
        Ok(out
            .stdout
            .lines()
            .filter_map(|line| names::parse(line).and_then(|(_, stamp)| at(stamp)))
            .max())
    }

    fn stale(newest: Option<i64>, now: i64, limit: i64) -> Option<String> {
        match newest {
            None => Some("holds no verified Keeper dump".into()),
            Some(at) if now - at > limit => Some(format!(
                "newest verified Keeper dump is {}h old",
                (now - at) / 3_600
            )),
            Some(_) => None,
        }
    }

    fn alarm(subject: &str, summary: &str) -> Signal {
        Signal::new(subject, Severity::Urgent, summary)
    }

    pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
        let prior: BTreeMap<String, Seen> = if ctx.prior.is_null() {
            BTreeMap::new()
        } else {
            serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid backup history")?
        };
        let (now, limit) = (ctx.now, ctx.check.limit);
        let local = local(ctx);
        let hosts = copy_hosts(ctx)?;
        let mut readings = vec![(
            LOCAL.to_owned(),
            local.as_ref().map(|seen| seen.newest).map_err(Clone::clone),
        )];
        if !hosts.is_empty() {
            let config = crate::paths::config_from_env(ctx.home, ctx.env);
            let registry = HostRegistry::load(&config.join("hosts.json"))
                .map_err(|e| format!("cannot read host inventory: {e}"))?;
            for name in &hosts {
                readings.push((name.clone(), remote(ctx, &registry, name)));
            }
        }
        let mut signals = Vec::new();
        let mut next = BTreeMap::new();
        for (host, reading) in readings {
            let before = prior.get(&host).cloned().unwrap_or(Seen {
                read_at: now,
                alarm: None,
            });
            let seen = match reading {
                Ok(newest) => Seen {
                    read_at: now,
                    alarm: stale(newest, now, limit),
                },
                Err(error) if now - before.read_at > limit => Seen {
                    alarm: Some(format!(
                        "cannot be read for {}h: {error}",
                        (now - before.read_at) / 3_600
                    )),
                    ..before
                },
                Err(_) => before,
            };
            if let Some(reason) = &seen.alarm {
                let label = if host == LOCAL { ctx.host } else { &host };
                signals.push(alarm(&host, &format!("{label}: {reason}")));
            }
            next.insert(host, seen);
        }
        if hosts.is_empty() {
            signals.push(alarm(
                "copy-hosts",
                &format!("{} names no host for dump copies", copy::HOSTS_SETTING),
            ));
        }
        if let Ok(seen) = &local {
            if seen.restored.is_none_or(|at| now - at > RESTORE_LIMIT) {
                signals.push(alarm(
                    "restore",
                    "no Keeper dump passed a restore test in the last 31 days",
                ));
            }
        }
        Ok(Observation {
            signals,
            data: serde_json::to_value(next).map_err(|e| e.to_string())?,
            // Unread ledger: an open restore finding must not clear.
            complete: local.is_ok(),
            blind: None,
        })
    }
}
