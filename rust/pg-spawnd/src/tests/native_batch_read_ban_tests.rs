//! Batch write and fix both stop at the real preflight when a launch rule is missing.
use super::*;

/// Exercise the batch actions with one real launch denial removed.
#[test]
fn batch_write_and_fix_refuse_a_missing_deny_before_model_start() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let repo_text = repo.to_str().unwrap();
    let brief = root.path().join("brief.md");
    fs::write(&brief, "fixture prompt\n").unwrap();
    let provider = tools.join("provider");
    write_private_executable(&provider, "#!/bin/sh\nexit 0\n");
    let codex_started = root.path().join("codex-started");
    let marker = shlex::try_quote(codex_started.to_str().unwrap()).unwrap();
    write_private_executable(
        tools.join("codex"),
        format!("#!/bin/sh\ntouch {marker}\nexit 1\n"),
    );
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::create_dir_all(run.join("cargo")).unwrap();
    let host = host(root.path(), &run, &repo, &tools);
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":repo,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
        "base_ref":"refs/heads/main", "nav_index":{},
        "cargo_build": Placement::legacy(run.join("cargo")),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let args = args(&run, &repo, &brief, &provider, &base);
    let mut actions = Actions::new(
        host,
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    actions.claim(&ITEMS.map(str::to_owned)).unwrap();
    let denied = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".config/plangraph/keeper.json");
    let refusal = test_seam::without_deny(&denied, || {
        actions.write(repo_text, "fixture").err().unwrap()
    });
    assert!(refusal.contains("required credential denial"), "{refusal}");
    let staged = test_seam::install(Some(node("turn_stand_in")), Some(node("review_stand_in")));
    let written = actions.write(repo_text, "fixture").unwrap();
    let checks = actions.fast_checks(&written.head).unwrap();
    let review = actions.review(&written.head, &checks.stamp).unwrap();
    drop(staged);
    let refusal = test_seam::without_deny(&denied, || {
        actions
            .fix(&written.head, &written.session, &review.review)
            .err()
            .unwrap()
    });
    assert!(refusal.contains("required credential denial"), "{refusal}");
    assert!(!codex_started.exists());
}
