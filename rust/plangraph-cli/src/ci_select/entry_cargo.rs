//! Select Cargo test commands for part entry.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

/// Select explicit Cargo test commands for workspace and standalone crate changes.
pub(super) fn rust_plan(root: &Path, paths: &[String]) -> Result<Vec<Vec<String>>, String> {
    let rust_paths = paths
        .iter()
        .filter(|p| p.starts_with("rust/") || p.as_str() == "rust-toolchain.toml")
        .cloned()
        .collect::<Vec<_>>();
    if rust_paths.is_empty() {
        return referenced_tests(root, paths);
    }
    if rust_paths.iter().any(|p| p == "rust/.config/nextest.toml")
        && !root.join("rust/.config/nextest.toml").is_file()
    {
        return Err("cannot remove the shared nextest deadline config".into());
    }
    let workspace_root = root.join("rust");
    let shared = rust_paths.iter().any(|path| {
        !root
            .join(path)
            .ancestors()
            .skip(1)
            .take_while(|directory| *directory != workspace_root)
            .any(|directory| directory.join("Cargo.toml").is_file())
    });
    let packages = crate::fast_check_packages::packages(root, &rust_paths, shared, false)?;
    let mut workspace = vec!["cargo".into(), "test".into(), "--no-fail-fast".into()];
    let mut standalone = Vec::new();
    for package in packages {
        if package.standalone {
            let worker = package.manifest == "rust/worker/Cargo.toml";
            let spike = package.manifest == "rust/spikes/temporal-spike/Cargo.toml";
            let manifest = root.join(package.manifest).to_string_lossy().into_owned();
            let mut args = vec![
                "cargo".into(),
                "test".into(),
                "--no-fail-fast".into(),
                "--manifest-path".into(),
                manifest,
            ];
            if worker {
                args.extend(["--lib".into(), "--bins".into()]);
            } else if spike {
                args.extend(["--test".into(), "replay".into()]);
            }
            standalone.push(args);
        } else {
            workspace.extend(["-p".into(), package.name]);
        }
    }
    if workspace.len() > 3 {
        standalone.insert(0, workspace);
    }
    Ok(standalone)
}

/// Find integration tests that read a changed Python tool.
fn referenced_tests(root: &Path, paths: &[String]) -> Result<Vec<Vec<String>>, String> {
    let patterns: BTreeSet<_> = paths
        .iter()
        .filter(|p| p.ends_with(".py"))
        .flat_map(|p| {
            [
                p.as_str(),
                Path::new(p)
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .unwrap_or(p),
            ]
        })
        .collect();
    if patterns.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec!["grep", "-lzF"];
    args.extend(patterns.into_iter().flat_map(|pattern| ["-e", pattern]));
    args.extend(["--", ":(glob)rust/**/tests/**/*.rs"]);
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.code() == Some(1) {
        return Ok(vec![]);
    }
    if !output.status.success() {
        return Err("cannot find test files naming the supplied paths".into());
    }
    let mut owners = BTreeMap::<_, Vec<_>>::new();
    let files = String::from_utf8_lossy(&output.stdout);
    for file in files.split_terminator('\0') {
        let (owner, test) = file.split_once("/tests/").ok_or("invalid Rust test path")?;
        owners
            .entry(format!("{owner}/Cargo.toml"))
            .or_default()
            .push(test);
    }
    let packages = crate::fast_check_packages::packages(root, &[], true, false)?;
    let mut commands = BTreeSet::new();
    for (manifest, tests) in owners {
        let package = packages
            .iter()
            .find(|package| package.manifest == manifest)
            .ok_or_else(|| format!("cannot find the Cargo package owning {manifest}"))?;
        let mut args = vec!["cargo".into(), "test".into(), "--no-fail-fast".into()];
        if package.standalone {
            args.extend([
                "--manifest-path".into(),
                root.join(manifest).to_string_lossy().into_owned(),
            ]);
        } else {
            args.extend(["-p".into(), package.name.clone()]);
        }
        if tests.iter().any(|test| test.contains('/')) {
            commands.insert(args);
        } else {
            for test in tests {
                let mut target = args.clone();
                target.extend(["--test".into(), test.trim_end_matches(".rs").to_owned()]);
                commands.insert(target);
            }
        }
    }
    Ok(commands.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keep full-workspace, Temporal worker and replay spike commands in their own Cargo roots.
    #[test]
    fn ci_select_entry_cargo_families() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (path, text) in [
            ("rust/Cargo.toml", "[workspace]\nmembers = ['pg-spawnd']\n"),
            (
                "rust/pg-spawnd/Cargo.toml",
                "[package]\nname = 'pg-spawnd'\n",
            ),
            ("rust/worker/Cargo.toml", "[package]\nname = 'pg-worker'\n"),
            (
                "rust/spikes/temporal-spike/Cargo.toml",
                "[package]\nname = 'temporal-spike'\n",
            ),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let changed = [
            "rust/pg-spawnd/src/lib.rs".into(),
            "rust/worker/src/lib.rs".into(),
            "rust/spikes/temporal-spike/tests/replay.rs".into(),
        ];
        let commands = rust_plan(root, &changed).unwrap();
        assert_eq!(commands.len(), 3);
        assert_eq!(
            commands[0],
            ["cargo", "test", "--no-fail-fast", "-p", "pg-spawnd"]
        );
        assert!(commands[1].ends_with(&["--lib".into(), "--bins".into()]));
        assert!(commands[2].ends_with(&["--test".into(), "replay".into()]));
        let shared = rust_plan(root, &["rust/.config/unowned.toml".into()]).unwrap();
        assert_eq!(
            shared[0],
            ["cargo", "test", "--no-fail-fast", "-p", "pg-spawnd"]
        );
    }

    /// pg-hook installs and runs a Python audit: an edit of either file alone selects its test.
    #[test]
    fn ci_select_entry_cargo_python_audit() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = ["-p", "pg-hook", "--test", "prod_audit_detached"].map(String::from);
        for file in ["drift.py", "head_audit.py"] {
            let changed = [format!("src/plangraph/fleet_sync/{file}")];
            let commands = rust_plan(&root, &changed).unwrap();
            assert!(
                commands.iter().any(|args| args.ends_with(&target)),
                "{file}: {commands:?}"
            );
        }
    }

    /// A nested standalone crate owns its files even under a workspace member.
    #[test]
    fn ci_select_entry_cargo_nested_standalone() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let write = |path: &str, content| {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, content).unwrap();
        };
        write("rust/Cargo.toml", "[workspace]\nmembers = ['parent']");
        write("rust/parent/Cargo.toml", "[package]\nname = 'parent'");
        let manifest = "rust/parent/supervisor/Cargo.toml";
        write(manifest, "[workspace]\n[package]\nname = 'supervisor'");
        write("rust/worker/Cargo.toml", "[package]\nname = 'pg-worker'");
        write(
            "rust/spikes/temporal-spike/Cargo.toml",
            "[package]\nname = 'temporal-spike'",
        );
        let commands = rust_plan(root, &["rust/parent/supervisor/src/lib.rs".into()]).unwrap();
        assert_eq!(
            commands,
            [[
                "cargo",
                "test",
                "--no-fail-fast",
                "--manifest-path",
                root.join(manifest).to_str().unwrap()
            ]]
        );
        assert_eq!(
            rust_plan(root, &["rust/.config/nextest.toml".into()]).unwrap_err(),
            "cannot remove the shared nextest deadline config"
        );
    }
}
