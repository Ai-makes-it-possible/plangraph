//! Alarm when a host holds no recent verified Keeper dump, or no restore test passed lately.
//! Only a dump that passed its restore test has a plain dump name, so the names say how old
//! the newest one is; on this host the ledger also rules out a plain name that an earlier
//! release gave an untested dump. Every place is judged by itself; one that cannot be read
//! keeps what it last said and alarms once that has lasted as long as a dump may age.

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
    use pg_keeper_backup::{copy, ledger, names};
    use pg_worker_core::host_command::ssh;
    use pg_worker_core::hosts::{HostEntry, HostRegistry};
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;
    use std::path::Path;

    const RESTORE_LIMIT: i64 = 31 * 86_400;
    /// Subjects of the places that are no copy host; no host id starts with `_`.
    const LOCAL: &str = "_keeper";
    const RESTORE: &str = "_restore-test";
    const REGISTRY: &str = "_copy-hosts";
    /// The finding subject of the restore alarm; no host id holds a `:`.
    const RESTORE_FINDING: &str = "restore:";

    #[derive(Clone, Deserialize, Serialize)]
    struct Seen {
        read_at: i64,
        alarm: Option<String>,
    }

    /// One place as this run found it: what is wrong there, or why it was not read.
    type Reading = Result<Option<String>, String>;

    fn dumped_at(name: &str) -> Option<i64> {
        let (_, stamp) = names::parse(name)?;
        i64::try_from(names::unix_secs(stamp)?).ok()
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

    /// The ledger of this host, empty when there is none yet.
    fn ledger_text(ctx: &Context<'_>, dir: &Path) -> Result<String, String> {
        let bytes = ctx.probe.read_file(&dir.join(ledger::LEDGER_NAME))?;
        Ok(String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned())
    }

    /// The age of the newest dump file in the backup folder of this host that the ledger
    /// does not show as untested. A folder without a fresh name says so even when the ledger
    /// cannot be read.
    fn local(ctx: &Context<'_>, dir: &Path) -> Reading {
        let text = ledger_text(ctx, dir);
        let untested = ledger::untested(text.as_deref().unwrap_or_default());
        let mut newest = None;
        for path in ctx.probe.list_dir(dir)? {
            let name = path.file_name().and_then(|name| name.to_str());
            let Some((name, at)) = name.and_then(|name| Some((name, dumped_at(name)?))) else {
                continue;
            };
            if !untested.contains(name) && ctx.probe.stat(&path)?.is_some_and(|meta| meta.file) {
                newest = newest.max(Some(at));
            }
        }
        let found = stale(newest, ctx.now, ctx.check.limit);
        match text {
            Ok(_) => Ok(found),
            // Without the ledger a fresh name proves nothing, but a missing one does.
            Err(error) => found
                .map(|alarm| Some(format!("{alarm}; ledger not readable: {error}")))
                .ok_or(error),
        }
    }

    /// Whether the ledger of this host records a passed restore test lately.
    fn restore(ctx: &Context<'_>, dir: &Path) -> Reading {
        let last = ledger::passed(&ledger_text(ctx, dir)?)
            .max()
            .and_then(|secs| i64::try_from(secs).ok());
        Ok(last
            .is_none_or(|at| ctx.now - at > RESTORE_LIMIT)
            .then(|| "no Keeper dump passed a restore test in the last 31 days".into()))
    }

    /// The age of the newest dump name in a copy host's folder.
    fn remote(ctx: &Context<'_>, host: &HostEntry) -> Reading {
        let place = copy::place(host)?;
        let mut command = ssh(&place.route).map_err(|e| e.to_string())?;
        command.arg(copy::list_command(&place.dir));
        let args: Vec<_> = command.get_args().filter_map(|arg| arg.to_str()).collect();
        let out = ctx.probe.run("ssh", &args)?;
        let files = copy::listed(out.code, &out.stdout)
            .ok_or("the dump folder cannot be listed over ssh")?;
        let newest = files.iter().filter_map(|name| dumped_at(name)).max();
        Ok(stale(newest, ctx.now, ctx.check.limit))
    }

    /// The copy hosts of the registry. When it cannot be read, the hosts seen before stay.
    fn copies(ctx: &Context<'_>, prior: &BTreeMap<String, Seen>) -> Vec<(String, Reading)> {
        let config = crate::paths::config_from_env(ctx.home, ctx.env);
        match HostRegistry::load(&config.join("hosts.json")) {
            Ok(registry) => {
                let mut found: Vec<_> = copy::hosts(&registry)
                    .map(|host| (host.id.clone(), remote(ctx, host)))
                    .collect();
                let none = found
                    .is_empty()
                    .then(|| "names no host for dump copies".to_owned());
                found.insert(0, (REGISTRY.into(), Ok(none)));
                found
            }
            Err(error) => {
                let mut kept = vec![(REGISTRY.to_owned(), Err(error.to_string()))];
                for host in prior.keys().filter(|key| !key.starts_with('_')) {
                    let error = "the hosts registry cannot be read".to_owned();
                    kept.push((host.clone(), Err(error)));
                }
                kept
            }
        }
    }

    pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
        let prior: BTreeMap<String, Seen> = if ctx.prior.is_null() {
            BTreeMap::new()
        } else {
            serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid backup history")?
        };
        let (now, limit) = (ctx.now, ctx.check.limit);
        let dir = ctx.home.join(".local/share/plangraph/backups");
        let mut readings = vec![
            (LOCAL.to_owned(), local(ctx, &dir)),
            (RESTORE.to_owned(), restore(ctx, &dir)),
        ];
        readings.extend(copies(ctx, &prior));
        let mut signals = Vec::new();
        let mut next = BTreeMap::new();
        for (subject, reading) in readings {
            let before = prior.get(&subject).cloned().unwrap_or(Seen {
                read_at: now,
                alarm: None,
            });
            let seen = match reading {
                Ok(alarm) => Seen {
                    read_at: now,
                    alarm,
                },
                Err(error) => {
                    let unread = now.saturating_sub(before.read_at);
                    if unread > limit {
                        Seen {
                            alarm: Some(format!("cannot be read for {}h: {error}", unread / 3_600)),
                            ..before
                        }
                    } else {
                        before
                    }
                }
            };
            if let Some(reason) = &seen.alarm {
                let label = match subject.as_str() {
                    LOCAL => ctx.host,
                    RESTORE => "backup ledger",
                    REGISTRY => "hosts registry",
                    host => host,
                };
                let summary = format!("{label}: {reason}");
                let finding = match subject.as_str() {
                    RESTORE => RESTORE_FINDING,
                    other => other,
                };
                signals.push(Signal::new(finding, Severity::Urgent, &summary));
            }
            next.insert(subject, seen);
        }
        Ok(Observation {
            signals,
            data: serde_json::to_value(next).map_err(|e| e.to_string())?,
            // An unread place repeats its alarm above, so nothing of it clears.
            complete: true,
            blind: None,
        })
    }
}
