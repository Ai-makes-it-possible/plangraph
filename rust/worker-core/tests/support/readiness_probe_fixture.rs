//! Portable Codex stand-in for the readiness command.
use pg_worker_core::host_readiness::{Native, Probe, Runner, WRITER_SANDBOX};
use std::{env, fs, path::Path, process::Command};

/// Check the launch profile, then run the real readiness child on synthetic data.
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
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
    let mut command = Command::new(&child[0]);
    command.args(&child[1..]);
    if child[1] != "--child-read-denial" {
        assert_eq!(options[2], r#"sandbox_mode="workspace-write""#);
        assert!(matches!(
            child[1].as_str(),
            "--child-start" | "--child-commit"
        ));
        assert!(command.status().unwrap().success());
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
    let configured = env::var_os("FIXTURE_BOUNDARY").unwrap();
    let configured = Path::new(&configured);
    let boundary = configured.canonicalize().unwrap();
    let project = Path::new(&env::var_os("FIXTURE_PROJECT").unwrap())
        .canonicalize()
        .unwrap();
    assert_eq!(env::current_dir().unwrap().canonicalize().unwrap(), project);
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
    let behavior = env::var("FIXTURE_BEHAVIOR").unwrap();
    if behavior == "control" {
        fs::remove_file(&child[2]).unwrap();
    }
    let hidden = marker.with_extension("hidden");
    if behavior != "readable" {
        fs::rename(marker, &hidden).unwrap();
    }
    let status = command.status().unwrap();
    match behavior.as_str() {
        "readable" => {}
        "removed" => fs::remove_file(hidden).unwrap(),
        "replaced" => {
            fs::write(marker, fs::read(&hidden).unwrap()).unwrap();
            fs::remove_file(hidden).unwrap();
        }
        _ => fs::rename(hidden, marker).unwrap(),
    }
    std::process::exit(status.code().unwrap_or(1));
}
