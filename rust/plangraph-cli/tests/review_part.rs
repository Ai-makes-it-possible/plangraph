//! `plangraph review --item A --item B`: every route and spawn card of a landed part names all
//! of its items and the head the freshness check resolved, so merge close finds one seat for
//! each landed key.
#![cfg(unix)]

mod review_support;
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::writer_families::keeper_families;
use plangraph_cli::router_batch::{go_row, GoInput};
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
fn item_review_accepts_one_grouped_seat() {
    let (tmp, work, _, base) = init_repo_with_origin();
    let head = small_item(&work, "gemini");
    for (run, exclusions) in [(1, &[][..]), (2, &["--exclude-family", "SUBQ"][..])] {
        let (out, rows) = review(
            tmp.path(),
            &work,
            &base,
            "pass",
            &keys(&["demo:A"]),
            run,
            (exclusions, None),
        );
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(rows
            .iter()
            .any(|row| row["verb"] == "spawn" && row["seats_requested"] == true));
        let approval = tmp.path().join(format!("approval-{run}.txt"));
        let receipt = fs::read_to_string(approval).unwrap();
        for value in [&*head, "family=xiaomi"] {
            assert!(receipt.contains(value), "{receipt}");
        }
        assert!(rows.iter().all(|row| row["required_review_pair"].is_null()));
    }
}

#[test]
fn item_review_refuses_without_any_eligible_leg() {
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
    let (out, _) = review(tmp.path(), &work, &base, "pass", &item, 1, (&[], None));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(tmp.path().join("approval-1.txt").is_file());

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
            (&["--required-review-pair"], Some(&spawner)),
        );
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code == 2 {
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("MISSING independent review family")
            );
        }
        assert_eq!(
            tmp.path().join(format!("approval-{run}.txt")).exists(),
            code == 0
        );
    }
}

/// Reuse the existing quota and writer matrix for both explicit coverage levels.
fn route_matrix(pair: bool) -> Vec<Value> {
    let output = test_python::command()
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
        .arg(pair.to_string())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn item_review_plans_pass_go_or_refuse_for_all_writer_combinations() {
    let head = "a".repeat(40);
    for pair in [false, true] {
        let count = if pair { 2 } else { 1 };
        let cases = route_matrix(pair);
        assert_eq!(cases.len(), 48);
        let names: Vec<String> = cases
            .iter()
            .flat_map(|case| case["plan"]["legs"].as_array().unwrap())
            .flat_map(|leg| ["id", "family"].map(|key| leg[key].as_str().unwrap().to_owned()))
            .collect();
        let canonical = keeper_families(&names, &test_python::command).unwrap();
        let family = |name: &str| {
            canonical
                .get(name)
                .cloned()
                .unwrap_or_else(|| name.to_owned())
        };
        for case in cases {
            let plan = &case["plan"];
            let writers = case["writers"].as_array().unwrap();
            let mut seen = std::collections::BTreeSet::new();
            let expected: Vec<_> = plan["legs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|leg| {
                    let family = family(leg["family"].as_str().unwrap());
                    !writers.contains(&json!(family)) && seen.insert(family)
                })
                .take(count)
                .collect();
            let chosen = plan["review_seats"].as_array().unwrap();
            assert_eq!(chosen.iter().collect::<Vec<_>>(), expected, "{case}");
            if expected.len() < count {
                let error = plan["error"].as_str().unwrap();
                if pair {
                    assert_eq!(error, "two distinct review families unavailable", "{case}");
                } else {
                    assert!(
                        error.starts_with("seat coverage unmet for writer parts:"),
                        "{case}"
                    );
                }
                continue;
            }
            assert!(plan["error"].is_null(), "{case}");
            let covers: std::collections::BTreeSet<_> = writers
                .iter()
                .map(|writer| writer.as_str().unwrap())
                .collect();
            let coverage: Vec<_> = chosen
                .iter()
                .map(|leg| json!({"leg":leg["id"],"covers":covers}))
                .collect();
            assert_eq!(plan["seat_coverage"], json!(coverage), "{case}");
            let seats: Vec<_> = chosen.iter().enumerate().map(|(index, leg)| json!({
                "leg":leg["id"], "review_file":format!("review-{index}.txt"), "reviewer_family":leg["family"]
            })).collect();
            let input: GoInput = serde_json::from_value(json!({
                "decision":"D-7461","project":"demo","pr":1,"head":head,
                "parts":[{"name":"review","head":head,"ci":"green","writer_family":writers[0],
                          "writer_families":writers[1..],"seats":seats,"required_review_pair":pair}]
            }))
            .unwrap();
            let review = |_: &str| {
                Ok(format!(
                    "HEAD: {head}\nFILES READ: src/lib.rs\nVERDICT: ACCEPT\n"
                ))
            };
            let row =
                go_row(&input, &review, &family).unwrap_or_else(|error| panic!("{case}: {error}"));
            for leg in chosen {
                assert!(
                    row.contains(&format!("leg {} reviewer", leg["id"].as_str().unwrap())),
                    "{row}"
                );
            }
        }
    }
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
            assert_eq!(row["required_review_pair"], Value::Null, "{mode}: {row}");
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

#[test]
fn go_command_rejects_additional_writer_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let review = dir.path().join("review.txt");
    fs::write(
        &review,
        format!("HEAD: {head}\nFILES READ: src/lib.rs\nVERDICT: ACCEPT\n"),
    )
    .unwrap();
    let path = dir.path().join("go.json");
    for (primary, additional, leg, family) in [
        ("openai", "claude", "claude-sonnet-5-5-high", "anthropic"),
        ("anthropic", "gpt", "gpt-6.2-sol-medium", "openai"),
    ] {
        let input = json!({"decision":"D-7461","project":"demo","pr":1,"head":head,
            "parts":[{"name":"part","head":head,"ci":"green","writer_family":primary,
                      "writer_families":[additional],
                      "seats":[{"leg":leg,"reviewer_family":family,"review_file":"review.txt"}]}]});
        fs::write(&path, input.to_string()).unwrap();
        let result = Command::new(plangraph_bin())
            .current_dir(dir.path())
            .env("PYTHONPATH", repo_root().join("src"))
            .args(["router", "go-row", "go.json"])
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("reviewer family is the writer family"),
            "{result:?}"
        );
    }
}
