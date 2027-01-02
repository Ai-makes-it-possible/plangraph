use super::*;
#[cfg(unix)]
use crate::test_python;

/// Run Git in a temporary repository whose real hooks and configuration are isolated.
fn git(root: &Path, args: &[&str]) -> String {
    let output = crate::git_test_support::command(root)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// Removing managed markers in the outgoing worktree cannot disable publication checks.
#[test]
fn writer_provenance_push_keeps_policy_when_markers_are_removed() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    let markers = [LEGACY_HOOK, "rust/pg-spawnd/Cargo.toml"];
    for marker in markers {
        let path = root.join(marker);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "protected base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", MAIN, &base]);
    git(root, &["rm", markers[0], markers[1]]);
    assert!(is_managed_repository(root));
}

/// Candidate policy edits cannot change the exact-head trailer, new-code or scrub result.
#[cfg(unix)]
#[test]
fn writer_provenance_push_runs_exact_candidate_checks() {
    const CHILD: &str = "PG_WRITER_POLICY_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let fixture = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(CHILD, fixture.path())
            .env("XDG_CONFIG_HOME", fixture.path().join("config"))
            .env_remove("PLANGRAPH_SCRUB_WORDS")
            .env_remove("PLANGRAPH_SCRUB_RULES")
            .env(
                "PG_POLICY_TEST_PYTHON",
                test_python::command().get_program(),
            )
            .env("PG_POLICY_TEST_TRACE", fixture.path().join("argv"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    for (path, bytes) in [
        (
            TRAILERS,
            include_bytes!("../../../tools/ci_commit_gate.py").as_slice(),
        ),
        (EXEMPT, b""),
        (
            NEW_CODE,
            include_bytes!("../../../tools/check_new_code_lang.py").as_slice(),
        ),
        (
            SCRUB,
            include_bytes!("../../../tools/split/scrub_check.py").as_slice(),
        ),
        (
            "tools/split/make_public.py",
            include_bytes!("../../../tools/split/make_public.py").as_slice(),
        ),
        (SCRUB_RULES[0], b""),
        (SCRUB_RULES[1], b""),
    ] {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "protected base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", MAIN, &base]);
    assert_eq!(resolve_protected_base(root).unwrap(), base);
    let checkout = detached(root, &base).unwrap();
    let executable = root.join("fixture-policy");
    crate::executable_test_support::write_ready_executable(
        &executable,
        b"#!/bin/sh\nif [ -f rejected.txt ]; then echo 'fixture language refusal' >&2; exit 23; fi\nexit 0\n",
    );
    let record = Record {
        repository: git_identity(root).unwrap(),
        checkout: checkout.path().into(),
        base: base.clone(),
        digest: digest(&executable).unwrap(),
        executable,
        ci_cli: None,
    };
    let saved = checkout.path().join(".git/writer-policy.json");
    record_io::atomic_write_private(&saved, &serde_json::to_vec(&record).unwrap()).unwrap();
    let python = fixture.path().join("recording-python");
    crate::executable_test_support::write_ready_executable(
        &python,
        br#"#!/bin/sh
printf 'interpreter=%s\n' "$0" >> "$PG_POLICY_TEST_TRACE"
printf '%s\n' "$@" >> "$PG_POLICY_TEST_TRACE"
exec "$PG_POLICY_TEST_PYTHON" "$@"
"#,
    );
    let run = |head: &str| check_prepared(root, &base, head, "origin", &python, &saved);
    fs::write(root.join(TRAILERS), "# candidate trailer policy\n").unwrap();
    fs::write(root.join(NEW_CODE), "# candidate language policy\n").unwrap();
    fs::write(root.join(SCRUB), "# candidate scrub policy\n").unwrap();
    fs::write(root.join(EXEMPT), "invalid exemption from the candidate\n").unwrap();
    git(root, &["add", "tools"]);
    git(root, &["commit", "-qm", "missing attribution"]);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("missing Writer trailer"));
    fs::write(root.join("rejected.txt"), "fixture\n").unwrap();
    git(root, &["add", "rejected.txt"]);
    let amended = [
        "commit",
        "--amend",
        "-qm",
        "candidate\n\nGate-Edit: D-7381\nWriter: codex",
    ];
    git(root, &amended);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("fixture language refusal"));
    git(root, &["rm", "rejected.txt"]);
    let marker = format!("/{}/fixture-account/file\n", "home");
    fs::write(root.join("readme.txt"), &marker).unwrap();
    git(root, &["add", "readme.txt"]);
    git(root, &amended);
    assert!(run(&git(root, &["rev-parse", "HEAD"]))
        .unwrap_err()
        .contains("home-path"));
    fs::write(root.join("readme.txt"), "public description\n").unwrap();
    git(root, &["add", "readme.txt"]);
    git(root, &amended);
    let head = git(root, &["rev-parse", "HEAD"]);
    fs::write(root.join("readme.txt"), marker).unwrap();
    let site = root.join("site.toml");
    std::env::set_var("PLANGRAPH_SCRUB_RULES", "site.toml");
    fs::write(&site, "[scrub\n").unwrap();
    assert!(run(&head).unwrap_err().contains("bad config"));
    fs::write(&site, "[scrub]\n").unwrap();
    let (_, checks) = run(&head).unwrap();
    assert_eq!(
        checks
            .iter()
            .map(|check| check.label.as_str())
            .collect::<Vec<_>>(),
        ["ci-commit-gate", "check-new-code-lang", "scrub-check",]
    );
    let trace = fs::read_to_string(std::env::var_os("PG_POLICY_TEST_TRACE").unwrap()).unwrap();
    let last_scrub = trace
        .rsplit_once(&format!("interpreter={}\n", python.display()))
        .unwrap()
        .1;
    let args: Vec<_> = last_scrub.lines().collect();
    assert_eq!(
        args,
        [
            "-E",
            "-s",
            "-B",
            checkout.path().join(SCRUB).to_str().unwrap(),
            root.to_str().unwrap(),
            "--base",
            &base,
            "--head",
            &head,
            "--rules",
            checkout.path().join(SCRUB_RULES[0]).to_str().unwrap(),
            "--rules",
            checkout.path().join(SCRUB_RULES[1]).to_str().unwrap(),
            "--rules",
            site.to_str().unwrap(),
        ]
    );
    assert!(trace.contains(&format!("--exempt\n{EXEMPT}\n")));
    assert!(
        prepare_publication(root, &base, Command::new("cargo-not-needed"))
            .err()
            .unwrap()
            .contains("missing protected rust/pg-policy/Cargo.toml")
    );
    fs::write(&record.executable, "changed").unwrap();
    assert!(run(&head).unwrap_err().contains("stale protected policy"));
}

#[test]
/// The staged binary and copied origin belong to the protected checkout on every platform.
fn writer_provenance_prepares_origin_relative_to_source() {
    const CHILD: &str = "PG_PROTECTED_ORIGIN_FIXTURE";
    let Some(fixture) = std::env::var_os(CHILD) else {
        let fixture = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap());
        crate::git_test_support::configure_publication_build(
            &mut child,
            &fixture.path().join("target"),
            &fixture.path().join("state"),
        );
        let output = child
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(CHILD, fixture.path())
            .env("HOME", fixture.path())
            .env("USERPROFILE", fixture.path())
            .env("XDG_CONFIG_HOME", fixture.path().join("xdg"))
            .env(
                "PREFLIGHT_PYTHON",
                "~pg-fixture-user-not-registered/bin/python",
            )
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
        return;
    };
    let fixture = Path::new(&fixture);
    let root = fixture.join("source");
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-b", "main"]);
    for name in [
        MANIFEST,
        CI_MANIFEST,
        TRAILERS,
        EXEMPT,
        NEW_CODE,
        SCRUB,
        LEGACY_HOOK,
    ]
    .into_iter()
    .chain(SCRUB_RULES)
    {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, []).unwrap();
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "protected fixture"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    let upstream_name = if cfg!(unix) {
        "upstream:archive"
    } else {
        "upstream"
    };
    let upstream = fixture.join(upstream_name);
    git(
        &root,
        &["clone", "-q", "--bare", ".", upstream.to_str().unwrap()],
    );
    git(
        &root,
        &["remote", "add", "origin", &format!("../{upstream_name}")],
    );
    let target = fixture.join("target");
    fs::create_dir(&target).unwrap();
    let artifact = target.join("compiled-policy");
    fs::write(&artifact, b"protected policy artifact").unwrap();
    let ci_artifact = fixture.join("compiled-ci-cli");
    fs::write(&ci_artifact, b"protected ci cli artifact").unwrap();
    let artifact_row = |name: &str, executable: &Path| {
        serde_json::json!({
            "reason": "compiler-artifact",
            "target": {"name": name, "kind": ["bin"]},
            "executable": executable
        })
        .to_string()
    };
    let cargo_json = format!(
        "{}\n{}",
        artifact_row("pg-policy", &artifact),
        artifact_row("plangraph", &ci_artifact)
    );
    let cargo = || {
        let mut command = Command::new("git");
        command
            .args([
                "-c",
                concat!(
                    "alias.build=!f() { ",
                    // Both folders are one private folder of this build, never the leased target.
                    "test \"$CARGO_BUILD_BUILD_DIR\" = \"$CARGO_TARGET_DIR\" && ",
                    "test \"$CARGO_TARGET_DIR\" != \"$FIXTURE_EXPECTED\" && ",
                    "test \"$CARGO_TARGET_DIR\" != caller-target && ",
                    "{ test -z \"$FIXTURE_ROOT\" || case \"$CARGO_TARGET_DIR\" in ",
                    "\"$FIXTURE_ROOT\"/.build-*) true;; *) false;; esac; } && ",
                    "test -d \"$CARGO_TARGET_DIR\" && ",
                    // The build runs under the target's lease: the exclusive one is refused.
                    "{ test -z \"$FIXTURE_LOCK\" || ! flock -n -x \"$FIXTURE_LOCK\" true; } && ",
                    "pwd -P >> \"$FIXTURE_BUILD_DIRS\" && ",
                    "printf '%s\\n' \"$FIXTURE_ARTIFACT\"; }; f"
                ),
            ])
            .env("CARGO_TARGET_DIR", "caller-target")
            .env("CARGO_BUILD_BUILD_DIR", "caller-target")
            .env(
                "FIXTURE_EXPECTED",
                if cfg!(target_os = "linux") {
                    target.clone().into_os_string()
                } else {
                    "caller-target".into()
                },
            )
            .env(
                "FIXTURE_LOCK",
                if cfg!(target_os = "linux") {
                    fixture.join("target.plangraph-lock").into_os_string()
                } else {
                    "".into()
                },
            )
            .env(
                "FIXTURE_ROOT",
                if cfg!(target_os = "linux") {
                    fixture.join("writer-publication-programs").into_os_string()
                } else {
                    "".into()
                },
            )
            .env("FIXTURE_ARTIFACT", &cargo_json)
            .env("FIXTURE_BUILD_DIRS", fixture.join("build-dirs"));
        command
    };
    let staged = prepare_publication(&root, &base, cargo()).unwrap();
    let record: Record = serde_json::from_slice(&fs::read(staged.record()).unwrap()).unwrap();
    // The staged policy is a private copy: the build lease ends with the build, so the legacy
    // hook it starts next can take the exclusive lease of the same target.
    #[cfg(target_os = "linux")]
    assert!(
        crate::cargo_cache::try_exclusive_lease(&target)
            .unwrap()
            .is_some(),
        "the policy build lease is still held by the preparation: {}",
        crate::disk_runtime::lease_holder(&target)
    );
    // The private build folder ends with the preparation.
    #[cfg(target_os = "linux")]
    assert!(
        fs::read_dir(fixture.join("writer-publication-programs")).map_or(true, |left| left
            .flatten()
            .all(|entry| !entry.file_name().to_string_lossy().starts_with(".build-"))),
        "a build folder is left"
    );
    fs::remove_file(&artifact).unwrap();
    assert_eq!(
        fs::read(&record.executable).unwrap(),
        b"protected policy artifact"
    );
    // Policy and CI CLI are both built from the protected base checkout, never the pushed head.
    let built_in: Vec<_> = fs::read_to_string(fixture.join("build-dirs"))
        .unwrap()
        .lines()
        .map(PathBuf::from)
        .collect();
    assert_eq!(built_in.len(), 2);
    for dir in &built_in {
        assert_eq!(dir, &record.checkout.canonicalize().unwrap());
    }
    assert_eq!(git(&record.checkout, &["rev-parse", "HEAD"]), base);
    // The legacy preflight gets the CI CLI built here instead of building it cold.
    assert_eq!(
        fs::read(staged.ci_cli().unwrap()).unwrap(),
        b"protected ci cli artifact"
    );
    let failure = prepare_publication(&root, &base, cargo()).err().unwrap();
    assert!(failure.contains("stage pg-policy"), "{failure}");
    #[cfg(target_os = "linux")]
    assert!(crate::cargo_cache::try_exclusive_lease(&target)
        .unwrap()
        .is_some());
    assert!(verify_preparation(&root, &base, staged.record()).is_ok());
    fs::write(&record.executable, b"tampered policy artifact").unwrap();
    assert_eq!(
        verify_preparation(&root, &base, staged.record())
            .err()
            .as_deref(),
        Some("missing or stale protected policy; retry with the managed pre-push hook")
    );
    assert_eq!(
        Path::new(&git(&record.checkout, &["remote", "get-url", "origin"]))
            .canonicalize()
            .unwrap(),
        upstream.canonicalize().unwrap()
    );
    git(&record.checkout, &["fetch", "-q", "origin", "main"]);
    assert_eq!(git(&record.checkout, &["rev-parse", "FETCH_HEAD"]), base);
    for url in [
        format!("~/{upstream_name}"),
        upstream.to_str().unwrap().to_owned(),
    ] {
        assert_eq!(
            protected_origin(&root, &url)
                .unwrap()
                .canonicalize()
                .unwrap(),
            upstream.canonicalize().unwrap(),
            "{url}"
        );
    }
    for url in [
        "https://example.invalid/repository",
        "file:///fixture/upstream",
        "file:relative/path",
        "file:../remote/path",
        "git@example.invalid:repository",
    ] {
        assert_eq!(protected_origin(&root, url).unwrap().as_os_str(), url);
    }
    assert_eq!(
        default_scrub_words(Some(fixture)).unwrap(),
        fixture.join("xdg/plangraph/scrub-words.txt")
    );
    #[cfg(unix)]
    assert!(python_interpreter(&root, None)
        .unwrap_err()
        .contains("named user has no home directory"));
    // A program built from this commit under the same settings is built once and then reused.
    #[cfg(target_os = "linux")]
    {
        let counts = fixture.join("builds");
        let policy = fixture.join("cached-policy");
        crate::executable_test_support::write_executable(&policy, b"cached policy");
        let ci_cli = fixture.join("cached-ci-cli");
        crate::executable_test_support::write_executable(&ci_cli, b"cached ci cli");
        let script = crate::executable_test_support::write_script(
            fixture,
            "cargo-stub",
            &format!(
                "#!/bin/sh\ncase \"$1\" in -vV) echo stub;; build) echo b >> '{}'; case \"$*\" in *pg-policy*) printf '%s\\n' '{}';; *) printf '%s\\n' '{}';; esac;; esac\n",
                counts.display(),
                artifact_row("pg-policy", &policy),
                artifact_row("plangraph", &ci_cli)
            ),
        );
        let stub = || {
            let mut command = Command::new(&script);
            // The settings of the user's own Cargo must not decide whether the key exists.
            command
                .env("RUSTC", &script)
                .env("CARGO_HOME", fixture.join("cargo-home"))
                .env_remove("RUSTC_WRAPPER")
                .env_remove("RUSTC_WORKSPACE_WRAPPER")
                .env_remove("CARGO_BUILD_RUSTC")
                .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
                .env_remove("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER");
            command
        };
        // The commit carries a Cargo configuration: each preparation checks it out in a new
        // folder, and the second still finds the programs of the first.
        fs::create_dir_all(root.join(".cargo")).unwrap();
        fs::write(root.join(".cargo/config.toml"), "[build]\njobs = 2\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "committed cargo configuration"]);
        let configured = git(&root, &["rev-parse", "HEAD"]);
        let first = prepare_publication(&root, &configured, stub()).unwrap();
        let second = prepare_publication(&root, &configured, stub()).unwrap();
        assert_eq!(fs::read_to_string(&counts).unwrap().lines().count(), 2);
        assert_eq!(
            fs::read(second.ci_cli().unwrap()).unwrap(),
            b"cached ci cli"
        );
        let again: Record = serde_json::from_slice(&fs::read(second.record()).unwrap()).unwrap();
        assert_eq!(fs::read(again.executable).unwrap(), b"cached policy");
        drop((first, second));
    }
    drop(staged);
    assert!(!record.executable.exists());
    assert!(!record.checkout.exists());
}

/// A protected checkout's index holds file times, so the first bounded status does not read every file.
#[test]
fn writer_provenance_checkout_index_carries_file_times() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    fs::write(root.join("one.txt"), "one\n").unwrap();
    fs::write(root.join("two.txt"), "two\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    let checkout = detached(root, &base).unwrap();
    let entries = git(checkout.path(), &["ls-files", "--debug"]);
    assert!(entries.contains("size: 4"), "{entries}");
    assert!(!entries.contains("ctime: 0:0"), "{entries}");
}

/// A status scan that ran out of time asks for a repeat; a changed checkout is still refused as stale.
#[test]
fn writer_provenance_status_timeout_is_not_a_stale_refusal() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    git(root, &["init", "-b", "main"]);
    fs::write(root.join("one.txt"), "one\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    let base = git(root, &["rev-parse", "HEAD"]);
    let checkout = detached(root, &base).unwrap();
    assert!(checkout_unchanged(checkout.path(), Duration::from_secs(20)).unwrap());
    let late = checkout_unchanged(checkout.path(), Duration::ZERO).unwrap_err();
    assert!(
        late.contains("timed out") && !late.contains("stale"),
        "{late}"
    );
    fs::write(checkout.path().join("one.txt"), "changed\n").unwrap();
    assert!(!checkout_unchanged(checkout.path(), Duration::from_secs(20)).unwrap());
}

/// Without a cache folder the build folder is made inside the checkout and is owner-only.
#[cfg(unix)]
#[test]
fn writer_provenance_fallback_build_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".git")).unwrap();
    let folder = private_build_dir(None, root.path()).unwrap();
    assert_eq!(
        fs::metadata(folder.path()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
