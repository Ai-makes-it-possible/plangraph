//! Accept the liveness watchdog's alert into the same inbox as scheduled checks.
use super::finding::{Severity, Signal};
use super::inbox::{Reading, Store};
use super::probe::SystemProbe;
use super::{load_config, send, Config, Runtime, BUILTIN};
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Instant};

/// Persist an external watchdog event before trying to notify the session.
pub(super) fn record(
    home: &Path,
    env: &BTreeMap<String, String>,
    host: &str,
    store: &Store,
    now: i64,
    args: &[String],
) -> Result<(), String> {
    let [text] = args else {
        return Err("usage: plangraph oversight router-alert MESSAGE".into());
    };
    let text = pg_worker_core::redact::redact(text.trim());
    if text.is_empty() {
        return Err("router alert is empty".into());
    }
    let urgent = store.edit(|inbox| {
        let reading = Reading {
            host,
            check: "router.liveness",
            probe: None,
            dedup: "<check>:<host>:<subject>",
            to: &["overseer".into()],
            now,
            period: 0,
            clear_after: 1,
        };
        let signal = Signal::new("router", Severity::Urgent, &text);
        let subject = signal.subject.clone();
        inbox.observe_with_coverage(&reading, vec![signal], true);
        inbox.owe_episode(&reading, &subject);
        Ok(inbox.still_owed(host, &[]))
    })?;
    let config = load_config(env).or_else(|error| {
        eprintln!("NOTIFY-CONFIG {error}; shipped oversight checks are used");
        Config::parse(BUILTIN)
    })?;
    let runtime = Runtime {
        config,
        env: env.clone(),
        host: host.into(),
        home: home.into(),
        roles: Default::default(),
        probe: Arc::new(SystemProbe { env: env.clone() }),
    };
    let spool = send::spool_dir(|name| env.get(name).map(String::as_str), home);
    let end = Instant::now() + send::DELIVERY_LIMIT;
    if let Some(failed) = send::delivery(store, &runtime, now, &spool, &urgent, end, &mut |line| {
        eprintln!("{line}");
    })? {
        send::record_unrecorded(store, &runtime, now, &failed)?;
    }
    Ok(())
}
