//! Match install answers in the controller's run copy to authenticated release receipts.
use super::*;
use crate::{close_proof::LiveEvidence, host_sync::release};
use chrono::Utc;

impl Catalog {
    /// Check receipt coverage, and bind watch evidence when the newest landing is known.
    pub(super) fn live(
        &self,
        p: &mut Prepared,
        key: &str,
        landing: (&str, &str, u64, Option<u64>),
        source: &Source<'_>,
    ) -> Result<(), String> {
        let (repository, merge, merged_at, watch) = landing;
        let local = self.local.as_deref();
        let now = u64::try_from(Utc::now().timestamp_millis()).unwrap_or_default();
        for host in &p.proofs.required_installs {
            let Some(Some(receipt)) = self.receipts.get(host) else {
                continue;
            };
            let Some(revision) = receipt["revision"].as_str().filter(|sha| {
                object_id(sha)
                    && if p.merge_commits.is_empty() {
                        source.contains(merge, sha)
                    } else {
                        p.merge_commits
                            .iter()
                            .all(|merge| source.contains(merge, sha))
                    }
            }) else {
                continue;
            };
            if let Some(units) = receipt["installed_not_live"]
                .as_object()
                .filter(|units| !units.is_empty())
            {
                p.inactive_installs.push(format!(
                    "installed, not live on {host}: {}",
                    units.keys().cloned().collect::<Vec<_>>().join(", ")
                ));
                continue;
            }
            let activation = if local == Some(host) {
                let Some(identity) = release::acceptance_receipt(repository, host, receipt) else {
                    continue;
                };
                let activation = (identity.id.clone(), identity.activated_at_ms);
                p.receipt = Some(identity);
                Some(activation)
            } else {
                remote_activation(repository, host, receipt)
            };
            p.proofs.current_installs.insert(host.clone());
            let plan = p.plan.as_ref().ok().and_then(Option::as_ref);
            let digest = plan.map(Acceptance::digest);
            let live = plan.map_or_else(Vec::new, |plan| plan.live_on(key, host));
            let Some(watch) = watch.filter(|_| !live.is_empty()) else {
                continue;
            };
            if live.iter().any(|(_, check)| {
                let program = &check.command[0];
                let binaries = &receipt["binaries"];
                binaries.get(program).is_none() && binaries.get(format!("{program}.exe")).is_none()
            }) {
                p.details.push(format!(
                    "acceptance program missing from release receipt on {host}"
                ));
                continue;
            }
            let Some((activation, activated_at_ms)) = activation else {
                p.details
                    .push(format!("authenticated activation on {host}"));
                continue;
            };
            if let Some((install, _)) = p
                .install
                .as_ref()
                .filter(|(_, source)| source.as_deref().or(local) == Some(host.as_str()))
            {
                if !same_batch(
                    &p.landing.as_ref().ok_or("landing is missing")?.common,
                    &install.common,
                ) {
                    return Err("install journal belongs to another landing".into());
                }
                if let Some(entry) = install.detail.entries.iter().find(|entry| {
                    entry.item_key() == Some(key)
                        && entry.computer == *host
                        && entry.activation == activation
                        && entry.revision == revision
                        && entry.merge_commit() == Some(merge)
                        && entry.activated_at_ms() == Some(activated_at_ms)
                        && Some(entry.acceptance_digest.as_str()) == digest
                }) {
                    if let Some(start) = entry
                        .watch_start_ms()
                        .filter(|_| entry.watch_end_ms().is_none())
                    {
                        if let Some(until) = DateTime::from_timestamp_millis(
                            start.saturating_add(watch * 1000) as i64,
                        ) {
                            p.details
                                .push(format!("watch on {host} until {}", until.to_rfc3339()));
                        }
                    } else if entry.watch_end_ms().is_none() {
                        p.details.push(format!("initial checks on {host}"));
                    }
                    p.proofs.live.push(LiveEvidence {
                        receipt_computer: host.clone(),
                        receipt_activation: activation,
                        receipt_revision: revision.into(),
                        merge_commit: merge.into(),
                        merged_at_ms: merged_at,
                        observed_at_ms: now,
                        watch_secs: watch,
                        incident_during_watch: false,
                        install: entry.clone(),
                    });
                } else {
                    p.details
                        .push(format!("current activation checks on {host}"));
                }
            } else {
                p.details.push(format!("initial checks on {host}"));
            }
        }
        Ok(())
    }
}

/// Use publication and install times from the authenticated host's report.
fn remote_activation(repository: &str, computer: &str, receipt: &Value) -> Option<(String, u64)> {
    let activation = &receipt["activation"];
    if activation["computer"] != computer
        || !activation["repository"]
            .as_str()?
            .eq_ignore_ascii_case(repository)
    {
        return None;
    }
    let published = activation["published_at_ms"]
        .as_u64()
        .filter(|time| *time != 0)?;
    let installed = receipt["installed_at_ms"]
        .as_u64()
        .filter(|time| *time != 0)?;
    Some((
        release::activation_id(published, installed),
        published.max(installed),
    ))
}

#[test]
/// Install coverage comes from the authenticated fleet receipt even for a remote computer.
fn close_proof_regression_remote_install_receipt() {
    use pg_worker_core::run::chain_record::{
        Activation, Common, GoalAnswer, Item as ChainItem, Landing as Merge,
    };
    use serde_json::json;

    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = Source {
        repo,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    let revision = source.git(&["rev-parse", "HEAD"]).unwrap();
    let revision = revision.trim();
    let state = tempfile::tempdir().unwrap();
    let mut catalog = Catalog::read(state.path().into(), None, false);
    catalog.local = Some("node-a".into());
    catalog.receipts.insert("node-b".into(), Some(json!({
        "revision": revision, "installed_at_ms": 1, "binaries": {"plangraph.exe": "a".repeat(64)},
    })));
    let mut prepared = catalog.prepare(
        json!({"key": "fixture:CASE", "kind": "question", "evidence_kinds": ["decision"]}),
        None,
        Ok(None),
        BTreeSet::new(),
        true,
    );
    prepared.proofs.required_installs.insert("node-b".into());
    catalog
        .live(
            &mut prepared,
            "fixture:CASE",
            ("fixture/repo", revision, 0, Some(7200)),
            &source,
        )
        .unwrap();
    assert!(prepared.proofs.current_installs.contains("node-b"));
    let receipt = catalog
        .receipts
        .get_mut("node-b")
        .unwrap()
        .as_mut()
        .unwrap();
    receipt["installed_not_live"] = json!({"plangraph-keeper.service": "runs a deleted plangraph"});
    let mut stale = catalog.prepare(prepared.row.clone(), None, Ok(None), BTreeSet::new(), true);
    stale.proofs.required_installs.insert("node-b".into());
    catalog
        .live(
            &mut stale,
            "fixture:CASE",
            ("fixture/repo", revision, 0, Some(7200)),
            &source,
        )
        .unwrap();
    let decision = Item {
        key: "fixture:CASE",
        kind: "question",
        done: "",
        evidence_kinds: &["decision".into()],
    };
    assert!(!stale.proofs.current_installs.contains("node-b"));
    assert!(matches!(
        stale.disposition(&decision, true, Some(Utc::now() + chrono::Duration::days(1)), Utc::now()),
        crate::close_proof::Disposition::Refuse(reason) if reason.to_string().contains("installed, not live")
    ));
    catalog
        .receipts
        .get_mut("node-b")
        .unwrap()
        .as_mut()
        .unwrap()["installed_not_live"] = json!({});

    let plan = Acceptance::parse("CASE", br#"
key = "fixture:CASE"
[[checks]]
point = "Reports health"
live = { command = ["plangraph", "health"], expected = "ok", timeout_secs = 1, computers = ["node-b"] }
"#).unwrap();
    let time = "2026-12-26T16:00:00Z";
    let common = Common {
        schema: 1,
        attempt: 1,
        batch_id: "batch".into(),
        writer_run_id: "run-writer".into(),
        repository: "fixture/repo".into(),
        items: vec![ChainItem {
            key: "fixture:CASE".into(),
            revision: revision.into(),
        }],
        time: time.parse().unwrap(),
        state: "merged".into(),
        reason: None,
    };
    let mut entry = Activation::watched(
        "fixture:CASE".into(),
        revision.into(),
        "node-b".into(),
        release::activation_id(2, 1),
        revision.into(),
        2,
        plan.digest().into(),
    );
    entry.observe(
        "Reports health",
        GoalAnswer::Passed,
        3,
        &["Reports health"],
        7200,
    );
    entry.observe(
        "Reports health",
        GoalAnswer::Passed,
        7_200_003,
        &["Reports health"],
        7200,
    );
    std::fs::create_dir_all(state.path().join("runs/run-writer")).unwrap();
    let install = Receipt {
        common: Common {
            state: "installed".into(),
            ..common.clone()
        },
        detail: Install {
            entries: vec![entry],
        },
    };
    chain_record::import(
        state.path(),
        "run-writer",
        "node-b",
        <Install as chain_record::Step>::FILE,
        &serde_json::to_value(&install).unwrap(),
        false,
    )
    .unwrap();
    prepared.install = chain_record::read_with_source(state.path(), "run-writer").unwrap();
    prepared.plan = Ok(Some(plan));
    prepared.landing = Some(Receipt {
        common,
        detail: LandingQueue {
            landing: Merge {
                number: 1,
                reviewed_head: revision.into(),
                merge_run_id: Some(1.to_string()),
                merge_commit: Some(revision.into()),
                merge_time: Some(time.parse().unwrap()),
                since: time.parse().unwrap(),
            },
        },
    });
    let landing = ("fixture/repo", revision, 0, Some(7200));
    let receipt = catalog
        .receipts
        .get_mut("node-b")
        .unwrap()
        .as_mut()
        .unwrap();
    receipt["activation"] =
        json!({"repository":"fixture/repo","computer":"node-b","published_at_ms":4});
    catalog
        .live(&mut prepared, "fixture:CASE", landing, &source)
        .unwrap();
    assert!(prepared.proofs.live.is_empty());
    catalog
        .receipts
        .get_mut("node-b")
        .unwrap()
        .as_mut()
        .unwrap()["activation"]["published_at_ms"] = json!(2);
    prepared.install.as_mut().unwrap().1 = Some("another-host".into());
    catalog
        .live(&mut prepared, "fixture:CASE", landing, &source)
        .unwrap();
    assert!(prepared.proofs.live.is_empty());
    prepared.install.as_mut().unwrap().1 = Some("node-b".into());
    catalog
        .live(&mut prepared, "fixture:CASE", landing, &source)
        .unwrap();
    assert_eq!(prepared.proofs.live.len(), 1);
    prepared.proofs.merged = true;
    prepared.proofs.ci_run = Some(1);
    let item = Item {
        key: "fixture:CASE",
        kind: "lane",
        done: "Live: Reports health.",
        evidence_kinds: &[],
    };
    assert_eq!(
        prepared
            .proofs
            .decide(&item, prepared.plan.as_ref().unwrap().as_ref()),
        Ok(())
    );
}
