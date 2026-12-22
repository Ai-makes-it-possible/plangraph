use super::*;

/// A pin invalidated after binding keeps the pending evidence during the finisher read.
#[test]
fn finisher_keeps_receipt_when_its_bound_pin_changes_before_read() {
    let dir = tempfile::tempdir().unwrap();
    let pending = dir.path().join("late.pending.json");
    let saved = json!({"run_id":"run-fixture","expected_end":now()+10.0,"group":{}});
    save_pending(&pending, &saved).unwrap();
    let pin = fixture_pin(dir.path());
    let mut bound = saved.clone();
    bound["review_python"] = json!(pin);
    fs::remove_file(&pin.program).unwrap();
    let error = finish_bound(dir.path(), &pending, &saved, &bound).unwrap_err();
    assert!(
        error.starts_with("review_interpreter_unavailable:"),
        "{error}"
    );
    assert_eq!(read_pending(&pending).unwrap(), Some(saved));
}

/// Recover using the same admitted interpreter type as the production writer.
fn fixture_pin(root: &Path) -> ReviewPython {
    let source = crate::test_python::command();
    let executable = Path::new(source.get_program()).canonicalize().unwrap();
    let venv = root.join("venv");
    let python = venv.join("bin").join(executable.file_name().unwrap());
    fs::create_dir_all(python.parent().unwrap()).unwrap();
    fs::write(
        venv.join("pyvenv.cfg"),
        format!("home = {}\n", executable.parent().unwrap().display()),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&executable, &python).unwrap();
    #[cfg(not(unix))]
    pg_worker_core::executable_test_support::write_executable(
        &python,
        fs::read(&executable).unwrap(),
    );
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    ReviewPython::admit(python, checkout.clone(), vec![checkout.join("src")], false).unwrap()
}

/// A grouped receipt is retained without a pin and resolves once the writer supplies it.
#[test]
fn pending_smart_group_resumes_with_the_settled_pair() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let pending = state.join("review.pending.json");
    let group = format!("seats-{}", "a".repeat(32));
    let head = "b".repeat(40);
    let primary = "run-smartseat";
    let receipt_dir = state.join("seat-groups");
    fs::create_dir(&receipt_dir).unwrap();
    let receipt = receipt_dir.join(format!("{group}.json"));
    let write = |id: &str, value: &Value| {
        let path = state.join("runs").join(id);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("record.json"), value.to_string()).unwrap();
    };
    write(
        primary,
        &json!({"run_id":primary,"status":"timeout","head_sha":head}),
    );
    save_pending(
        &receipt,
        &json!({"seat_group":group,"runs":[primary],"pending_replacement":true}),
    )
    .unwrap();
    save_pending(
        &pending,
        &json!({
            "head":head,"run_id":primary,"expected_end":9999999999u64,
            "changed_paths":["src/lib.rs"],"writer_families":["openai"],
            "group":{"seat_group":group,"seats":[{"run_id":primary}],"pending_replacement":true}
        }),
    )
    .unwrap();
    let error = recover_before(state, &pending, &head, now() + 60.0).unwrap_err();
    assert!(
        error.starts_with("review_interpreter_unavailable:"),
        "{error}"
    );
    assert!(pending.is_file());
    let pin = fixture_pin(state);
    let running = recover_with_python(state, &pending, &head, Some(&pin), now() + 60.0)
        .unwrap()
        .unwrap();
    assert_eq!(running["status"], "review_running", "{running}");

    let first = "run-deepseek";
    let second = "run-glm";
    for (id, family, model) in [
        (first, "deepseek", "deepseek-v4-flash"),
        (second, "zhipu", "glm-5.3-flash"),
    ] {
        let leg = json!({"id":id,"family":family,"harness":"opencode","tool_mode":"tools"});
        write(
            id,
            &json!({
                "run_id":id,"role":"review","status":"completed","head_sha":head,
                "host":"fixture-worker","chosen_leg":leg,"exit_code":0,
                "served_family":family,"served_model":model,"plan":{"legs":[leg]},
                "stdout_tail":format!("FILES READ: src/lib.rs:1\nHEAD: {head}\nVERDICT: ACCEPT")
            }),
        );
    }
    save_pending(
        &receipt,
        &json!({"seat_group":group,"runs":[first,second],"replaced_run":primary}),
    )
    .unwrap();
    let result = recover_with_python(state, &pending, &head, Some(&pin), now() + 60.0)
        .unwrap()
        .unwrap();
    assert_eq!(result["verdict"], "ACCEPT", "{result}");
    assert_eq!(result["seat_run_ids"], json!([first, second]), "{result}");
    assert_eq!(result["head"], head);
    assert!(!pending.exists());
    assert!(Path::new(result["path"].as_str().unwrap()).is_file());
}
