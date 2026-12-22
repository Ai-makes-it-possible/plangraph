use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// Provide the isolated pytest probe while delegating the affected script to fixture Python.
pub(super) fn install_pytest_fixture(scratch: &Path) -> PathBuf {
    let source = scratch.join("fixture_pytest.rs");
    let binary = scratch.join(format!("fixture-pytest{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        &source,
        r#"fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let empty_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    if args == ["-I", "-m", "pytest", "--version", "-c", empty_config, "--noconftest"] {
        return;
    }
    assert!(args.first().is_some_and(|arg| arg == "tools/affected_tests.py"), "{args:?}");
    if let Ok(expected) = std::env::var("FIXTURE_AFFECTED_PATHS") {
        let paths: Vec<_> = args.windows(2)
            .filter(|pair| pair[0] == "--changed")
            .map(|pair| pair[1].to_str().unwrap())
            .collect();
        assert_eq!(paths, expected.split_whitespace().collect::<Vec<_>>());
        assert!(args.iter().any(|arg| arg == "--run"));
        assert!(paths.iter().all(|path| std::path::Path::new(path).is_file()));
    }
    let python = std::env::var_os("FIXTURE_POLICY_PYTHON").expect("fixture interpreter");
    let status = std::process::Command::new(python).args(args).status().unwrap();
    std::process::exit(status.code().unwrap_or(1));
}
"#,
    )
    .unwrap();
    let compiler = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(compiler)
        .arg("--edition=2021")
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    binary
}
