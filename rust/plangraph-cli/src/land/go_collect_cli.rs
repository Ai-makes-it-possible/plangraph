//! Live adapters for the GO evidence collector.
use super::go_collect::{collect, Local, Target};
use super::go_verify::{
    Approval, DeltaAcceptance, Evidence, KeeperSchema, Observed, Replay, WORKFLOW_PATH,
};
use super::{chain, git, go_statement, main_gh};
use crate::ci_watch::github::{self, Gh, Github};
use crate::decision_ledger::DecisionLog;
use crate::keeper_commit_map::Aliases;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

/// Read active project-scoped GO decisions with their literal heads, including historical matches.
pub(super) fn approvals(
    text: &str,
    observed: &Observed,
    aliases: &Aliases,
) -> Result<Vec<Approval>, String> {
    approvals_with_router_gos(text, observed, aliases, None)
}

/// Keeper migration proposals additionally need an authenticated router GO.
fn approvals_with_router_gos(
    text: &str,
    observed: &Observed,
    aliases: &Aliases,
    router_gos: Option<&BTreeSet<String>>,
) -> Result<Vec<Approval>, String> {
    let project = observed.repo.rsplit('/').next().unwrap_or(&observed.repo);
    let mut result = BTreeMap::new();
    let log = DecisionLog::parse(text)?;
    for row in log.active(&log.authorization_retired()) {
        let columns = row.split('|').map(str::trim).collect::<Vec<_>>();
        let ["", id, scope, decision, ..] = columns.as_slice() else {
            continue;
        };
        if !crate::router_batch::decision_id(id) || (*scope != project && *scope != observed.repo) {
            continue;
        }
        let Some(statement) = go_statement::statement(decision) else {
            continue;
        };
        let Some((pr, head)) = go_statement::binding(statement, &observed.repo) else {
            continue;
        };
        if pr != observed.pr || !aliases.same(&head, &observed.pr_head) {
            continue;
        }
        let migration = go_statement::migration_field(statement);
        if migration != Ok(None) && router_gos.is_some_and(|ids| !ids.contains(*id)) {
            continue;
        }
        let computed = super::go_publish::computed(statement, &observed.repo)?;
        if computed.is_some() && head != observed.pr_head {
            continue;
        }
        let approval = Approval {
            d_id: (*id).into(),
            repo: observed.repo.clone(),
            pr: observed.pr,
            head,
            migration: migration?,
            computed,
        };
        if result
            .insert(*id, approval.clone())
            .is_some_and(|previous| previous != approval)
        {
            return Err(format!("conflicting GO decision {id}"));
        }
    }
    Ok(result.into_values().collect())
}

/// Read the Keeper or the pinned data repository main according to site configuration.
fn decision_ledger(
    home: &Path,
    env: &BTreeMap<String, String>,
    data: &Path,
    observed: &Observed,
    read_document: impl FnOnce(&str) -> Result<(String, BTreeSet<String>, Aliases), String>,
) -> Result<Vec<Approval>, String> {
    use crate::decision_ledger::{self, Source};
    if decision_ledger::source(home, env)? == Source::Keeper {
        let project = observed.repo.rsplit('/').next().unwrap_or(&observed.repo);
        let (text, router_gos, aliases) = read_document(project)?;
        return approvals_with_router_gos(&text, observed, &aliases, Some(&router_gos));
    }
    let repo = origin(data)?;
    let mut data_gh = Gh { repo };
    let read_tip = |gh: &mut Gh| {
        let row = gh.value("git/ref/heads/main")?;
        row["object"]["sha"]
            .as_str()
            .filter(|sha| chain::full_sha(sha))
            .map(str::to_owned)
            .ok_or_else(|| "decision ledger main has no full SHA".to_owned())
    };
    decision_ledger_at(data, observed, || read_tip(&mut data_gh))
}

/// Read an exact decision source and refuse a ref change during collection.
fn decision_ledger_at(
    data: &Path,
    observed: &Observed,
    mut read_tip: impl FnMut() -> Result<String, String>,
) -> Result<Vec<Approval>, String> {
    let tip = read_tip()?;
    if git::out(data, &["cat-file", "-e", &format!("{tip}^{{commit}}")]).is_err() {
        pg_worker_core::host_command::output(
            Command::new("git").current_dir(data).args([
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--no-auto-maintenance",
                "--",
                "origin",
                &tip,
            ]),
            std::time::Duration::from_secs(60),
        )
        .map_err(|error| format!("fetch decision ledger commit {tip}: {error}"))?;
    }
    let bytes = git::bytes(
        data,
        &[
            "show",
            &format!("{tip}:{}", super::finish_row::DECISIONS_LOG),
        ],
    )?;
    if read_tip()? != tip {
        return Err("decision ledger ref drift while collecting GO evidence".into());
    }
    let project = observed.repo.rsplit('/').next().unwrap_or(&observed.repo);
    approvals(
        &String::from_utf8_lossy(&bytes),
        observed,
        &Aliases::configured(project)?,
    )
}

/// Resolve the forge repository name from a local checkout.
fn origin(repo: &Path) -> Result<String, String> {
    github::repository(&git::out(repo, &["remote", "get-url", "origin"])?)
}

/// Publish evidence assembled from verified replay and an optional verified delta seat.
pub(super) fn run(
    home: &Path,
    repo: &Path,
    flags: &BTreeMap<String, String>,
    replay: Replay,
    review_run: Option<String>,
    python: &dyn Fn() -> Command,
) -> Result<String, String> {
    let output = flags.get("evidence-out").ok_or("missing --evidence-out")?;
    let evidence = collect_live(home, repo, flags, replay, review_run, python)?;
    let bytes = serde_json::to_vec_pretty(&evidence).map_err(|e| e.to_string())?;
    pg_worker_core::run::record_io::atomic_write_private(Path::new(output), &bytes)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "GO-EVIDENCE #{} head {} run {} attempt {} jobs {}",
        evidence.pr,
        evidence.head,
        evidence.ci.run_id,
        evidence.ci.attempt,
        evidence.ci.jobs.len()
    ))
}

/// Return evidence directly to the publisher so a file cannot substitute for live reads.
pub(super) fn collect_live(
    home: &Path,
    repo: &Path,
    flags: &BTreeMap<String, String>,
    replay: Replay,
    review_run: Option<String>,
    python: &dyn Fn() -> Command,
) -> Result<Evidence, String> {
    let env = crate::env::configured_process()?;
    let need = |key| flags.get(key).ok_or_else(|| format!("missing --{key}"));
    let id = |key| {
        need(key)?
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("invalid --{key}"))
    };
    let (slug, ledger) = main_gh::repo_and_ledger(home, Some(&origin(repo)?), "main")?;
    let data = Path::new(need("data-repo")?);
    let target = Target {
        repo: &slug,
        pr: id("pr")?,
        run: id("ci-run")?,
        attempt: u32::try_from(id("attempt")?).map_err(|_| "invalid --attempt")?,
        publisher: main_gh::ci_publisher(),
    };
    let mut forge = Gh { repo: slug.clone() };
    collect(&mut forge, target, |observed| {
        let head = &replay.train_sha;
        if head != &observed.pr_head {
            return Err("PR head differs from the replayed train".into());
        }
        let base = replay.main_in.as_deref().unwrap_or(&replay.base);
        let main = main_gh::answer_for(
            slug.clone(),
            "main",
            ledger,
            &main_gh::matrix_from_toml(main_gh::MATRIX)?,
        );
        let tree = git::out(repo, &["rev-parse", &format!("{head}^{{tree}}")])?;
        let workflow = git::bytes(repo, &["show", &format!("{head}:{WORKFLOW_PATH}")])?;
        let paths = git::bytes(
            repo,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                base,
                head,
                "--",
            ],
        )?;
        let changed_paths = String::from_utf8(paths)
            .map_err(|_| "train has a non-UTF-8 path")?
            .split_terminator('\0')
            .map(str::to_owned)
            .collect();
        let keeper_schema = KeeperSchema::between(repo, base, head, python)?;
        let delta = review_run.map(|run_id| DeltaAcceptance {
            run_id,
            head: head.clone(),
            manifest: replay.manifest.clone(),
            accepted: true,
        });
        Ok(Local {
            tree,
            workflow_sha256: format!("{:x}", Sha256::digest(workflow)),
            approvals: decision_ledger(home, &env, data, observed, |project| {
                let (text, router_gos) = crate::decision_ledger::read_go_document(home, &env)?;
                Ok((text, router_gos, Aliases::configured(project)?))
            })?,
            delta,
            changed_paths,
            main,
            keeper_schema,
            replay,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::land::{build_tests::g, finish_row::DECISIONS_LOG};

    /// Collection omits both retired approvals before the landing and publication gates run.
    #[test]
    fn keeper_go_collection_refuses_withdrawn_computed_and_migration_approvals() {
        use crate::land::go_verify::{verify_candidate, verify_computed};
        use crate::land::go_verify_tests::{green, pins};

        let mut e = green();
        e.manifest = "a".repeat(64);
        e.replay.manifest = e.manifest.clone();
        e.delta.as_mut().unwrap().manifest = e.manifest.clone();
        let computed = format!(
            "| D-8002 | name | GO #{} GO-HEAD {} GO-REPOSITORY {} GO-BASE {} GO-TREE {} GO-MANIFEST {} CI-RUN {} CI-ATTEMPT {} GO-KEYS [name:ITEM] |\n",
            e.pr, e.head, e.repo, e.base, e.tree, e.manifest, e.ci.run_id, e.ci.attempt
        );
        let migration = format!(
            "| D-8000 | name | GO #{} GO-HEAD {}; MIGRATION {}; GO-KEYS [name:ITEM] |\n",
            e.pr,
            e.head,
            e.keeper_schema.head + 1
        );
        let active = computed + &migration;
        let withdrawn = format!("{active}| D-8003 | name | Withdraws D-8000 and D-8002. |\n");
        e.approvals = approvals(&active, &e.observed, &Aliases::default()).unwrap();
        assert!(verify_computed(&e, &pins()).is_empty());
        e.keeper_schema.head += 1;
        assert!(verify_candidate(&e, &pins()).is_empty());

        e.approvals = approvals(&withdrawn, &e.observed, &Aliases::default()).unwrap();
        let refusals = verify_computed(&e, &pins());
        assert!(refusals.iter().any(|r| r.code == "approval_missing"));
        assert!(verify_candidate(&e, &pins())
            .iter()
            .any(|r| r.code == "migration_missing"));
    }

    /// Keeper collects ordinary GOs and authenticates migration GOs without a data checkout.
    #[test]
    fn keeper_go_collection_uses_the_configured_document() {
        let root = tempfile::tempdir().unwrap();
        let site = root.path().join("site.toml");
        std::fs::write(&site, "[keeper]\ndecision_source = \"keeper\"\n").unwrap();
        let env = BTreeMap::from([("PLANGRAPH_SITE_CONFIG".into(), site.display().to_string())]);
        let evidence = crate::land::go_verify_tests::green();
        let observed = &evidence.observed;
        let project = observed.repo.rsplit('/').next().unwrap();
        let go = format!("GO #{} GO-HEAD {}", observed.pr, observed.pr_head);
        let approved = decision_ledger(
            root.path(),
            &env,
            &root.path().join("absent"),
            observed,
            |scope| {
                assert_eq!(scope, project);
                Ok((
                    format!(
                        "| D-42 | {project} | {go} |\n\
                             | D-43 | {project} | {go}; MIGRATION 31 | operator |\n\
                             | D-44 | {project} | {go}; MIGRATION 31 | fixture |"
                    ),
                    BTreeSet::from(["D-44".into()]),
                    Aliases::default(),
                ))
            },
        )
        .unwrap();
        assert_eq!(approved.len(), 2);
        assert_eq!(approved[0].d_id, "D-42");
        assert_eq!(approved[0].migration, None);
        assert_eq!(approved[1].d_id, "D-44");
        assert_eq!(approved[1].migration, Some(31));
    }

    /// Collection can read an approved decision committed after the local data checkout was cloned.
    #[test]
    fn review_followup_decision_collection_fetches_missing_main_object() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("origin");
        let data = root.path().join("data");
        std::fs::create_dir(&source).unwrap();
        g(&source, &["init", "-qb", "main"]);
        g(&source, &["commit", "--allow-empty", "-qm", "base"]);
        g(root.path(), &["clone", "--no-local", "origin", "data"]);
        let head = "a".repeat(40);
        let path = source.join(DECISIONS_LOG);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("| D-100 | repo | GO #9 GO-HEAD {head} |\n")).unwrap();
        g(&source, &["add", DECISIONS_LOG]);
        g(&source, &["commit", "-qm", "record approval"]);
        let tip = g(&source, &["rev-parse", "HEAD"]);
        assert!(git::out(&data, &["cat-file", "-t", &tip]).is_err());
        let observed = Observed {
            repo: "example/repo".into(),
            pr: 9,
            pr_head: head,
            pr_base: "main".into(),
            main_tip: "b".repeat(40),
        };
        let approvals = decision_ledger_at(&data, &observed, || Ok(tip.clone())).unwrap();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].d_id, "D-100");

        std::fs::write(&path, "\n\n~~~\n").unwrap();
        g(&source, &["commit", "-qam", "broken decision source"]);
        let tip = g(&source, &["rev-parse", "HEAD"]);
        assert_eq!(
            decision_ledger_at(&data, &observed, || Ok(tip.clone())).unwrap_err(),
            "unclosed code fence in decision log at line 3"
        );
    }
}
