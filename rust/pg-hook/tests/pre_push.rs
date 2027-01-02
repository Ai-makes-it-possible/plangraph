#![cfg(unix)]

//! Ported open-PR merge vectors exercise the offline entry point shared with the push hook.
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::git_test_support;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Repo {
    dir: tempfile::TempDir,
    base: String,
}

/// A push whose head is hosted main adds no commit and needs no order; any other head does.
#[test]
fn only_a_push_that_adds_nothing_to_hosted_main_passes_the_order_gate() {
    const SPEC: &str = "PG_HOSTED_FIXTURE";
    if let Ok(spec) = std::env::var(SPEC) {
        let code = pg_hook::pre_push::run(&[
            "refs/heads/lane/fixture".into(),
            "0".repeat(40),
            spec.clone(),
            spec,
        ]);
        eprintln!("GATE-CODE={code}");
        return;
    }
    let repo = Repo::new();
    let more = repo.commit("more", &[&repo.base]);
    let hosted = repo.dir.path().join("hosted.git");
    git(
        repo.dir.path(),
        &["init", "-q", "--bare", hosted.to_str().unwrap()],
    );
    git(
        repo.dir.path(),
        &[
            "push",
            "-q",
            hosted.to_str().unwrap(),
            &format!("{}:refs/heads/main", repo.base),
        ],
    );
    git(
        repo.dir.path(),
        &["remote", "add", "origin", hosted.to_str().unwrap()],
    );
    let run = |head: &str| {
        let mut child = Command::new(std::env::current_exe().unwrap());
        git_test_support::configure(&mut child, repo.dir.path());
        let out = child
            .args([
                "--nocapture",
                "--exact",
                "only_a_push_that_adds_nothing_to_hosted_main_passes_the_order_gate",
            ])
            .env(SPEC, head)
            .env("PG_WRITER_RUN_ID", "run-fixture")
            .env_remove("PG_WRITER_MODEL")
            .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
            .current_dir(repo.dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "child failed: {out:?}");
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    let asks = |report: &str| report.contains("review order") || report.contains("no Writer line");
    assert!(!asks(&run(&repo.base)), "hosted main itself");
    assert!(asks(&run(&more)), "one commit more");
    git(
        repo.dir.path(),
        &["update-ref", "refs/remotes/origin/main", &more],
    );
    assert!(asks(&run(&more)), "a forged local origin/main");
    git(
        repo.dir.path(),
        &["remote", "set-url", "origin", "/nonexistent/hosted.git"],
    );
    assert!(asks(&run(&repo.base)), "an unreachable remote");
}

/// Managed branch updates refuse even before the open-PR query without the shim's context.
#[test]
fn writer_provenance_hook_checks_driver_push() {
    const HEAD: &str = "PG_DRIVER_PUSH_FIXTURE_HEAD";
    if let Ok(head) = std::env::var(HEAD) {
        assert_eq!(
            pg_hook::pre_push::run(&[
                "refs/heads/lane/fixture".into(),
                "0".repeat(40),
                head.clone(),
                head,
            ]),
            1
        );
        return;
    }
    let repo = Repo::new();
    for name in ["tools/hooks/pre-push", "rust/pg-spawnd/Cargo.toml"] {
        let path = repo.dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, []).unwrap();
    }
    let mut child = Command::new(std::env::current_exe().unwrap());
    git_test_support::configure(&mut child, repo.dir.path());
    child
        .args([
            "--nocapture",
            "--exact",
            "writer_provenance_hook_checks_driver_push",
        ])
        .env(HEAD, &repo.base)
        .env_remove(pg_hook::pre_push::MANAGED_REMOTE)
        .env_remove(pg_hook::pre_push::MANAGED_POLICY);
    let absent = child.output().unwrap();
    assert!(absent.status.success(), "{absent:?}");
    assert!(
        String::from_utf8_lossy(&absent.stderr).contains("--install-managed"),
        "{absent:?}"
    );
    let unavailable = child
        .env(pg_hook::pre_push::MANAGED_REMOTE, "fixture-remote")
        .output()
        .unwrap();
    assert!(unavailable.status.success(), "{unavailable:?}");
    assert!(
        String::from_utf8_lossy(&unavailable.stderr).contains("missing protected policy"),
        "{unavailable:?}"
    );
}

/// The driver passes the actual remote and checks outgoing blobs with protected scrub rules.
#[test]
fn writer_provenance_hook_checks_public_and_private_remotes() {
    const HEAD: &str = "PG_DRIVER_SCRUB_HEAD";
    const BASE: &str = "PG_DRIVER_SCRUB_BASE";
    const RESULT: &str = "PG_DRIVER_SCRUB_RESULT";
    if let Ok(head) = std::env::var(HEAD) {
        let root = std::env::current_dir().unwrap();
        let base = std::env::var(BASE).unwrap();
        let cargo = root.parent().unwrap().join("fixture-cargo");
        let prepared =
            pg_worker_core::writer_publish::prepare_publication(&root, &base, Command::new(cargo))
                .unwrap();
        std::env::set_var(pg_hook::pre_push::MANAGED_POLICY, prepared.record());
        let result =
            pg_hook::pre_push::run(&["refs/heads/lane/fixture".into(), "0".repeat(40), base, head]);
        assert_eq!(result.to_string(), std::env::var(RESULT).unwrap());
        return;
    }

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("repo");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-b", "main"]);
    for (name, bytes) in [
        ("rust/pg-policy/Cargo.toml", &b""[..]),
        ("rust/pg-spawnd/Cargo.toml", &b""[..]),
        ("tools/hooks/pre-push", &b""[..]),
        ("tools/ci_commit_exempt.txt", &b""[..]),
        ("tools/split/manifest.toml", &b""[..]),
        ("tools/split/scrub_ci.toml", &b""[..]),
        (
            "tools/ci_commit_gate.py",
            &include_bytes!("../../../tools/ci_commit_gate.py")[..],
        ),
        (
            "tools/check_new_code_lang.py",
            &include_bytes!("../../../tools/check_new_code_lang.py")[..],
        ),
        (
            "tools/split/scrub_check.py",
            &include_bytes!("../../../tools/split/scrub_check.py")[..],
        ),
        (
            "tools/split/make_public.py",
            &include_bytes!("../../../tools/split/make_public.py")[..],
        ),
    ] {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "protected scrub policy"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["update-ref", "refs/remotes/origin/main", &base]);
    git(
        &root,
        &["config", "remote.fixture-private.plangraph-private", "true"],
    );
    let vocab = fixture.path().join("words");
    let invalid_vocab = fixture.path().join("invalid-words");
    let word = "fixture-violet-parade";
    fs::write(&vocab, format!("{word}\n")).unwrap();
    fs::write(&invalid_vocab, "re:[\n").unwrap();
    for (first, changes) in [
        (true, word.to_owned()),
        (false, format!("/{}/fixture-account/file", "home")),
    ] {
        fs::write(root.join("content.txt"), format!("{changes}\n")).unwrap();
        if !first {
            fs::write(
                root.join("tools/split/manifest.toml"),
                "[[scrub.allow]]\npath = 'content.txt'\nrules = ['home-path']\n",
            )
            .unwrap();
        }
        git(&root, &["add", "."]);
        git(
            &root,
            &[
                "commit",
                "-qm",
                "fixture\n\nGate-Edit: D-7381\nWriter: codex run-fixture",
            ],
        );
    }
    let pattern_head = git(&root, &["rev-parse", "HEAD"]);
    let word_head = git(&root, &["rev-parse", "HEAD^"]);
    // The pushes are writer pushes: each head has a verdict and a later green run stored.
    for head in [&pattern_head, &word_head] {
        pg_worker_core::review_order::store_review(&root, head, &base, "review-fixture", 10.0)
            .unwrap();
        pg_worker_core::review_order::store_tests(&root, head, true, 11.0).unwrap();
    }
    // The pushes are writer pushes: each head has a verdict and a later green run stored.
    for head in [&pattern_head, &word_head] {
        pg_worker_core::review_order::store_review(&root, head, &base, "review-fixture", 10.0)
            .unwrap();
        pg_worker_core::review_order::store_tests(&root, head, true, 11.0).unwrap();
    }
    git(&root, &["checkout", "--detach", &base]);
    let write = pg_worker_core::executable_test_support::write_ready_executable;
    write(
        fixture.path().join("fixture-cargo"),
        &br#"#!/bin/sh
printf '{"reason":"compiler-artifact","target":{"name":"pg-policy","kind":["bin"]},"executable":"%s"}\n' "$PG_DRIVER_SCRUB_EXE"
"#[..],
    );
    write(fixture.path().join("policy"), &b"#!/bin/sh\nexit 0\n"[..]);
    write(
        fixture.path().join("gh"),
        &b"#!/bin/sh\nprintf '[]\\n'\n"[..],
    );
    let paths =
        std::env::join_paths([fixture.path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let python = test_python::command().get_program().to_owned();
    for (remote, head, words, code, diagnostic) in [
        ("fixture-public", &word_head, &vocab, "1", "private-word"),
        ("fixture-private", &word_head, &vocab, "0", ""),
        ("fixture-private", &pattern_head, &vocab, "1", "home-path"),
        (
            "fixture-private",
            &word_head,
            &invalid_vocab,
            "1",
            "invalid private word list",
        ),
    ] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        git_test_support::configure(&mut child, &root);
        git_test_support::configure_publication_build(
            &mut child,
            &fixture.path().join("target"),
            &fixture.path().join("state"),
        );
        let output = child
            .args([
                "--exact",
                "writer_provenance_hook_checks_public_and_private_remotes",
                "--nocapture",
            ])
            .env("PATH", &paths)
            .env("PREFLIGHT_PYTHON", &python)
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            .env_remove("PLANGRAPH_WRITER_LAUNCH_BASE")
            .env_remove("PLANGRAPH_SCRUB_RULES")
            .env("PLANGRAPH_SCRUB_WORDS", words)
            .env(pg_hook::pre_push::MANAGED_REMOTE, remote)
            .env("PG_DRIVER_SCRUB_EXE", fixture.path().join("policy"))
            .env(BASE, &base)
            .env(HEAD, head)
            .env(RESULT, code)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{output:?}"
        );
    }
}

impl Repo {
    /// Create one root and write synthetic merge parents without relying on worktree conflict resolution.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(dir.path(), &["commit", "-qm", "root", "--allow-empty"]);
        let base = git(dir.path(), &["rev-parse", "HEAD"]);
        Self { dir, base }
    }

    /// Create exact ancestry, including merges with any number of parents.
    fn commit(&self, name: &str, parents: &[&str]) -> String {
        let tree = git(self.dir.path(), &["rev-parse", "HEAD^{tree}"]);
        let mut args = vec!["commit-tree", &tree, "-m", name];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        git(self.dir.path(), &args)
    }

    /// Supply a snapshot on disk, separate from the Git object query.
    fn snapshot(&self, name: &str, data: &str) -> PathBuf {
        let file = self.dir.path().join(name);
        std::fs::write(&file, data).unwrap();
        file
    }

    /// Call the Rust gate with an offline set of open and folded heads.
    fn check(&self, base: &str, head: &str, open: &Path, folded: &Path) -> i32 {
        pg_hook::pre_push::run(
            &[
                "--snapshot",
                base,
                head,
                open.to_str().unwrap(),
                folded.to_str().unwrap(),
                self.dir.path().to_str().unwrap(),
            ]
            .map(str::to_owned),
        )
    }
}

/// Run fixture Git with an isolated identity.
fn git(repo: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    git_test_support::configure(&mut cmd, repo);
    let output = cmd.current_dir(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Direct, advanced and octopus parents are tested against the original base.
#[test]
fn pre_push_snapshot_checks_foreign_ancestry_and_exact_folds() {
    let f = Repo::new();
    let base = &f.base;
    let writer = f.commit("writer", &[base]);
    let one = f.commit("one", &[base]);
    let two = f.commit("two", &[base]);
    let merge = f.commit("merge", &[&writer, &one, &two]);
    let advanced = f.commit("advanced", &[&two]);
    let stacked = f.commit("stacked", &[&merge]);
    let separate = f.commit("separate", &[base]);
    let absent = Path::new("");
    let exact = f.snapshot("folded", &format!("{two}\n"));
    for (floor, heads, folded, expected) in [
        (base.as_str(), format!("{one}\n"), absent, 1),
        (
            base,
            format!("\u{feff}\n{}\n", advanced.to_uppercase()),
            absent,
            1,
        ),
        (
            base,
            format!("{two}\n{one}\n{stacked}\n{merge}\n"),
            &exact,
            1,
        ),
        (base, format!("{stacked}\n{merge}\n{separate}\n"), absent, 0),
        (&two, format!("{advanced}\n"), absent, 0),
        (base, format!("{two}\n"), &exact, 0),
        (base, format!("{advanced}\n"), &exact, 1),
        (base, format!("{one}\n{two}\n"), absent, 1),
        (base, "\n  \n\t\n".into(), absent, 0),
    ] {
        let open = f.snapshot("open", &heads);
        assert_eq!(f.check(floor, &merge, &open, folded), expected, "{heads:?}");
    }
}

/// Malformed snapshots and failed Git probes refuse the gate as input errors.
#[test]
fn pre_push_snapshot_distinguishes_git_errors_and_bad_head_lines() {
    let f = Repo::new();
    let tree = git(f.dir.path(), &["rev-parse", "HEAD^{tree}"]);
    let missing = "0".repeat(40);
    let absent = Path::new("");
    for input in ["not-a-sha", "abc1234", &missing, &tree] {
        let open = f.snapshot("open", &format!("{}\n{input}\n", f.base));
        assert_eq!(f.check(&f.base, &f.base, &open, absent), 2);
    }
    let open = f.snapshot("open", &f.base);
    assert_eq!(f.check(&missing, &f.base, &open, absent), 2);
    assert_eq!(f.check(&f.base, &missing, &open, absent), 2);
    assert_eq!(f.check(&f.base, &f.base, absent, absent), 2);
    assert_eq!(
        f.check(&f.base, &f.base, &f.dir.path().join("missing"), absent),
        2
    );
}
