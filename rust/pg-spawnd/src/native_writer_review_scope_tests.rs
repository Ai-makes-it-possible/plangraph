use super::*;
use std::{fs, path::PathBuf};

const ROUTE: &str = r#"{"legs":[
    {"id":"fixture-google","model":"gemini-fixture","family":"google","tool_mode":"tools"},
    {"id":"fixture-openai","model":"gpt-fixture","family":"openai","tool_mode":"tools"},
    {"id":"fixture-anthropic","model":"claude-fixture","family":"anthropic","tool_mode":"tools"}
],"review_seats":[
    {"id":"fixture-google","family":"google"},
    {"id":"fixture-anthropic","family":"anthropic"}
]}"#;

const SPAWNER: &str = r#"
route="$1"
trace="$2"
shift 4
verb="$1"
shift
while [ "$#" -gt 0 ]; do
    case "$1" in
        --card) card="$2"; shift ;;
        --leg) leg="$2"; shift ;;
        --exclude-family) exclusions="$exclusions $2"; shift ;;
        --seats) leg=fixture-google ;;
        --prompt-file) prompt="$2"; shift ;;
    esac
    shift
done
head=$(printf '%s' "$card" | sed -n 's/.*"head":"\([a-z0-9]*\)".*/\1/p')
base=$(printf '%s' "$card" | sed -n 's/.*"base":"\([a-z0-9]*\)".*/\1/p')
mode=$(cat "$trace.mode" 2>/dev/null)
if [ "$verb" = route ]; then
    case "$mode" in
        overflow) printf '{"legs":[],"placement":{"overflow_remote":true}}\n'; exit ;;
        broken) printf 'configured route changed\n' >&2; exit 2 ;;
        short) printf 'two distinct review families unavailable: seated none\n' >&2; exit 2 ;;
        partial)
            case "$exclusions " in *" anthropic "*) printf '{"legs":[],"skipped":[{"reason":"quota"}]}\n'; exit ;; esac ;;
    esac
    printf '%s\n' "$route"
    exit
fi
leg=${leg:-fixture-google}
family=${leg#fixture-}
printf '%s %s %s%s\n' "$head" "$base" "$leg" "$exclusions" >> "$trace"
case "$exclusions " in *" $family "*) exit 9 ;; esac
case "$card" in
    *'"native_review_ticket"'*) ;;
    *) exit 9 ;;
esac
status=completed
reason=fixture
verdict=ACCEPT
finding=''
served="$family"
case "$mode:$family" in
    pair-wait:google) status=failed; reason=seat_queue_timeout ;;
    fallback:anthropic) status=failed; reason=harness_limit ;;
    wrong-family:anthropic) served=google ;;
    writer-family:anthropic) served=openai ;;
    partial:anthropic) verdict=REQUEST_CHANGES; finding='FINDING: MED change.txt:1 fixture - ENTRY POINT change.txt:1\n' ;;
esac
scope_tag=$(cksum < "$prompt" | cut -d ' ' -f 1)
printf '{"run_id":"run-%s%s%s","role":"review","status":"%s","reason":"%s","exit_code":0,"host":"fixture","head_sha":"%s","chosen_leg":{"id":"%s","family":"%s","tool_mode":"tools"},"served_family":"%s","rendered_review_answer":"FILES READ: change.txt:1\\n%sHEAD: %s\\nVERDICT: %s\\n"}\n' "$family" "$head" "$scope_tag" "$status" "$reason" "$head" "$leg" "$family" "$served" "$finding" "$head" "$verdict"
"#;

/// Check resolved seats and commit exclusions through the writer's actual review entry point.
#[test]
fn native_review_settings_and_commit_scopes() {
    const CONFIG: &str = "PG_NATIVE_REVIEW_SCOPE_FIXTURE";
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = std::env::var_os(CONFIG) else {
        let config = dir.path().join("plangraph/reliability.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        pg_worker_core::executable_test_support::write_private_executable(
            dir.path().join("pg-spawnd"),
            "#!/bin/sh\nprintf 'fixture split supervisor reached\\n' >&2\nexit 23\n",
        );
        let path = std::env::join_paths(
            std::iter::once(dir.path().to_path_buf())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CONFIG, config)
            .env("PATH", path)
            .env("XDG_CONFIG_HOME", dir.path())
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    };
    let config = PathBuf::from(path);
    let config_mode = |mode: &str| fs::write(dir.path().join("review-trace.mode"), mode).unwrap();
    let (mut host, _, _) = super::super::super::sandbox_tests::fixture_host(&dir);
    fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
    let base = host.git(&["rev-parse", "HEAD"]).unwrap();
    host.git(&["update-ref", &host.base_pin(), &base]).unwrap();
    host.python_src = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let trace = dir.path().join("review-trace");
    host.review_cli = vec![
        "sh".into(),
        "-c".into(),
        SPAWNER.into(),
        "fixture".into(),
        ROUTE.into(),
        trace.to_string_lossy().into(),
    ];
    let commit = |host: &Host, model: &str| {
        fs::write(host.cwd.join("change.txt"), model).unwrap();
        host.git(&["add", "change.txt"]).unwrap();
        let output = pg_worker_core::git_test_support::command(&host.cwd)
            .args([
                "commit",
                "-qm",
                &format!("fixture update\n\nWriter: {model}"),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        host.git(&["rev-parse", "HEAD"]).unwrap()
    };
    let settings = |count: u8, order: &[&str]| {
        fs::write(
            &config,
            json!({"native_writer_review":{"count":count,"order":order}}).to_string(),
        )
        .unwrap();
    };
    let gpt = commit(&host, "gpt-6.2-sol");
    let record_path = host.record_path.clone();
    let mut epoch = 0;
    let mut review = |head: &str, expected: &[String]| {
        fs::write(&trace, "").unwrap();
        epoch += 1;
        fs::write(&record_path, json!({"review_epoch":epoch}).to_string()).unwrap();
        let result = host.review_run(head, None).unwrap();
        assert_eq!(result["verdict"], "ACCEPT", "{result}");
        assert_eq!(
            fs::read_to_string(&trace)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            expected,
        );
        result
    };

    review(&gpt, &[format!("{gpt} {base} fixture-google openai")]);
    settings(2, &["openai", "anthropic", "gemini-fixture"]);
    let paired = review(
        &gpt,
        &[
            format!("{gpt} {base} fixture-anthropic openai"),
            format!("{gpt} {base} fixture-google openai anthropic"),
        ],
    );
    assert_eq!(paired["review_comparisons"].as_array().unwrap().len(), 2);
    settings(1, &["claude-fixture", "google"]);
    review(&gpt, &[format!("{gpt} {base} fixture-anthropic openai")]);

    config_mode("fallback");
    review(
        &gpt,
        &[
            format!("{gpt} {base} fixture-anthropic openai"),
            format!("{gpt} {base} fixture-google openai"),
        ],
    );
    config_mode("overflow");
    settings(1, &[]);
    review(&gpt, &[format!("{gpt} {base} fixture-google openai")]);

    settings(2, &["anthropic", "google"]);
    fs::write(&record_path, json!({"review_epoch":42}).to_string()).unwrap();
    config_mode("pair-wait");
    fs::write(&trace, "").unwrap();
    let waiting = host.review_run(&gpt, None).unwrap();
    assert_eq!(waiting["status"], "deferred_to_batch_seat", "{waiting}");
    assert!(waiting["verdict"].is_null());
    assert_eq!(waiting["review_comparisons"].as_array().unwrap().len(), 1);
    assert_eq!(waiting["position"], 2);
    config_mode("");
    fs::write(&trace, "").unwrap();
    let resumed = host.review_run(&gpt, None).unwrap();
    assert_eq!(resumed["verdict"], "ACCEPT", "{resumed}");
    assert_eq!(
        fs::read_to_string(&trace).unwrap().trim(),
        format!("{gpt} {base} fixture-google openai anthropic")
    );

    let claude = commit(&host, "claude-sonnet-5-6");
    settings(1, &["openai", "anthropic", "google"]);
    fs::write(&trace, "").unwrap();
    let mixed = host.review_run(&claude, None).unwrap();
    assert_eq!(mixed["head"], claude, "{mixed}");
    assert_eq!(mixed["verdict"], "ACCEPT", "{mixed}");
    assert_eq!(mixed["review_comparisons"][0]["head"], gpt);
    assert_eq!(mixed["review_comparisons"][1]["head"], claude);
    let mut record = json!({});
    crate::native_writer::record_review(&mut record, mixed.clone());
    assert!(crate::native_writer::record_head_acceptance(
        &mut record,
        &claude
    ));
    assert_eq!(
        record["reviews"][0]["review_comparisons"],
        mixed["review_comparisons"]
    );
    assert_eq!(
        record["reviews"][0]["head_acceptance"]["seat_runs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        [
            format!("{gpt} {base} fixture-anthropic openai"),
            format!("{claude} {gpt} fixture-openai anthropic"),
        ],
    );
    config_mode("broken");
    fs::write(&trace, "").unwrap();
    let recovered = host.review_run(&claude, None).unwrap();
    assert_eq!(recovered["review_comparisons"], mixed["review_comparisons"]);
    assert!(fs::read_to_string(&trace).unwrap().is_empty());

    fs::write(&record_path, json!({"review_epoch":10}).to_string()).unwrap();
    config_mode("partial");
    fs::write(&trace, "").unwrap();
    let partial = host.review_run(&claude, None).unwrap();
    assert_eq!(partial["verdict"], "REQUEST_CHANGES");
    assert_eq!(
        partial["incomplete_review"]["status"],
        "deferred_to_batch_seat"
    );
    assert!(partial["text"].as_str().unwrap().contains("FINDING: MED"));

    config_mode("");
    fs::write(&record_path, json!({"review_epoch":11}).to_string()).unwrap();
    fs::write(&trace, "").unwrap();
    let rechecked = host.review_run(&claude, None).unwrap();
    assert_eq!(rechecked["verdict"], "ACCEPT");
    assert_eq!(fs::read_to_string(&trace).unwrap().lines().count(), 2);
    fs::write(&trace, "").unwrap();
    let followup = host.review_run(&claude, Some(&partial)).unwrap();
    assert_eq!(followup["verdict"], "REQUEST_CHANGES");
    assert_eq!(fs::read_to_string(&trace).unwrap().lines().count(), 2);

    settings(2, &["anthropic", "google"]);
    fs::write(
        &record_path,
        json!({"review_epoch":12,"host":"fixture",
        "review_base":{"head":gpt,"mode":"current"}})
        .to_string(),
    )
    .unwrap();
    config_mode("short");
    let waiting = host.review_run(&gpt, None).unwrap();
    assert_eq!(waiting["status"], "deferred_to_batch_seat");
    assert!(waiting["next_try"].is_number());

    settings(1, &["anthropic", "google"]);
    fs::write(&record_path, json!({"review_epoch":13}).to_string()).unwrap();
    for mode in ["wrong-family", "writer-family"] {
        config_mode(mode);
        let error = host.review_run(&gpt, None).unwrap_err();
        assert!(
            error.contains("serving family differs") || error.contains("is a writer family"),
            "{error}"
        );
    }
    config_mode("");
    let upstream_tree = host
        .git(&["rev-parse", &format!("{base}^{{tree}}")])
        .unwrap();
    let checkout = host.cwd.clone();
    let commit_tree = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&checkout)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let upstream = commit_tree(&[
        "commit-tree",
        &upstream_tree,
        "-p",
        &base,
        "-m",
        "upstream fixture\n\nWriter: gemini-4-hydrogen-high",
    ]);
    let tree = host
        .git(&["rev-parse", &format!("{claude}^{{tree}}")])
        .unwrap();
    let merged = commit_tree(&[
        "commit-tree",
        &tree,
        "-p",
        &claude,
        "-p",
        &upstream,
        "-m",
        "clean merge",
    ]);
    host.git(&["update-ref", "refs/remotes/origin/main", &upstream])
        .unwrap();
    let basis = json!({"base":base,"head":merged,"upstream_floor":base,
        "observed_main":upstream,"diff_base":base,"mode":"rebased"});
    fs::write(
        &record_path,
        json!({"review_epoch":14,"host":"fixture","review_base":basis,
        "review_ready":{"status":"passed","head":merged,"review_base":basis}})
        .to_string(),
    )
    .unwrap();
    fs::write(&trace, "").unwrap();
    let combined = host.review_run(&merged, None).unwrap();
    assert_eq!(combined["verdict"], "ACCEPT");
    assert_eq!(combined["review_comparisons"][0]["comparison_head"], gpt);
    assert_eq!(combined["review_comparisons"][1]["comparison_head"], claude);
    assert_eq!(combined["review_comparisons"][0]["head"], gpt);
    assert_eq!(combined["review_comparisons"][1]["head"], claude);
    assert_eq!(fs::read_to_string(&trace).unwrap().lines().count(), 2);

    let command = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&host.repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    fs::write(host.repo.join("change.txt"), "upstream conflicting change").unwrap();
    command(&["add", "change.txt"]);
    command(&["commit", "-qm", "upstream conflict"]);
    let upstream = command(&["rev-parse", "HEAD"]);
    let merge_fix = commit_tree(&[
        "commit-tree",
        &tree,
        "-p",
        &claude,
        "-p",
        &upstream,
        "-m",
        "resolved merge\n\nWriter: gpt-6.2-sol",
    ]);
    host.git(&["update-ref", "refs/remotes/origin/main", &upstream])
        .unwrap();
    let basis = json!({"base":base,"head":merge_fix,"upstream_floor":base,
        "observed_main":upstream,"diff_base":base,"mode":"rebased"});
    fs::write(
        &record_path,
        json!({"review_epoch":15,"host":"fixture","review_base":basis,
        "review_ready":{"status":"passed","head":merge_fix,"review_base":basis}})
        .to_string(),
    )
    .unwrap();
    let mut args = json!({"role":"review", "card":{
        "diff_ref":{"repo":host.repo,"base":claude,"head":merge_fix}
    }})
    .as_object()
    .unwrap()
    .clone();
    assert!(crate::empty_diff::check(&args).is_err());
    args.get_mut("card").unwrap()["native_review_local"] = json!(true);
    args.get_mut("card").unwrap()["native_review_remerge"] = json!(true);
    assert!(crate::empty_diff::check(&args).is_ok());
    assert_eq!(
        crate::review_citation::remerge_paths(&host.repo, &merge_fix),
        ["change.txt"]
    );

    fs::write(host.cwd.join("change.txt"), "large fixture\n".repeat(500)).unwrap();
    host.git(&["add", "change.txt"]).unwrap();
    let output = pg_worker_core::git_test_support::command(&host.cwd)
        .args(["commit", "-qm", "large change\n\nWriter: claude-sonnet-5-6"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let large = host.git(&["rev-parse", "HEAD"]).unwrap();
    fs::write(&record_path, json!({"review_epoch":16}).to_string()).unwrap();
    fs::write(&trace, "").unwrap();
    let mixed_large = host.review_run(&large, None).unwrap();
    assert_eq!(mixed_large["verdict"], "ACCEPT");
    assert_eq!(
        mixed_large["review_comparisons"][0]["reader_family"],
        "anthropic"
    );
    assert_eq!(
        mixed_large["review_comparisons"][1]["reader_family"],
        "openai"
    );
    let large_tree = host
        .git(&["rev-parse", &format!("{large}^{{tree}}")])
        .unwrap();
    let pure = commit_tree(&[
        "commit-tree",
        &large_tree,
        "-p",
        &gpt,
        "-m",
        "large change\n\nWriter: gpt-6.2-sol",
    ]);
    fs::write(&trace, "").unwrap();
    let error = host.review_run(&pure, None).unwrap_err();
    assert!(
        error.contains("fixture split supervisor reached"),
        "{error}"
    );
    assert!(fs::read_to_string(&trace).unwrap().is_empty());

    fs::write(&config, "{").unwrap();
    assert!(host
        .review_run(&gpt, None)
        .unwrap_err()
        .contains("invalid reliability.json"));
}
