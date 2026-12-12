use super::*;

/// The exact-head scrub must reject a committed private word supplied by the host list.
#[test]
fn fast_checks_fails_the_scrub_step_for_the_hosts_private_word() {
    let repo = Repo::new();
    fs::create_dir(repo.root.join("tools/split")).unwrap();
    repo.write(SELECTOR, "print('pytest=false')\n");
    repo.write("tools/check_file_size.py", "");
    repo.write("tools/split/manifest.toml", "");
    repo.write("tools/split/scrub_ci.toml", "");
    repo.write(
        "tools/split/scrub_check.py",
        include_str!("../../../../tools/split/scrub_check.py"),
    );
    repo.write(
        "tools/split/make_public.py",
        include_str!("../../../../tools/split/make_public.py"),
    );
    let base = repo.commit("scrub fixture");
    repo.write("a.txt", "orchidbramble\n");
    repo.commit("add fixture word");

    let config = repo.home.path().join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("scrub-words.txt"), "orchidbramble\n").unwrap();

    let output = repo
        .command(env!("CARGO_BIN_EXE_plangraph"))
        .args(["fast-checks", "--base", &base])
        .env("CARGO_HOME", repo.home.path())
        .env(
            "PLANGRAPH_CARGO_TARGET_DIR",
            repo.home.path().join("target"),
        )
        .env("PLANGRAPH_POOL_SLOTS", "2")
        .output()
        .unwrap();
    assert_exit(&output, 1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stdout.contains("a.txt:1: private-word"), "{output:?}");
    assert!(stderr.contains("failed: scrub"), "{output:?}");
    assert!(!stdout.contains("orchidbramble"), "{output:?}");
}
