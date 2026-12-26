use super::*;
use std::path::PathBuf;

const ROUTE: &str = r#"{"legs":[
    {"id":"fixture-google","model":"gemini-fixture","family":"google","tool_mode":"tools"},
    {"id":"fixture-openai","model":"gpt-fixture","family":"openai","tool_mode":"tools"},
    {"id":"fixture-anthropic","model":"claude-fixture","family":"anthropic","tool_mode":"tools"}
]}"#;

const SPAWNER: &str = r#"
route="$1"
trace="$2"
shift 4
verb="$1"
shift
if [ "$verb" = route ]; then printf '%s\n' "$route"; exit; fi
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
family=${leg#fixture-}
printf '%s %s %s%s\n' "$head" "$base" "$leg" "$exclusions" >> "$trace"
case "$exclusions " in *" $family "*) exit 9 ;; esac
case "$card" in
    *'"native_writer_run"'*) ;;
    *) test -f "$prompt" || exit 9 ;;
esac
printf '{"run_id":"run-%s%s","role":"review","status":"completed","exit_code":0,"host":"fixture","head_sha":"%s","chosen_leg":{"id":"%s","family":"%s","tool_mode":"tools"},"rendered_review_answer":"FILES READ: change.txt:1\\nHEAD: %s\\nVERDICT: ACCEPT\\n"}\n' "$family" "$head" "$head" "$leg" "$family" "$head"
"#;

/// Check resolved seats and commit exclusions through the writer's actual review entry point.
#[test]
fn native_review_settings_and_commit_scopes() {
    const CONFIG: &str = "PG_NATIVE_REVIEW_SCOPE_FIXTURE";
    let dir = tempfile::tempdir().unwrap();
    let Some(path) = std::env::var_os(CONFIG) else {
        let config = dir.path().join("plangraph/reliability.json");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env(CONFIG, config)
            .env("XDG_CONFIG_HOME", dir.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    };
    let config = PathBuf::from(path);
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
    let mut review = |head: &str, expected: &[String]| {
        fs::write(&trace, "").unwrap();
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
            format!("{gpt} {base} fixture-google openai"),
        ],
    );
    assert_eq!(paired["review_comparisons"].as_array().unwrap().len(), 2);
    settings(1, &["claude-fixture", "google"]);
    review(&gpt, &[format!("{gpt} {base} fixture-anthropic openai")]);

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
            format!("{claude} {base} fixture-openai anthropic"),
        ],
    );
}
