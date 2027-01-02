//! Exercise native publication through Git, the legacy phase hook and native preflight.
use super::{git_in, local_base_fixture, Driver, Host};
use pg_worker_core::{
    cargo_build_target::Placement,
    cargo_cache,
    executable_test_support::{write_executable, write_ready_executable},
    writer_publish,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Stdio},
};

const BRANCH: &str = "refs/heads/phase/batch-fixture";
const BRIDGE: &str = "PG_NATIVE_PHASE_FIXTURE_ARGS";
const SOURCE: &str = "rust/pg-policy/src/main.rs";

#[path = "native_writer_phase_push_repair_tests.rs"]
mod repair;

/// Run the checked-in native CI commands behind the fixture CLI executable.
#[test]
fn phase_fixture_cli() {
    let Ok(arguments) = env::var(BRIDGE) else {
        return;
    };
    // SAFETY: the fixture shell provides fd 3 for protocol stdout and discards libtest stdout.
    assert_eq!(
        unsafe { libc::dup2(3, libc::STDOUT_FILENO) },
        libc::STDOUT_FILENO
    );
    let args: Vec<_> = arguments.lines().map(str::to_owned).collect();
    let code = match args[0].as_str() {
        "ci" => plangraph_cli::ci_select::run(&args[1..]),
        "pre-push-open-pr" => plangraph_cli::land::beta_push::gate(&args[1..]),
        "managed-replay" => managed_replay(&args[1..]),
        command => panic!("unexpected fixture CLI command {command}"),
    };
    std::process::exit(code);
}

/// Stage through protected preparation and replay the actual legacy hook on the Git input.
fn managed_replay(args: &[String]) -> i32 {
    let repository = env::current_dir().unwrap();
    let control = Path::new(&env::var_os("PG_NATIVE_PHASE_CONTROL").unwrap()).to_owned();
    assert!(pg_worker_core::lockfile::try_lock(&control)
        .unwrap()
        .is_none());
    advance_main(&control, "advance-main-before-staging");
    let base = writer_publish::resolve_protected_base(&repository).unwrap();
    let lock = cargo_cache::lease_lock_path(Path::new(
        &env::var_os("PLANGRAPH_CARGO_TARGET_DIR").unwrap(),
    ))
    .unwrap();
    let contention = env::var_os("PG_PHASE_BEFORE_STAGING").map(|_| hold_primary(&lock, "-x"));
    if contention.is_some() {
        fs::write(control.with_file_name("phase-contended"), "exclusive\n").unwrap();
    }
    let protected = writer_publish::prepare_publication(&repository, &base, Command::new("cargo"));
    release_primary(contention);
    let protected = protected.unwrap_or_else(|error| panic!("hook policy staging: {error}"));
    writeln!(
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(control.with_file_name("phase-prepared-bases"))
            .unwrap(),
        "{base}"
    )
    .unwrap();
    advance_main(&control, "advance-main-before-legacy");
    let old_hook = env::var_os("PG_PHASE_OLD_COPY").map(|_| hold_primary(&lock, "-s"));
    let output = Command::new(crate::test_python::command().get_program())
        .args(["-E", "-s", "-B"])
        .arg(protected.legacy_hook())
        .args(args)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PLANGRAPH_MANAGED_PUSH_REMOTE", &args[0])
        .env("PLANGRAPH_MANAGED_PUSH_POLICY", protected.record())
        .stdin(Stdio::inherit())
        .output()
        .unwrap();
    release_primary(old_hook);
    let report = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(control.with_file_name("phase-preflight.log"), &report).unwrap();
    eprint!("{report}");
    output.status.code().unwrap_or(1)
}

/// Update the shared tracking ref exactly once from a sibling checkout.
fn advance_main(control: &Path, name: &str) {
    let trigger = control.with_file_name(name);
    let Ok(sibling) = fs::read_to_string(&trigger) else {
        return;
    };
    fs::remove_file(trigger).unwrap();
    git_in(
        Path::new(&sibling),
        &[
            "fetch",
            "-q",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ],
    );
}

/// Acquire a real primary lock in another process and signal readiness before staging starts.
fn hold_primary(lock: &Path, mode: &str) -> std::process::Child {
    let mut child = Command::new("flock")
        .args([mode, "-n"])
        .arg(lock)
        .args(["sh", "-c", "echo ready; read -r release || :"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim_end(), "ready");
    child
}

/// Close the fixture holder's input and reap it before using the primary again.
fn release_primary(holder: Option<std::process::Child>) {
    if let Some(mut holder) = holder {
        drop(holder.stdin.take());
        assert!(holder.wait().unwrap().success());
    }
}

/// Populate the synthetic base with the actual legacy orchestrators and their local fixtures.
fn protected_tree(root: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in [
        "tools/hooks/pre-push",
        "tools/check_file_size.py",
        "tools/split/scrub_check.py",
        "tools/split/make_public.py",
        "tools/preflight.py",
        "tools/pgtest.py",
    ] {
        write_executable(root.join(name), fs::read(source.join(name)).unwrap());
    }
    symlink(source.join("src").canonicalize().unwrap(), root.join("src")).unwrap();
    for name in ["tools/affected_tests.py", "tools/check_changelog_docs.py"] {
        fs::write(root.join(name), []).unwrap();
    }
    fs::write(
        root.join("rust/Cargo.toml"),
        "[workspace]\nmembers = ['pg-policy']\n",
    )
    .unwrap();
    fs::write(
        root.join("rust/pg-policy/Cargo.toml"),
        "[package]\nname = 'pg-policy'\nversion = '0.1.0'\n",
    )
    .unwrap();
    fs::create_dir(root.join("rust/pg-policy/src")).unwrap();
    fs::write(root.join(SOURCE), "fn main() {}\n").unwrap();
    git_in(root, &["add", "--all"]);
    git_in(
        root,
        &[
            "commit",
            "-qm",
            "fixture policy base\n\nWriter: codex run-fixture",
        ],
    );
    git_in(root, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
}

/// Install the local CI bridge and Cargo fixture after the protected base is published.
fn phase_tools(host: &mut Host, tools: &Path, pin: &Placement) {
    let exe = env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let dispatch = format!(
        "export {BRIDGE}=\"$(printf '%s\\n' \"$@\")\"\n\
         exec '{}' --exact {module}::phase_fixture_cli --nocapture 3>&1 >/dev/null\n",
        exe.display()
    );
    write_ready_executable(
        tools.join("plangraph"),
        format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             rust-build|\"\") exit 0 ;;\n\
             esac\n{dispatch}"
        ),
    );
    write_ready_executable(tools.join("gh"), b"#!/bin/sh\nprintf '[]\\n'\n");
    write_ready_executable(
        tools.join("pg-spawnd"),
        format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n\
             'host build-target') printf '%s\\n' '{}' ;;\n\
             *) exit 2 ;;\nesac\n",
            serde_json::to_string(pin).unwrap()
        ),
    );
    let hook = format!(
        "#!/bin/sh\n# {}\n\
         case \"$1\" in\n\
         --managed-version) printf '%s\\n' '{version}'; exit 0 ;;\n\
         --install-managed)\n\
           set -e\n\
           dir=$(git -C \"$2\" rev-parse --absolute-git-dir)/pg-managed-hooks-refreshed\n\
           mkdir \"$dir\"\n\
           cp \"$0\" \"$dir/commit-msg\"\n\
           cp \"$0\" \"$dir/pre-push\"\n\
           printf %s '{version}' > \"$dir/.managed-version\"\n\
           git -C \"$2\" config --worktree core.hooksPath \"$dir\"\n\
           exit 0 ;;\n\
         esac\n\
         case \"$0\" in */pre-push) ;; *) exit 0 ;; esac\n\
         [ \"$#\" -eq 2 ] || exit 0\n\
         export PG_NATIVE_PHASE_CONTROL='{}'\n\
         export PLANGRAPH_CI_BIN='{}' PREFLIGHT_PYTHON='{}'\n\
         export PLANGRAPH_CARGO_TARGET_DIR='{}' CARGO_HOME='{}' RUSTC_WRAPPER=/bin/false\n\
         if [ -f '{tools}/contend-before-staging' ]; then export PG_PHASE_BEFORE_STAGING=1; fi\n\
         unset PREFLIGHT_SKIP PREFLIGHT_FAST PLANGRAPH_SCCACHE PG_JAIL_BIN\n\
         set -- managed-replay \"$@\"\n{dispatch}",
        writer_publish::MANAGED_HOOK_VERSION,
        host.record_path
            .with_file_name("writer-control.lock")
            .display(),
        tools.join("plangraph").display(),
        crate::test_python::command()
            .get_program()
            .to_string_lossy(),
        pin.primary.display(),
        tools.display(),
        version = writer_publish::MANAGED_HOOK_VERSION,
        tools = tools.display(),
    );
    write_ready_executable(tools.join("install-commit-msg"), &hook);
    if host.cwd == host.repo {
        let hooks = git_in(&host.cwd, &["rev-parse", "--git-path", "hooks"]);
        for name in ["commit-msg", "pre-push"] {
            write_ready_executable(Path::new(&hooks).join(name), &hook);
        }
    }
    let primary = &pin.primary;
    let lock = cargo_cache::lease_lock_path(primary).unwrap();
    let slot = pg_worker_core::cargo_run_target::run_target_path(primary, &host.run_id).unwrap();
    let slot_lock = cargo_cache::lease_lock_path(&slot).unwrap();
    write_ready_executable(
        tools.join("cargo"),
        format!(
            r#"#!/bin/sh
case "$1" in
build)
    case " $* " in
      *" --bin commit-msg "*)
        printf '{{"reason":"compiler-artifact","target":{{"name":"commit-msg"}},"executable":"%s"}}\n' '{installer}'
        exit 0 ;;
      *" rust/pg-policy/Cargo.toml "*)
        mode=-x
        if [ "$CARGO_TARGET_DIR" = '{slot}' ] && [ "$(pwd -P)" = '{checkout}' ]; then
          flock -n -s -E 73 '{slot_lock}' true
          [ "$?" = 73 ] || exit 77
          mode=
        else
          [ "$CARGO_TARGET_DIR" = '{primary}' ] || exit 71
        fi ;;
      *) mode=-s ;;
    esac
    if [ -n "$mode" ]; then
      flock -n "$mode" -E 73 '{lock}' true
      [ "$?" = 73 ] || exit 72
    fi
    artifact="$CARGO_TARGET_DIR/debug/pg-policy"
    mkdir -p "$(dirname "$artifact")"
    printf '#!/bin/sh\nexit 0\n' > "$artifact"
    chmod +x "$artifact"
    printf '{{"reason":"compiler-artifact","target":{{"name":"pg-policy","kind":["bin"]}},"executable":"%s"}}\n' "$artifact"
    ;;
clippy|test)
    [ "$CARGO_TARGET_DIR" = '{primary}' ] || exit 74
    flock -n -s -E 73 '{lock}' true
    [ "$?" = 73 ] || exit 75
    if grep -q refuse_fixture pg-policy/src/main.rs; then echo 'fixture Rust check refused'; exit 76; fi
    ;;
fmt|"") exit 0 ;;
*) exit 99 ;;
esac
"#,
            primary = primary.display(),
            lock = lock.display(),
            slot = slot.display(),
            slot_lock = slot_lock.display(),
            checkout = host.cwd.canonicalize().unwrap().display(),
            installer = tools.join("install-commit-msg").display(),
        ),
    );
    symlink(
        crate::test_python::command().get_program(),
        tools.join("python3"),
    )
    .unwrap();
    host.tool_path = env::join_paths([tools, Path::new("/usr/bin"), Path::new("/bin")])
        .unwrap()
        .into_string()
        .unwrap();
}

/// Prepare a native phase writer and its locally pinned Cargo target.
fn phase_fixture(directory: &Path, owned: bool) -> (Host, Placement) {
    phase_fixture_at(directory, owned, None)
}

/// Prepare through the native work-root placement rules when a drive is supplied.
fn phase_fixture_at(directory: &Path, owned: bool, work_root: Option<&Path>) -> (Host, Placement) {
    let mut host = local_base_fixture(directory);
    host.cwd = host.repo.clone();
    host.push_ref = Some(BRANCH.into());
    let tools = directory.join("tools");
    super::super::super::publication_fixture(&host.cwd, &tools);
    protected_tree(&host.cwd);
    if owned {
        host.run_id = "run-localbase".into();
        host.record_path = directory
            .join("runs")
            .join(&host.run_id)
            .join("record.json");
        fs::create_dir_all(host.record_path.parent().unwrap()).unwrap();
        host.cwd = match work_root {
            Some(root) => pg_worker_core::work_disks::prepare_project_root(
                root,
                &pg_worker_core::work_copies::project(&host.repo).unwrap(),
                pg_worker_core::work_disks::CheckoutKind::Runs,
            )
            .unwrap()
            .join(&host.run_id),
            None => host.record_path.with_file_name("worktree"),
        };
        git_in(&host.repo, &["config", "extensions.worktreeConfig", "true"]);
        git_in(
            &host.repo,
            &["worktree", "add", "--detach", host.cwd.to_str().unwrap()],
        );
        git_in(&host.cwd, &["update-ref", &host.base_pin(), "HEAD"]);
    }
    let primary = directory.canonicalize().unwrap().join("target");
    fs::create_dir(&primary).unwrap();
    let pin = Placement::legacy(primary.clone());
    fs::write(
        &host.record_path,
        json!({"run_id": host.run_id, "cargo_build": pin, "cwd": host.cwd, "repo": host.repo})
            .to_string(),
    )
    .unwrap();
    phase_tools(&mut host, &tools, &pin);
    (host, pin)
}

/// Commit a Rust change after the synthetic policy base.
fn commit_fixture(checkout: &Path, source: &str) -> String {
    fs::write(checkout.join(SOURCE), source).unwrap();
    git_in(checkout, &["add", SOURCE]);
    git_in(
        checkout,
        &[
            "commit",
            "-qm",
            "fixture change\n\nWriter: codex run-fixture",
        ],
    );
    let head = git_in(checkout, &["rev-parse", "HEAD"]);
    // The hook holds every writer push to the stored order: review first, then tests.
    let base = git_in(checkout, &["rev-parse", "HEAD~1"]);
    pg_worker_core::review_order::store_review(checkout, &head, &base, "review-fixture", 10.0)
        .unwrap();
    pg_worker_core::review_order::store_tests(checkout, &head, true, 11.0).unwrap();
    head
}

/// Publish a changed Rust file through the real native phase writer and pinned primary target.
#[test]
fn native_phase_push_releases_primary_before_replay() {
    if super::super::super::isolate_publication_fixture() {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let (mut host, pin) = phase_fixture(directory.path(), false);
    let primary = pin.primary;

    let checkout = host.cwd.clone();
    let commit = |source| commit_fixture(&checkout, source);
    let head = commit("fn main() {\n    println!(\"fixture\");\n}\n");
    let origin = directory.path().join("origin.git");
    let published = host.push(&head);
    let report = fs::read_to_string(host.record_path.with_file_name("phase-preflight.log"))
        .unwrap_or_else(|error| {
            panic!("phase replay did not write evidence: {error}; {published:?}")
        });
    assert_eq!(
        published.as_ref().map(Option::as_deref),
        Ok(Some(BRANCH)),
        "{report}"
    );
    assert_terminal_admissions(&report, &primary, "completed");
    assert_eq!(git_in(&origin, &["rev-parse", BRANCH]), head);
    let refused = commit("fn main() {\n    refuse_fixture();\n}\n");
    let error = host.push(&refused).unwrap_err();
    assert!(error.contains("fixture Rust check refused"), "{error}");
    assert_eq!(git_in(&origin, &["rev-parse", BRANCH]), head);
    assert_terminal_admissions(&error, &primary, "child_failed");
    assert!(cargo_cache::try_exclusive_lease(&primary)
        .unwrap()
        .is_some());
    assert!(crate::writer_control::mutation_guard(&host.record_path).is_ok());
}

/// Check that both downstream phases used the fixture's physical primary lock.
fn assert_terminal_admissions(report: &str, primary: &Path, rust_reason: &str) {
    let lock = cargo_cache::lease_lock_path(primary).unwrap();
    let identity = format!("{:x}", Sha256::digest(lock.as_os_str().as_encoded_bytes()));
    for step in ["policy_build", "rust"] {
        let terminal = report
            .lines()
            .filter_map(|line| {
                serde_json::from_str::<Value>(line.strip_prefix("PREFLIGHT_LEASE ")?).ok()
            })
            .find(|row| row["step"] == step && row["phase"] == "terminal")
            .unwrap_or_else(|| panic!("missing {step} terminal row: {report}"));
        assert_eq!(terminal["target_id"], identity);
        assert_eq!(
            terminal["reason"],
            if step == "rust" {
                rust_reason
            } else {
                "completed"
            }
        );
    }
}
