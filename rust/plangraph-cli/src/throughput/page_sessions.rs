//! Plot the stored harness totals and cautiously join a writer to its landing.
use super::*;
use pg_worker_core::resource_history::harness::{writer_role, Session};

impl Charts {
    /// Read harness rollups and attribution rows in the landing ledger's read transaction.
    pub(super) fn stored_sessions(
        &mut self,
        db: &Connection,
        repo: &str,
        window: &RangeInclusive<i64>,
        scope: &Dimensions,
        scrub: &impl Fn(Dimensions) -> Dimensions,
    ) -> Vec<(String, Session)> {
        let (start, end) = (*window.start(), *window.end());
        match table_exists(db, "throughput_harness_session") {
            Ok(false) => return Vec::new(),
            Err(_) => {
                self.session_gap("Harness sessions: landing rows unreadable.");
                return Vec::new();
            }
            Ok(true) => {}
        }
        let rows = query(
            db,
            &format!("SELECT day,host,model,role,project,tokens,samples,observed FROM throughput_harness_daily
                      WHERE repo=?1 AND day BETWEEN {start} AND {end} ORDER BY day,host,model,role,project"),
            repo,
        );
        if let Ok(rows) = rows {
            for row in rows {
                let dim = |field: &str| {
                    row[field]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned)
                };
                if let (Some(day), Some(value), Some(samples), Some(observed)) = (
                    row["day"].as_i64(),
                    row["tokens"].as_f64(),
                    row["samples"].as_u64(),
                    row["observed"].as_i64(),
                ) {
                    self.tokens.add(
                        scrub(Dimensions {
                            computer: dim("host"),
                            model: dim("model"),
                            label: dim("role"),
                            project: dim("project").or_else(|| scope.project.clone()),
                        }),
                        Point {
                            samples,
                            ..point(day, value)
                        },
                    );
                    note(&mut self.tokens.through, observed);
                }
            }
        } else {
            self.tokens
                .explain("Harness sessions: daily totals unreadable.");
        }
        if let Ok((missing, skipped)) = db.query_row(
            "SELECT count(*) FILTER (WHERE tokens IS NULL),
                    count(*) FILTER (WHERE summary->>'skipped_lines' > 0)
             FROM throughput_harness_session WHERE repo=?1 AND day BETWEEN ?2 AND ?3",
            rusqlite::params![repo, start, end],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        ) {
            if missing > 0 {
                self.tokens.explain(&format!(
                    "Closed harness sessions without recorded tokens: {missing}."
                ));
            }
            if skipped > 0 {
                self.session_gap(&format!(
                    "Stored harness sessions with oversized transcript lines: {skipped}."
                ));
            }
        }
        let earliest = start.saturating_sub(7 * DAY);
        let rows = query(
            db,
            &format!(
                "SELECT host,summary FROM throughput_harness_session
                      WHERE repo=?1 AND observed >= {earliest} AND day <= {end}
                            ORDER BY observed,session_id"
            ),
            repo,
        );
        match rows {
            Ok(rows) => rows
                .iter()
                .filter_map(|row| {
                    let host = row["host"].as_str()?;
                    let session = serde_json::from_str(row["summary"].as_str()?).ok();
                    if session.is_none() {
                        self.duration
                            .explain("Harness sessions: a stored writer row is invalid.");
                    }
                    Some((host.into(), session?))
                })
                .collect(),
            Err(_) => {
                self.duration
                    .explain("Harness sessions: writer rows unreadable.");
                Vec::new()
            }
        }
    }

    /// Keep the harness diagnosis on each chart fed by its measurements.
    pub(super) fn session_gap(&mut self, reason: &str) {
        self.tokens.explain(reason);
        self.duration.explain(reason);
    }

    /// Attribute a start when the checkout identifies one PR and a single writer preceded its merge.
    pub(super) fn harness_durations(
        &mut self,
        cohort: &Cohort,
        sessions: Vec<(String, Session)>,
        scope: Dimensions,
        spawner_heads: &BTreeSet<&str>,
        scrub: impl Fn(Dimensions) -> Dimensions,
    ) {
        let mut candidates: BTreeMap<u64, Option<(Dimensions, i64)>> = BTreeMap::new();
        for (host, row) in sessions {
            let project = row
                .item
                .as_deref()
                .and_then(|item| item.split_once(':'))
                .map(|(name, _)| name.to_owned())
                .or_else(|| scope.project.clone());
            let dimensions = scrub(Dimensions {
                computer: Some(host),
                model: row.model.clone(),
                label: row.role.clone(),
                project,
            });
            let Some(started) = row
                .started
                .filter(|_| row.role.as_deref().is_some_and(writer_role))
            else {
                continue;
            };
            let mut parts = cohort.parts.iter().filter(|(_, part)| match &part.branch {
                Some(branch) => row.branch.as_ref() == Some(branch),
                None => row
                    .item
                    .as_ref()
                    .is_some_and(|item| part.items.contains(item)),
            });
            let Some((&pr, part)) = parts.next() else {
                continue;
            };
            if parts.next().is_none()
                && part.at >= started
                && !spawner_heads.contains(part.head.as_str())
            {
                candidates
                    .entry(pr)
                    .and_modify(|candidate| *candidate = None)
                    .or_insert(Some((dimensions, part.at - started)));
            }
        }
        for (pr, candidate) in candidates {
            if let Some((dimensions, seconds)) = candidate {
                let at = cohort.parts[&pr].at;
                self.duration.add(dimensions, point(at, seconds as f64));
                note(&mut self.duration.through, at);
            } else {
                self.duration.explain(&format!(
                    "Multiple harness writers matched pull request #{pr}."
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::resource_history::harness::{Session, Tokens};
    use serde_json::json;

    /// A review does not compete with a writer for branch-to-merge attribution.
    #[test]
    fn telemetry_sessions_plot_unmatched_writer_duration_and_role_usage() {
        let mut cohort = Cohort::default();
        let branch = Some("codex/batch-fixture".to_owned());
        cohort.add(
            1,
            150,
            "fixture",
            &json!({"source_receipt":{"head_branch":branch}}),
        );
        let entry = |role: &str, total| {
            (
                "fixture".into(),
                Session {
                    id: pg_worker_core::resource_history::harness::session_tag(role),
                    ended: Some(145),
                    started: Some(100),
                    last: Some(145),
                    branch: branch.clone(),
                    role: Some(role.into()),
                    tokens: Some(Tokens {
                        total,
                        ..Tokens::default()
                    }),
                    ..Session::default()
                },
            )
        };
        let db = Connection::open_in_memory().unwrap();
        let inputs = Inputs {
            harness_rows: vec![entry("implement", 12), entry("review", 3)],
            ..Inputs::default()
        };
        crate::throughput::session_store::store(&db, "demo/repo", 200, &inputs).unwrap();
        let mut charts = Charts::default();
        let sessions = charts.stored_sessions(
            &db,
            "demo/repo",
            &(0..=200),
            &Dimensions::default(),
            &std::convert::identity,
        );
        charts.harness_durations(
            &cohort,
            sessions,
            Dimensions::default(),
            &BTreeSet::new(),
            std::convert::identity,
        );
        assert_eq!(charts.duration.series[0].values[0].value, 50.0);
        assert_eq!(charts.duration.series.len(), 1);
        assert_eq!(charts.tokens.series.len(), 2);
        assert_eq!(
            charts.tokens.series[1].dimensions.label.as_deref(),
            Some("review")
        );
        assert_eq!(charts.tokens.series[1].values[0].value, 3.0);
    }
}

#[cfg(test)]
mod stored_tests {
    use super::*;
    use crate::throughput::{session_store, sources, HOUR};
    use pg_worker_core::resource_history::harness;
    use serde_json::json;
    use std::fs;

    /// Collect a former repository, update a growing total once, and publish after the inventory expires.
    #[test]
    fn telemetry_sessions_keep_closed_totals_after_inventory_expires() {
        let now = chrono::Utc::now().timestamp();
        let old = (now - 9 * DAY).div_euclid(DAY) * DAY;
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("landing.db");
        let env = Env::from([
            ("HOME".into(), home.path().display().to_string()),
            ("PLANGRAPH_LANDING_DB".into(), path.display().to_string()),
            (
                "PLANGRAPH_THROUGHPUT_FORMER_REPO".into(),
                "Former/Repo".into(),
            ),
        ]);
        let repo = "Fixture/Repo";
        let db = Connection::open(path).unwrap();
        db.execute_batch(crate::throughput::database::SCHEMA)
            .unwrap();
        let inventory = home.path().join(harness::INVENTORY);
        fs::create_dir_all(inventory.parent().unwrap()).unwrap();
        let gh = home.path().join("gh");
        let reply = |name| {
            pg_worker_core::executable_test_support::write_executable(
                &gh,
                format!("#!/bin/sh\nprintf '%s\\n' '{{\"data\":{{\"repository\":{{\"nameWithOwner\":\"{name}\",\"defaultBranchRef\":{{\"name\":\"main\"}}}}}}}}'\n"),
            );
        };
        reply(repo);
        let row = |id, repository, role, total, last| {
            json!({"id":harness::session_tag(id),"repository":repository,"role":role,
                "last":last, "started":old+60, "ended":last,
                "tokens":{"total":total,"input":total,"output":0,"cached_input":0,"cache_creation":0,"reasoning":0}})
        };
        let write = |total, last| {
            fs::write(&inventory, json!({"hosts":[{"host":"sample-node","readable":true,"harness_sessions":{
                "complete":true,"records":[
                    row("local writer", harness::repository_tag("github.com", "former/repo"), "implement", total, last),
                    row("local reviewer", harness::repository_tag("github.com", repo), "review", 3, old+179),
                    row("unidentified", None, "implement", 100, old+179),
                    row("other repository", harness::repository_tag("github.com", "Fixture/Other"), "implement", 100, old+179),
                ]}}]}).to_string()).unwrap();
        };
        let tick = |db: &Connection, at| {
            let (inputs, readings) = Inputs::load_for_tick(&env, repo, at, false, &gh);
            session_store::store(db, repo, at, &inputs).unwrap();
            sources::store(db, repo, now, &readings).unwrap();
        };
        let page = || {
            read(
                home.path(),
                &env,
                repo,
                old..=now,
                std::convert::identity,
                |_| Dimensions::default(),
            )
        };
        write(12, old + 180);
        reply("Former/Repo");
        tick(&db, old + HOUR);
        let charts = page();
        assert_eq!(charts.tokens.series.len(), 1);
        assert_eq!(charts.tokens.series[0].values[0].value, 3.0);
        reply(repo);
        tick(&db, old + HOUR);
        assert!(page()
            .tokens
            .reason
            .unwrap()
            .contains("repository not known: 1"));
        write(18, old + 181);
        tick(&db, old + 2 * HOUR);
        tick(&db, old + 3 * HOUR);
        write(16, old + 190);
        tick(&db, old + 4 * HOUR);
        fs::remove_file(&inventory).unwrap();
        for state in ["missing", "invalid", "too large"] {
            match state {
                "invalid" => fs::write(&inventory, b"not valid JSON").unwrap(),
                "too large" => fs::File::create(&inventory)
                    .unwrap()
                    .set_len(9 * 1024 * 1024)
                    .unwrap(),
                _ => {}
            }
            tick(&db, now);
            let charts = page();
            for chart in [&charts.tokens, &charts.duration] {
                assert!(
                    chart
                        .reason
                        .as_deref()
                        .unwrap()
                        .contains("Harness sessions: unreadable"),
                    "{state}"
                );
            }
            let series = &charts.tokens.series;
            assert_eq!(series.len(), 2);
            assert_eq!(series[0].dimensions.label.as_deref(), Some("implement"));
            assert_eq!(series[0].values[0].at, old);
            assert_eq!(series[0].values[0].value, 18.0);
            assert_eq!(series[0].values[0].samples, 1);
            assert_eq!(series[1].dimensions.label.as_deref(), Some("review"));
            assert_eq!(series[1].values[0].value, 3.0);
        }
    }
}
