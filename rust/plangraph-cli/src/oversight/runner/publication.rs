use super::*;

pub(super) fn apply<'a>(
    runtime: &Runtime,
    store: &Store,
    (now, at, forced): (i64, DateTime<Utc>, Option<&str>),
    pending: Pending<'a>,
    results: &BTreeMap<String, Result<Observation, String>>,
    (heartbeat, report): (&mut Heartbeat, &mut RunReport),
    checkpoints: &mut Checkpoints<'a>,
) -> Result<(), String> {
    let default_blind = Check::meta_blind();
    let blind = blind_check(&runtime.config, &default_blind);
    store.edit(|inbox| {
        for (id, (check, path, mut prior, reset, started)) in pending {
            let result = results.get(id.as_str());
            let observation = result.and_then(|result| result.as_ref().ok());
            // A forced `host.load` is a diagnostic: it reads the scheduled baseline and changes
            // neither it, the schedule nor any finding.
            if forced.is_some() && id == checks::HOST_LOAD_ID {
                let failed = match result {
                    Some(Ok(observation)) => {
                        report.diagnostic = Some(observation.data["hosts"].clone());
                        observation.blind.clone()
                    }
                    Some(Err(error)) => Some(error.clone()),
                    None => Some("evaluator did not answer".into()),
                };
                if let Some(reason) = failed {
                    report.blind += 1;
                    let safe = one_line(&pg_worker_core::redact::redact(&reason), 150);
                    report.errors.insert(id.clone(), safe);
                }
                if prior.invalidate_forced_coverage(check, now, observation) || reset {
                    checkpoints.insert(id, (path, prior));
                } else {
                    heartbeat.pending_coverage_writes.remove(id);
                }
                continue;
            }
            let reason;
            let mut new_state = None;
            match result {
                Some(Ok(observation)) => {
                    if id == checks::feeder_shadow::ID {
                        report.shadow = Some(observation.data.clone());
                    }
                    if let Some(names) = observation.data.get("not_checked") {
                        eprintln!("NOT-CHECKED {id} {names}");
                        report.not_checked.insert(id.clone(), names.clone());
                    }
                    let mut dropped = 0;
                    // A pass without signals still clears what it observed as absent.
                    let absent = checks::known_absences(id, &observation.data);
                    if observation.complete || !observation.signals.is_empty() || !absent.is_empty()
                    {
                        let change = inbox.observe_with_known_absences(
                            &reading(&runtime.host, check, None, now, check.period),
                            observation.signals.clone(),
                            observation.complete,
                            &absent,
                        );
                        report.urgent.extend(change.urgent);
                        report.dropped += change.dropped;
                        dropped = change.dropped;
                    }
                    if dropped == 0 {
                        new_state = Some(observation.data.clone());
                    }
                    reason = observation.blind.as_deref();
                    if reason.is_none() {
                        prior.blind = 0;
                    }
                }
                Some(Err(error)) => reason = Some(error.as_str()),
                None if started => reason = Some("evaluator timed out"),
                None => reason = Some("evaluator could not start"),
            }
            let blind_signals = reason.map_or_else(Vec::new, |reason| {
                report.blind += 1;
                prior.blind = prior.blind.saturating_add(1);
                let safe = one_line(&pg_worker_core::redact::redact(reason), 150);
                report.errors.insert(id.clone(), safe.clone());
                let severity = if prior.blind >= blind.urgent {
                    Severity::Urgent
                } else {
                    Severity::Warn
                };
                let mut signal = Signal::new(id, severity, &format!("{id}: {safe}"));
                signal.evidence = json!({"check": id, "reason": safe, "consecutive": prior.blind});
                vec![signal]
            });
            let delta = inbox.observe(
                &reading(&runtime.host, blind, Some(id), now, check.period),
                blind_signals,
            );
            report.urgent.extend(delta.urgent);
            report.dropped += delta.dropped;
            if id == checks::feeder_shadow::ID && !matches!(result, Some(Ok(_))) {
                prior.data = Value::Null;
            }
            if let Some(data) = new_state {
                prior.data = data;
            }
            if forced.is_none() {
                let previous = prior
                    .red_coverage
                    .as_ref()
                    .filter(|_| prior.last_run.is_none_or(|last| now >= last));
                prior.red_coverage = observation.and_then(|observation| {
                    RedCoverage::observe(previous, check, now, observation)
                });
                report
                    .deletion_candidates
                    .extend(prior.deletion_candidate(check, now));
            } else {
                prior.invalidate_forced_coverage(check, now, observation);
            }
            heartbeat.checks.insert(
                id.clone(),
                Evaluation {
                    at,
                    ok: reason.is_none(),
                },
            );
            prior.last_run = Some(now);
            checkpoints.insert(id, (path, prior));
        }
        // The diagnostic files no overflow finding and takes up no line to send.
        if forced == Some(checks::HOST_LOAD_ID) {
            return Ok(());
        }
        let dropped = if report.dropped > 0 {
            vec![Signal::new(
                "",
                Severity::Warn,
                &format!("{} findings exceeded the per-run limit", report.dropped),
            )]
        } else {
            Vec::new()
        };
        let flood = inbox.observe(
            &Reading {
                host: &runtime.host,
                check: "oversight.flood",
                probe: None,
                dedup: "<check>:<host>",
                to: &["overseer".into()],
                now,
                period: RUNNER_PERIOD,
                clear_after: 3,
            },
            dropped,
        );
        report.urgent.extend(flood.urgent);
        // Due from here on, in the same write as the findings; then what earlier runs left due.
        inbox.owe(&report.urgent);
        let left = inbox.still_owed(&runtime.host, &report.urgent);
        report.urgent.extend(left);
        Ok(())
    })
}
