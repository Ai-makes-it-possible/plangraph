//! `plangraph review --item A --item B`: every route and spawn card of a landed part names all
//! of its items and the head the freshness check resolved, so merge close finds one seat for
//! each landed key.
#![cfg(unix)]

mod review_support;
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::{
    review_split::{chain_seat_legs, REQUIRED_LEGS, REQUIRED_SEATS},
    writer_families::keeper_families,
};
use plangraph_cli::review::parse_args;
use review_support::*;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn three_file_part(work: &Path) -> String {
    git(work, &["checkout", "-b", "feat"]);
    for (dir, name, fill) in [
        ("alpha", "a.rs", "a"),
        ("beta", "b.rs", "b"),
        ("gamma", "c.rs", "c"),
    ] {
        fs::create_dir_all(work.join(dir)).unwrap();
        fs::write(
            work.join(dir).join(name),
            format!("// {}\n", fill.repeat(260)),
        )
        .unwrap();
    }
    git(work, &["add", "."]);
    git(work, &["commit", "-m", "part\n\nWriter: gemini run-1"]);
    git(work, &["rev-parse", "HEAD"])
}

/// Run the review CLI with the canned spawner or a command override.
fn review(
    tmp: &Path,
    work: &Path,
    base: &str,
    mode: &str,
    items: &[String],
    run: usize,
    options: (&[&str], Option<&Path>),
) -> (std::process::Output, Vec<Value>) {
    let state = tmp.join(format!("state-{run}"));
    let log = tmp.join(format!("spawner-{run}.jsonl"));
    let approval = tmp.join(format!("approval-{run}.txt"));
    let mock = options
        .1
        .map(Path::to_path_buf)
        .unwrap_or_else(|| write_mock_spawner(tmp, &state, &log, mode));
    let mut cmd = Command::new(plangraph_bin());
    // The head is a branch name: the card must carry the SHA it resolves to.
    cmd.args([
        "review",
        "--repo",
        work.to_str().unwrap(),
        "--base",
        base,
        "--head",
        "feat",
    ]);
    for key in items {
        cmd.args(["--item", key]);
    }
    let out = cmd
        .args(options.0)
        .args(["--state", state.to_str().unwrap(), "--no-fetch"])
        .args(["--approval", approval.to_str().unwrap()])
        .env("PLANGRAPH_SPAWNER_CMD", &mock)
        .env("PYTHONPATH", repo_root().join("src"))
        .env("XDG_STATE_HOME", tmp.join("site-state"))
        .output()
        .unwrap();
    let rows = fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (out, rows)
}

fn keys(list: &[&str]) -> Vec<String> {
    list.iter().map(|k| k.to_string()).collect()
}

/// Create one small item that takes the ordinary review path.
fn small_item(work: &Path, writer: &str) -> String {
    git(work, &["checkout", "-b", "feat"]);
    fs::write(work.join("item.rs"), "// item\n").unwrap();
    git(work, &["add", "item.rs"]);
    git(
        work,
        &["commit", "-m", &format!("item\n\nWriter: {writer} fixture")],
    );
    git(work, &["rev-parse", "HEAD"])
}

#[test]
fn paired_item_review_without_muse() {
    let (tmp, work, _, base) = init_repo_with_origin();
    let head = small_item(&work, "gemini");
    for (run, exclusions, code) in [(1, &[][..], 0), (2, &["--exclude-family", "SUBQ"][..], 2)] {
        let (out, rows) = review(
            tmp.path(),
            &work,
            &base,
            "seats_envelope",
            &keys(&["demo:A"]),
            run,
            (exclusions, None),
        );
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(rows
            .iter()
            .any(|row| row["verb"] == "spawn" && row["seats_requested"] == true));
        let approval = tmp.path().join(format!("approval-{run}.txt"));
        if code == 0 {
            let receipt = fs::read_to_string(approval).unwrap();
            for value in [&*head, "family=xiaomi", "family=subq"] {
                assert!(receipt.contains(value), "{receipt}");
            }
        } else {
            assert!(String::from_utf8_lossy(&out.stderr).contains("MISSING second family"));
            assert!(!approval.exists());
        }
    }
}

#[test]
fn paired_item_review_refuses_without_a_pair() {
    let (tmp, work, _, base) = init_repo_with_origin();
    small_item(&work, "gemini");
    for run in [1, 2] {
        let (out, rows) = review(
            tmp.path(),
            &work,
            &base,
            "null_leg",
            &keys(&["demo:A"]),
            run,
            (&[], None),
        );
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("no eligible review legs"));
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["verb"], "route");
        assert!(!tmp.path().join(format!("approval-{run}.txt")).exists());
    }
}

#[test]
fn paired_item_review_refuses_family_reuse() {
    let (tmp, work, _, base) = init_repo_with_origin();
    let head = small_item(&work, "subq");
    let item = keys(&["demo:A"]);
    let (out, _) = review(
        tmp.path(),
        &work,
        &base,
        "seats_envelope",
        &item,
        1,
        (&[], None),
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("MISSING second family"));
    assert!(!tmp.path().join("approval-1.txt").exists());

    let source = tmp.path().join("spawner.rs");
    let spawner = tmp.path().join("spawner");
    fs::write(&source, r#"fn main() {
    let args: Vec<_> = std::env::args().collect();
    let file = match args[3].as_str() {
        "route" => "route.json",
        "spawn" if args.iter().any(|arg| arg == "--seats") => "seats.json",
        _ => panic!("{args:?}"),
    };
    print!("{}", std::fs::read_to_string(std::env::current_exe().unwrap().with_file_name(file)).unwrap());
}"#).unwrap();
    let built = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg(&source)
        .arg("-o")
        .arg(&spawner)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    let leg =
        |family| json!({"id":family, "family":family, "harness":"opencode", "tool_mode":"tools"});
    fs::write(
        tmp.path().join("route.json"),
        json!({"first_leg":leg("gpt"), "legs":[leg("gpt"), leg("xiaomi")]}).to_string(),
    )
    .unwrap();
    let pass = |run, family| {
        json!({"run_id":run, "status":"completed", "exit_code":0, "chosen_leg":leg(family),
        "stdout_tail":format!("HEAD: {head}\nFILES READ: item.rs\nTEST-GAMING: no\nVERDICT: PASS\n")})
    };
    for (run, second, code) in [(2, "openai", 2), (3, "xiaomi", 0)] {
        let envelope =
            json!({"seat_group":"pair", "seats":[pass("run-one", "gpt"), pass("run-two", second)]});
        fs::write(tmp.path().join("seats.json"), envelope.to_string()).unwrap();
        let (out, _) = review(
            tmp.path(),
            &work,
            &base,
            "",
            &item,
            run,
            (&[], Some(&spawner)),
        );
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code == 2 {
            assert!(String::from_utf8_lossy(&out.stderr).contains("MISSING second family"));
        }
        assert_eq!(
            tmp.path().join(format!("approval-{run}.txt")).exists(),
            code == 0
        );
    }
}

/// Seat the GO chain for Claude, Gemini and GPT writers, and exercise degraded routes.
#[test]
fn item_review_plans_seat_the_required_go_chain() {
    let head = "a".repeat(40);
    let args = parse_args(&[
        "--head".into(),
        head.clone(),
        "--item".into(),
        "demo:A".into(),
    ])
    .unwrap()
    .unwrap();
    let planner = test_python::command()
        .current_dir(repo_root())
        .env("PLANGRAPH_BIN", plangraph_bin())
        .env_remove("PLANGRAPH_ROUTE_POLICY")
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env("META_API_KEY", "fixture-key")
        .args([
            "-c",
            r#"
from itertools import combinations
import json
import sys

from plangraph.planner.legs import DEFAULT_LEGS, REVIEW_REQUIRED, REVIEW_SEAT_SUBSTITUTES
from plangraph.planner.routing import plan_spawn

models = {leg.id: leg.model for leg in DEFAULT_LEGS}
slots = [(leg, *REVIEW_SEAT_SUBSTITUTES[leg]) for leg in REVIEW_REQUIRED]
routes = [(), *((leg,) for slot in slots for leg in slot), *slots, (*slots[0], *slots[1])]
families = ('anthropic', 'openai', 'google')
card = {'estimate_tokens': 1000, 'required_review_pair': sys.argv[1] == 'true'}
results = []
for size in (1, 2):
    for writers in combinations(families, size):
        for unavailable in routes:
            down = {models[leg] for leg in unavailable}
            plan = plan_spawn(card, role='review', writer_families=writers, catalog_rows=(),
                              leg_reader=lambda model, **scope: {
                                  'state': 'limited' if model in down else 'available',
                                  'evidence': None,
                              })
            results.append({'writers': writers, 'unavailable': unavailable,
                            'plan': plan.to_dict()})
print(json.dumps(results))
"#,
        ])
        .arg(args.seats.to_string())
        .output()
        .unwrap();
    assert!(
        planner.status.success(),
        "{}",
        String::from_utf8_lossy(&planner.stderr)
    );
    let cases: Vec<Value> = serde_json::from_slice(&planner.stdout).unwrap();
    assert_eq!(cases.len(), 48);
    let names: Vec<String> = cases
        .iter()
        .flat_map(|case| case["plan"]["legs"].as_array().unwrap())
        .map(|leg| leg["family"].as_str().unwrap().to_owned())
        .collect();
    let families = keeper_families(&names, &test_python::command).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for name in ["review-0.txt", "review-1.txt"] {
        fs::write(
            temp.path().join(name),
            format!("HEAD: {head}\nFILES READ: src/lib.rs\nVERDICT: ACCEPT\n"),
        )
        .unwrap();
    }
    let mut accepted_writers = std::collections::BTreeSet::new();
    let mut degraded = [false; 2];
    for case in cases {
        let plan = &case["plan"];
        let writers = case["writers"].as_array().unwrap();
        let mut seen = std::collections::BTreeSet::new();
        let legs = plan["legs"].as_array().unwrap();
        let chain = chain_seat_legs(plan);
        let mut picks: Vec<_> = chain
            .iter()
            .chain(legs)
            .filter(|leg| {
                let family = &families[leg["family"].as_str().unwrap()];
                !writers.contains(&json!(family)) && seen.insert(family)
            })
            .take(REQUIRED_SEATS)
            .map(|leg| leg["id"].as_str().unwrap())
            .collect();
        if picks.len() < REQUIRED_SEATS {
            picks.clear();
            assert_eq!(
                plan["error"], "two distinct review families unavailable",
                "{case}"
            );
        } else {
            assert!(plan["error"].is_null(), "{case}");
        }
        let chosen = plan["review_seats"].as_array().unwrap();
        assert_eq!(
            chosen
                .iter()
                .map(|leg| leg["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            picks,
            "{case}"
        );
        let mut covered: Vec<_> = writers
            .iter()
            .map(|writer| writer.as_str().unwrap())
            .collect();
        covered.sort_unstable();
        let coverage: Vec<_> = picks
            .iter()
            .map(|leg| json!({"leg": leg, "covers": covered}))
            .collect();
        assert_eq!(
            plan["seat_coverage"]
                .as_array()
                .map_or(&[][..], Vec::as_slice),
            coverage,
            "{case}"
        );
        if picks.is_empty() {
            continue;
        }
        let seats: Vec<_> = chosen
            .iter()
            .enumerate()
            .map(|(index, leg)| {
                json!({
                    "leg": leg["id"],
                    "review_file": format!("review-{index}.txt"),
                    "reviewer_family": leg["family"],
                })
            })
            .collect();
        for writer in writers {
            let writer = writer.as_str().unwrap();
            let input = json!({
                "decision": "D-7192", "project": "demo", "pr": 1, "head": head, "parts": [{
                    "name": writer, "head": head, "ci": "green",
                    "writer_family": writer, "seats": seats
                }]
            });
            fs::write(temp.path().join("go.json"), input.to_string()).unwrap();
            let go = Command::new(plangraph_bin())
                .current_dir(temp.path())
                .env("PYTHONPATH", repo_root().join("src"))
                .args(["router", "go-row", "go.json"])
                .output()
                .unwrap();
            if picks
                .iter()
                .all(|id| REQUIRED_LEGS.iter().any(|leg| leg.id == *id))
            {
                assert!(go.status.success(), "{case}: {go:?}");
                let row = String::from_utf8(go.stdout).unwrap();
                for leg in &picks {
                    assert!(row.contains(&format!(" leg {leg} reviewer ")), "{row}");
                }
                if writers.len() == 1 && case["unavailable"] == json!([]) {
                    accepted_writers.insert(writer.to_owned());
                }
                degraded[0] |= picks
                    == ["opencode-go-subq-savant", "opencode-go-deepseek-v4-flash"]
                    && case["unavailable"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|leg| leg == "opencode-go-muse-ember");
            } else {
                assert!(!go.status.success(), "{case}: {go:?}");
                let diagnostic = String::from_utf8(go.stderr).unwrap();
                assert!(
                    diagnostic.contains(&format!(
                        "part {writer}: required review seat missing from the chain"
                    )),
                    "{case}: {diagnostic}"
                );
                degraded[1] |= case["unavailable"].as_array().unwrap().len() == 4;
            }
        }
    }
    assert_eq!(
        accepted_writers.into_iter().collect::<Vec<_>>(),
        ["anthropic", "google", "openai"]
    );
    assert_eq!(degraded, [true, true]);
}

#[test]
fn review_part_passes_every_key_and_the_resolved_head() {
    let (tmp, work, _bare, base) = init_repo_with_origin();
    let head = three_file_part(&work);
    let mut run = 0;

    for mode in ["fenced_pass", "split_pass"] {
        run += 1;
        let items = keys(&["demo:A", "demo:B", "demo:A"]);
        let (out, rows) = review(tmp.path(), &work, &base, mode, &items, run, (&[], None));
        assert_eq!(out.status.code(), Some(0), "{mode}: {out:?}");
        let spawns = rows.iter().filter(|row| row["verb"] == "spawn").count();
        assert!(
            rows.iter().any(|row| row["verb"] == "route"),
            "{mode}: {rows:?}"
        );
        assert!(
            spawns >= if mode == "split_pass" { 2 } else { 1 },
            "{mode}: {rows:?}"
        );
        for row in &rows {
            assert_eq!(row["item"], "demo:A", "{mode}: {row}");
            assert_eq!(
                row["item_keys"],
                json!(["demo:A", "demo:B"]),
                "{mode}: {row}"
            );
            assert_eq!(row["diff_ref"]["head"], head, "{mode}: {row}");
            assert_eq!(row["required_review_pair"], true, "{mode}: {row}");
        }
    }

    // One key and no key keep the legacy card: no roster field.
    for items in [keys(&["demo:A"]), keys(&[])] {
        run += 1;
        let (out, rows) = review(
            tmp.path(),
            &work,
            &base,
            "fenced_pass",
            &items,
            run,
            (&[], None),
        );
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(!rows.is_empty());
        for row in &rows {
            let primary = items.first().map_or(Value::Null, |k| json!(k));
            assert_eq!(row["item"], primary, "{row}");
            assert_eq!(row["item_keys"], Value::Null, "{row}");
            assert_eq!(row["diff_ref"]["head"], head, "{row}");
            if row["verb"] == "spawn" {
                assert_eq!(row["seats_requested"], !items.is_empty(), "{row}");
            }
        }
    }

    // A malformed or oversized list is refused before any route or spawn.
    let oversized: Vec<String> = (0..51).map(|i| format!("demo:K{i}")).collect();
    for (items, reason) in [
        (keys(&["demo:A", "not a key"]), "invalid --item key"),
        (oversized, "exceed the maximum of 50"),
    ] {
        run += 1;
        let (out, rows) = review(
            tmp.path(),
            &work,
            &base,
            "fenced_pass",
            &items,
            run,
            (&[], None),
        );
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
        assert!(rows.is_empty(), "{rows:?}");
    }
}

/// The reviewer's question carries the done-point proof files that the range changes.
#[test]
fn review_question_shows_the_done_point_proofs_of_the_range() {
    let (tmp, work, _bare, base) = init_repo_with_origin();
    small_item(&work, "gemini");
    fs::create_dir(work.join("done.d")).unwrap();
    let proofs = "item = \"demo:A\"\n[[point]]\ntext = \"the refusal names the point\"\n";
    fs::write(work.join("done.d/A.toml"), proofs).unwrap();
    git(&work, &["add", "done.d"]);
    git(&work, &["commit", "-m", "proofs\n\nWriter: gemini fixture"]);
    let state = tmp.path().join("state-1");
    let log = tmp.path().join("spawner-1.jsonl");
    let mock = write_mock_spawner(tmp.path(), &state, &log, "fenced_pass");
    let seen = tmp.path().join("prompts");
    let wrapper = tmp.path().join("keep-prompt.sh");
    let script = format!(
        "#!/bin/sh\nprevious=\nfor a in \"$@\"; do\n  [ \"$previous\" = --prompt-file ] && cat \"${{a#@}}\" >> '{}'\n  previous=$a\ndone\nexec '{}' \"$@\"\n",
        seen.display(),
        mock.display()
    );
    pg_worker_core::executable_test_support::write_executable(&wrapper, script);
    let (out, _) = review(
        tmp.path(),
        &work,
        &base,
        "fenced_pass",
        &keys(&["demo:A"]),
        1,
        (&[], Some(&wrapper)),
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let prompt = fs::read_to_string(&seen).unwrap();
    for part in [
        "Done-point proofs",
        "done.d/A.toml",
        "the refusal names the point",
    ] {
        assert!(prompt.contains(part), "missing {part:?} in {prompt}");
    }
}

/// A claim that the done-point gate refuses reaches no seat, so no approval can come out of it.
#[test]
fn a_refused_done_point_claim_reaches_no_seat() {
    let (tmp, work, _, _) = init_repo_with_origin();
    // The gate is on when the base holds the proof folder's README.
    fs::create_dir_all(work.join("done.d")).unwrap();
    fs::write(work.join("done.d/README.md"), "proofs\n").unwrap();
    git(&work, &["add", "done.d/README.md"]);
    git(&work, &["commit", "-qm", "adopt"]);
    let base = git(&work, &["rev-parse", "HEAD"]);
    fs::write(work.join("work.txt"), "").unwrap();
    git(&work, &["add", "work.txt"]);
    let committed = Command::new("git")
        .current_dir(&work)
        .env("GIT_COMMITTER_DATE", "2027-01-01T00:00:00Z")
        .args(["commit", "-qm"])
        .arg("claim\n\nWriter: gpt run-1\nPlan-Item: demo:ITEM")
        .status()
        .unwrap();
    assert!(committed.success());
    let head = git(&work, &["rev-parse", "HEAD"]);
    let snapshot = tmp.path().join("snapshot.json");
    fs::write(
        &snapshot,
        r#"{"items":[{"key":"demo:ITEM","state":"open","done_criteria":"It holds."}]}"#,
    )
    .unwrap();
    let state = tmp.path().join("state");
    let log = tmp.path().join("spawner.jsonl");
    let mock = write_mock_spawner(tmp.path(), &state, &log, "pass");
    let run = Command::new(plangraph_bin())
        .args([
            "review",
            "--repo",
            work.to_str().unwrap(),
            "--base",
            &base,
            "--head",
            &head,
            "--no-fetch",
            "--dry-run",
        ])
        .env("PLANGRAPH_SPAWNER_CMD", mock)
        .env("PLANGRAPH_KEEPER_SNAPSHOT", &snapshot)
        .env("PYTHONPATH", repo_root().join("src"))
        .env("XDG_STATE_HOME", tmp.path().join("site-state"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{stderr}");
    assert!(
        stderr.contains("done-point proofs are refused")
            && stderr.contains("done.d/demo/ITEM.toml"),
        "{stderr}"
    );
    assert!(fs::read_to_string(log).unwrap_or_default().is_empty());
}
