use super::*;
use crate::fast_check_packages::Tree;
use std::collections::BTreeSet;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository with one workspace member, a standalone crate, the worker workspace and a spike.
fn repository(extra: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut files = vec![
        (
            "rust/Cargo.toml",
            "[workspace]\nmembers = [\"core\"]\nexclude = [\"spikes\"]\n",
        ),
        ("rust/core/Cargo.toml", "[package]\nname = \"core\"\n"),
        ("rust/core/src/lib.rs", "#[test]\nfn core_unit() {}\n"),
        (
            "rust/supervisor/Cargo.toml",
            "[package]\nname = \"pg-session-supervisor\"\n",
        ),
        (
            "rust/supervisor/src/main.rs",
            "#[test]\nfn supervisor_unit() {}\n",
        ),
        (
            "rust/worker/Cargo.toml",
            "[package]\nname = \"pg-worker\"\n",
        ),
        ("rust/worker/src/lib.rs", "#[test]\nfn worker_unit() {}\n"),
        (
            "rust/spikes/temporal-spike/Cargo.toml",
            "[package]\nname = \"temporal-spike\"\n",
        ),
        (
            "rust/spikes/temporal-spike/src/tls.rs",
            "#[test]\nfn tls_unit() {}\n",
        ),
        (
            "rust/spikes/temporal-spike/tests/replay.rs",
            "#[test]\nfn replay() {}\n",
        ),
    ];
    files.extend_from_slice(extra);
    for (path, text) in files {
        let file = dir.path().join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "fixture"]);
    dir
}

fn commands(root: &Path, paths: &[String], outside_archive: bool) -> Vec<Vec<String>> {
    let tree = Tree::open(root, "HEAD").unwrap();
    let mut packages = tree.packages(paths, true, false).unwrap();
    if outside_archive {
        packages.retain(|package| !package.archive_covers());
    }
    super::super::affected_cargo_steps(root, paths, &BTreeSet::new(), &packages)
        .into_iter()
        .map(|step| step.args)
        .collect()
}

fn names(commands: &[Vec<String>]) -> BTreeSet<String> {
    commands
        .iter()
        .flat_map(|args| {
            args.windows(2)
                .filter(|pair| pair[0] == "-p")
                .map(|pair| pair[1].clone())
        })
        .collect()
}

#[test]
fn the_serial_plan_is_the_archive_jobs_plus_the_steps_kept_outside_them() {
    let repo = repository(&[]);
    let root = repo.path();
    let wide = [
        "rust/core/src/lib.rs",
        "rust/supervisor/src/main.rs",
        "rust/worker/src/lib.rs",
        "rust/spikes/temporal-spike/src/tls.rs",
    ]
    .map(String::from);
    let serial = commands(root, &wide, false);
    let kept = commands(root, &wide, true);
    let archived: BTreeSet<_> = ["core", "pg-worker", "pg-spawnd"].map(String::from).into();
    assert_eq!(
        names(&serial),
        names(&kept)
            .union(&archived)
            .cloned()
            .collect::<BTreeSet<_>>()
    );
    // Each crate the archive jobs do not run keeps its own steps, the spike's TLS tests among them.
    assert_eq!(
        names(&kept),
        ["pg-session-supervisor", "temporal-spike"]
            .map(String::from)
            .into()
    );
    let kept_all: Vec<_> = serial
        .iter()
        .filter(|args| !archived.iter().any(|name| args.contains(name)))
        .cloned()
        .collect();
    assert_eq!(kept, kept_all);
    assert!(kept
        .iter()
        .any(|args| args.iter().any(|arg| arg == "tls_unit")));
    assert!(runs_outside_archive(root, "HEAD", &wide).unwrap());
    // A plan of archived crates alone keeps nothing.
    let only = ["rust/core/src/lib.rs".to_string()];
    assert!(commands(root, &only, true).is_empty());
    assert!(!runs_outside_archive(root, "HEAD", &only).unwrap());
}

#[test]
fn a_manifest_link_or_a_member_outside_the_tree_is_not_read() {
    let repo = repository(&[]);
    let root = repo.path();
    let secret = root.join("secret.toml");
    std::fs::write(&secret, "token = \"hunter2\"\n[").unwrap();
    std::fs::remove_file(root.join("rust/core/Cargo.toml")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&secret, root.join("rust/core/Cargo.toml")).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "link"]);
    let paths = ["rust/core/src/lib.rs".to_string()];
    let error = rust_test_programs(root, "HEAD", &paths).unwrap_err();
    assert!(!error.contains("hunter2"), "{error}");
    let outside = repository(&[(
        "rust/Cargo.toml",
        "[workspace]\nmembers = [\"core\", \"../../etc\"]\n",
    )]);
    let error = rust_test_programs(outside.path(), "HEAD", &paths).unwrap_err();
    assert!(error.contains("outside the tree"), "{error}");
}

#[test]
fn a_broken_manifest_is_named_without_its_text() {
    let repo = repository(&[("rust/core/Cargo.toml", "[package]\nname = \"hunter2\n")]);
    let paths = ["rust/core/src/lib.rs".to_string()];
    let error = rust_test_programs(repo.path(), "HEAD", &paths).unwrap_err();
    assert!(error.contains("rust/core/Cargo.toml"), "{error}");
    assert!(!error.contains("hunter2"), "{error}");
}

#[test]
fn declared_binaries_count_as_programs() {
    let repo = repository(&[(
        "rust/core/Cargo.toml",
        "[package]\nname = \"core\"\n[[bin]]\nname = \"a\"\npath = \"tools/a.rs\"\n[[bin]]\nname = \"b\"\npath = \"tools/b.rs\"\n[[bin]]\nname = \"c\"\npath = \"src/bin/c.rs\"\n",
    )]);
    let paths = ["rust/core/src/lib.rs".to_string()];
    // The library and the two binaries outside the file layout.
    assert_eq!(rust_test_programs(repo.path(), "HEAD", &paths), Ok(3));
}
