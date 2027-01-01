//! CLI bridge for both check/write and the spawner's in-memory registry callers.

use crate::host_projection as projection;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{sync::mpsc, thread, time::Duration};

/// The publisher a read-only listing names. No file can be below this device, so nothing
/// publishes through it; the projection of the registry reads only and finds its own helper.
pub const NO_PUBLISHER: &str = "/dev/null/read-only";
const MODES: &str =
    "genconfig requires check, write, generate, sources, sources-or-empty, or only-host";
const SOURCES_TIMEOUT: Duration = Duration::from_secs(30);
type Route = Map<String, Value>;
type SourceMaps = (
    BTreeMap<String, Option<Route>>,
    BTreeMap<String, Vec<Route>>,
);

/// Run the fleet-sync projection command with the normal config directory fallback.
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    match execute(args, io::stdin().lock(), &mut io::stdout().lock()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// Accept an explicit registry path or stdin, and keep the output directory independent.
fn execute(
    args: impl IntoIterator<Item = OsString>,
    input: impl io::Read,
    out: &mut impl Write,
) -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = args.into_iter();
    let mode = args.next().ok_or(MODES)?;
    let mode = mode.to_str().ok_or("invalid genconfig operation")?;
    if mode == "generate" {
        if args.next().is_some() {
            return Err("genconfig generate takes JSON on stdin".into());
        }
        let registry = projection::read_registry(input)?;
        serde_json::to_writer(out, &projection::generate(&registry)?)?;
        return Ok(0);
    }
    if mode == "only-host" {
        let name = args
            .next()
            .ok_or("genconfig only-host takes a computer name")?;
        let name = name.to_str().ok_or("invalid computer name")?;
        let hosts: Map<String, Value> = serde_json::from_reader(input)?;
        let kept: Map<String, Value> = hosts.into_iter().filter(|(id, _)| id == name).collect();
        serde_json::to_writer(out, &kept)?;
        return Ok(0);
    }
    if !matches!(mode, "check" | "write" | "sources" | "sources-or-empty") {
        return Err(MODES.into());
    }
    let mut directory = None;
    let mut registry = None;
    let mut checkout = None;
    let mut status_json = false;
    while let Some(flag) = args.next() {
        let target = match flag.to_str() {
            Some("--directory") => &mut directory,
            Some("--registry") => &mut registry,
            Some("--checkout") if mode == "sources-or-empty" => &mut checkout,
            Some("--status-json") if matches!(mode, "check" | "write") && !status_json => {
                status_json = true;
                continue;
            }
            _ => return Err("invalid genconfig option".into()),
        };
        let value = args.next().ok_or("genconfig option requires a path")?;
        *target = Some(PathBuf::from(value));
    }
    let directory = match directory.filter(|path| !path.as_os_str().is_empty()) {
        Some(path) => path,
        None => projection::config_dir(&std::env::home_dir().unwrap_or_default()),
    };
    let registry = registry.unwrap_or_else(|| directory.join("hosts.json"));
    if let Some(checkout) = checkout {
        let helper = source_helper(
            std::env::var_os("PLANGRAPH_LIFECYCLE_PUBLISHER"),
            std::env::var_os("PATH").as_deref(),
            std::env::home_dir().as_deref(),
            &checkout,
        );
        let maps = helper
            .and_then(|helper| read_helper_sources(&helper, &registry, SOURCES_TIMEOUT))
            .unwrap_or_default();
        serde_json::to_writer(out, &maps)?;
        return Ok(0);
    }
    if mode == "sources-or-empty" {
        serde_json::to_writer(out, &sources_or_empty(registry))?;
        return Ok(0);
    }
    let data = if registry == std::path::Path::new("-") {
        projection::read_registry(input)
    } else {
        projection::read_file(&registry)
    };
    if mode == "sources" {
        serde_json::to_writer(out, &projection::remote_sources(&data?)?)?;
        return Ok(0);
    }
    let write = mode == "write";
    let changed = data.and_then(|data| projection::sync(&data, &directory, write));
    if status_json {
        let status = match changed {
            Ok(paths) => i32::from(!write && !paths.is_empty()),
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
        serde_json::to_writer(out, &status)?;
        Ok(0)
    } else {
        let changed = changed?;
        projection::report(&changed, out)?;
        Ok(i32::from(!write && !changed.is_empty()))
    }
}

/// Resolve the installed publisher or the same helper locations as fleet projection.
fn source_helper(
    publisher: Option<OsString>,
    path: Option<&OsStr>,
    home: Option<&Path>,
    checkout: &Path,
) -> Option<PathBuf> {
    publisher
        .filter(|path| !path.is_empty() && path != NO_PUBLISHER)
        .map(PathBuf::from)
        .or_else(|| crate::env_check::find_cli("pg-spawnd", path))
        .or_else(|| {
            home.filter(|home| !home.as_os_str().is_empty())
                .map(|home| home.join(".local/bin"))
                .into_iter()
                .chain([checkout.join("rust/target/release")])
                .flat_map(|dir| [dir.join("pg-spawnd"), dir.join("pg-spawnd.exe")])
                .find(|path| path.is_file() && crate::env_check::is_executable(path))
        })
}

/// Capture the helper without waiting on inherited pipes and accept only usable route maps.
fn read_helper_sources(helper: &Path, registry: &Path, timeout: Duration) -> Option<SourceMaps> {
    let mut command = Command::new(helper);
    command
        .args(["genconfig", "sources-or-empty", "--registry"])
        .arg(registry)
        .stdin(Stdio::null());
    let output = crate::host_command::capture_with_environment(&mut command, timeout).ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// Bound the optional lookup so ps can use its configured routes when projection is unavailable.
fn sources_or_empty(registry: PathBuf) -> [Value; 2] {
    let (send, receive) = mpsc::channel();
    let lookup = thread::Builder::new().spawn(move || {
        if registry.is_file() {
            let sources =
                projection::read_file(&registry).and_then(|data| projection::remote_sources(&data));
            let _ = send.send(sources);
        }
    });
    if lookup.is_ok() {
        if let Ok(Ok(mut sources)) = receive.recv_timeout(SOURCES_TIMEOUT) {
            return [sources["names"].take(), sources["targets"].take()];
        }
    }
    [json!({}), json!({})]
}

/// A stalled helper is stopped before it can publish a seemingly valid reply.
#[cfg(unix)]
#[test]
fn optional_source_helper_is_bounded() {
    let fixture = tempfile::tempdir().unwrap();
    let helper = fixture.path().join("helper");
    crate::executable_test_support::write_private_executable(
        &helper,
        "#!/bin/sh\n/bin/sleep 2\nprintf '%s\\n' '[{\"late\":{}},{}]'\n",
    );
    assert!(read_helper_sources(&helper, fixture.path(), Duration::from_millis(80)).is_none());
}

/// The single-line Python bridge receives a JSON status for both clean and drifted checks.
#[test]
fn in_memory_genconfig_bridge_reports_write_and_check_status() {
    let dir = tempfile::tempdir().unwrap();
    let run = |verb: &str, registry: &[u8]| {
        let args = [
            verb.into(),
            "--directory".into(),
            dir.path().as_os_str().to_owned(),
            "--registry".into(),
            "-".into(),
            "--status-json".into(),
        ];
        let mut out = Vec::new();
        let code = execute(args, registry, &mut out).unwrap();
        (code, serde_json::from_slice::<i32>(&out).unwrap())
    };
    let empty = br#"{"hosts":[]}"#;
    assert_eq!(run("check", empty), (0, 1));
    assert_eq!(run("write", empty), (0, 0));
    assert_eq!(run("check", empty), (0, 0));
    assert_eq!(run("write", b"invalid JSON"), (0, 1));
}

/// A card that names one computer leaves that computer as the only placement candidate.
#[test]
fn only_host_keeps_the_named_computer_and_nothing_else() {
    let hosts = br#"{"a":{"ssh":"a"},"b":{"ssh":"b"}}"#;
    let run = |args: &[&str], input: &[u8]| {
        let mut out = Vec::new();
        let code = execute(args.iter().map(OsString::from), input, &mut out);
        (
            code.map_err(|e| e.to_string()),
            String::from_utf8(out).unwrap(),
        )
    };
    assert_eq!(
        run(&["only-host", "b"], hosts),
        (Ok(0), r#"{"b":{"ssh":"b"}}"#.to_owned())
    );
    // A name the map does not hold leaves no candidate: the start is refused, not widened.
    assert_eq!(run(&["only-host", "c"], hosts), (Ok(0), "{}".to_owned()));
    assert!(run(&["only-host"], hosts).0.is_err());
    assert!(run(&["only-host", "a"], b"not json").0.is_err());
}

/// Optional source lookup keeps configured routes usable when the registry cannot be read.
#[test]
fn optional_remote_sources_return_empty_maps_for_unavailable_registries() {
    let dir = tempfile::tempdir().unwrap();
    let registry = dir.path().join("hosts.json");
    let args = [
        "sources-or-empty".into(),
        "--registry".into(),
        registry.as_os_str().to_owned(),
    ];
    let run = || {
        let mut out = Vec::new();
        assert_eq!(execute(args.clone(), &[][..], &mut out).unwrap(), 0);
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()
    };
    assert_eq!(run(), json!([{}, {}]));
    std::fs::create_dir(&registry).unwrap();
    assert_eq!(run(), json!([{}, {}]));
    std::fs::remove_dir(&registry).unwrap();
    for invalid in ["{", r#"{"hosts":false}"#] {
        std::fs::write(&registry, invalid).unwrap();
        assert_eq!(run(), json!([{}, {}]));
    }
}

/// A read-only listing keeps the registry's checkout paths: the installed helper projects them.
#[cfg(unix)]
#[test]
fn the_read_only_publisher_leaves_the_projection_to_the_installed_helper() {
    let fixture = tempfile::tempdir().unwrap();
    let helper = fixture.path().join("pg-spawnd");
    crate::executable_test_support::write_private_executable(&helper, "#!/bin/sh\n");
    let path = Some(fixture.path().as_os_str());
    let found = |publisher: &str| source_helper(Some(publisher.into()), path, None, fixture.path());
    assert_eq!(found(NO_PUBLISHER), Some(helper));
    assert_eq!(found("/named/helper"), Some("/named/helper".into()));
}
