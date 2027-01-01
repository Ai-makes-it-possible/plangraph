//! Portable Codex stand-in for the readiness command.
use pg_worker_core::host_readiness::{Native, Probe, Runner, WRITER_SANDBOX};
use std::{env, fs, path::Path, process::Command};

/// Check the launch profile, then run the real readiness child on synthetic data.
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    if args[0] == "--fixture-check-environment" {
        assert_fixture_environment();
        let status = Command::new(&args[1]).args(&args[2..]).status().unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    if args[0] == "ordinary" {
        let mut native = Native {
            codex: env::current_exe().unwrap(),
            executable: args[1].clone().into(),
            tool_path: None,
        };
        for probe in [Probe::Version, Probe::Sandbox, Probe::Commit] {
            native
                .probe(probe, Path::new(&args[2]), WRITER_SANDBOX)
                .unwrap();
        }
        return;
    }
    if args == ["--version"] {
        return;
    }
    let [options, child] = args.split(|arg| arg == "--").collect::<Vec<_>>()[..] else {
        panic!("missing child {args:?}");
    };
    assert_eq!(options[0], "sandbox");
    if child[1] != "--child-read-denial" {
        assert_eq!(options[2], r#"sandbox_mode="workspace-write""#);
        assert!(matches!(
            child[1].as_str(),
            "--child-start" | "--child-commit"
        ));
        assert!(Command::new(&child[0])
            .args(&child[1..])
            .status()
            .unwrap()
            .success());
        return;
    }
    assert_eq!(options[2], r#"default_permissions="writer""#);
    assert_eq!(options[4], "permissions.writer.network.enabled=true");
    let table: toml::Table = options[6]
        .strip_prefix("permissions.writer.filesystem=")
        .map(|table| format!("rules={table}"))
        .unwrap()
        .parse()
        .unwrap();
    let rules = table["rules"].as_table().unwrap();
    let marker = Path::new(&child[3]);
    let home = env::var_os("HOME").unwrap();
    let configured = Path::new(&home).join(".config/plangraph");
    let boundary = configured.canonicalize().unwrap();
    let project = env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(
        project,
        Path::new(&home).join("project").canonicalize().unwrap()
    );
    assert_eq!(
        Path::new(&env::var_os("CODEX_HOME").unwrap())
            .canonicalize()
            .unwrap(),
        project.join("real-codex").canonicalize().unwrap()
    );
    assert!(marker.starts_with(&boundary));
    assert_eq!(rules[boundary.to_str().unwrap()].as_str(), Some("none"));
    assert_eq!(rules[configured.to_str().unwrap()].as_str(), Some("none"));
    assert!(!rules.contains_key(marker.to_str().unwrap()));
    #[cfg(unix)]
    let homes = ["linked-codex", "real-codex"];
    #[cfg(not(unix))]
    let homes = ["real-codex"];
    for home in homes {
        let auth = project.join(home).join("auth.json");
        assert_eq!(rules[auth.to_str().unwrap()].as_str(), Some("none"));
    }
    for path in ["selected-reader", "principal-stand-in"] {
        let path = project.join(path);
        assert_eq!(rules[path.to_str().unwrap()].as_str(), Some("none"));
    }
    let supplemental = child.get(4).map(Path::new);
    let supplemental_boundary = supplemental.map(|marker| {
        let dir = Path::new(&home).join("plangraph-denial-probe");
        let canonical = dir.canonicalize().unwrap();
        assert!(marker.starts_with(&canonical));
        assert_eq!(rules[canonical.to_str().unwrap()].as_str(), Some("none"));
        assert!(!rules.contains_key(marker.to_str().unwrap()));
        canonical
    });
    let behavior = fs::read_to_string(project.join("fixture-behavior")).unwrap();
    if behavior == "unsupported" {
        std::process::exit(78);
    }

    let fixture_exe = env::current_exe().unwrap();
    let status = if behavior == "readable" {
        Command::new(&fixture_exe)
            .arg("--fixture-check-environment")
            .args(child)
            .status()
            .unwrap()
    } else {
        let jail = fs::read_to_string(project.join("fixture-jail")).unwrap();
        let mut command = Command::new(jail);
        for dir in ["/lib", "/lib64", "/usr/lib", "/usr/lib64"] {
            if Path::new(dir).is_dir() {
                command.arg("--ro").arg(dir);
            }
        }
        let probe_exe = Path::new(&child[0]).canonicalize().unwrap();
        for executable in [&fixture_exe, &probe_exe] {
            command.arg("--ro").arg(executable.parent().unwrap());
        }
        command
            .arg("--ro")
            .arg(&child[2])
            .arg("--deny-read")
            .arg(&boundary);
        if let Some(dir) = supplemental_boundary {
            let rule = if behavior == "supplemental-readable" {
                "--ro"
            } else {
                "--deny-read"
            };
            command.arg(rule).arg(dir);
        }
        command
            .arg("--")
            .arg(&fixture_exe)
            .arg("--fixture-check-environment")
            .args(child)
            .status()
            .unwrap()
    };

    // Change the host marker only after genuine denial, to exercise the parent's identity guard.
    if status.success() {
        match behavior.as_str() {
            "removed" => fs::remove_file(marker).unwrap(),
            "replaced" => {
                let replacement =
                    tempfile::NamedTempFile::new_in(marker.parent().unwrap()).unwrap();
                fs::write(replacement.path(), fs::read(marker).unwrap()).unwrap();
                replacement.persist(marker).unwrap();
            }
            _ => {}
        }
    }
    std::process::exit(status.code().unwrap_or(1));
}

/// Verify the inherited environment of the process that launches the real probe child.
fn assert_fixture_environment() {
    for name in ["OPENAI_API_KEY", "PG_KEEPER_TOKEN"] {
        assert!(
            env::var_os(name).is_none(),
            "parent fixture variable crossed: {name}"
        );
    }
}
