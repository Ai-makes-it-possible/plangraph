//! Pilot commands and ordered, value-free verification records.

#[path = "setup.rs"]
mod setup;
#[path = "validation.rs"]
mod validation;

use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

type Settings = BTreeMap<OsString, OsString>;
const USAGE: &str = "pg-pilot-preflight preflight | setup-repo DIRECTORY | verify --temporal-db FILE --jail-bin FILE --repo DIRECTORY";

/// Load process settings and dispatch one documented subcommand.
pub(super) fn run() -> u8 {
    let settings = env::vars_os().collect();
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [arg] | [_, arg] if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            0
        }
        [arg] if arg == "preflight" => u8::from(!validation::preflight(&settings)) * 2,
        [arg, path] if arg == "setup-repo" => match setup::setup_repo(Path::new(path), &settings) {
            Ok((repo, allow)) => {
                println!("OK setup-repo repo={repo:?} allowlist={allow:?}");
                0
            }
            Err(reason) => {
                emit("setup-repo", false, reason);
                2
            }
        },
        [arg, flags @ ..] if arg == "verify" => {
            if let Some([db, jail, repo]) = verify_paths(flags) {
                u8::from(!verify(&settings, db, jail, repo, validation::persistent)) * 2
            } else {
                emit("verify", false, USAGE);
                2
            }
        }
        _ => {
            emit("usage", false, USAGE);
            2
        }
    }
}

/// Parse the three named verification paths without echoing user input.
fn verify_paths(flags: &[OsString]) -> Option<[&Path; 3]> {
    let mut paths = [None; 3];
    let (pairs, remainder) = flags.as_chunks::<2>();
    if !remainder.is_empty() || pairs.len() != paths.len() {
        return None;
    }
    for pair in pairs {
        let i = match pair[0].to_str()? {
            "--temporal-db" => 0,
            "--jail-bin" => 1,
            "--repo" => 2,
            _ => return None,
        };
        paths[i] = Some(Path::new(&pair[1]));
    }
    Some([paths[0]?, paths[1]?, paths[2]?])
}

/// Emit one check record using static reasons.
fn emit(check: &str, good: bool, detail: &str) -> bool {
    println!("{} {check} {detail}", if good { "OK" } else { "REFUSE" });
    good
}

/// Resolve a setting as UTF-8; missing and unreadable values fail validation.
fn setting<'a>(settings: &'a Settings, key: &str) -> &'a str {
    settings
        .get(OsStr::new(key))
        .and_then(|value| value.to_str())
        .unwrap_or_default()
}

/// Build a child command without inheriting credentials or caller Git settings.
fn clean_command(program: impl AsRef<OsStr>, settings: &Settings, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env(
            "PATH",
            settings
                .get(OsStr::new("PATH"))
                .map(OsString::as_os_str)
                .unwrap_or_else(|| OsStr::new("/usr/bin:/bin")),
        )
        .env("LANG", "C.UTF-8")
        .env("TERM", "dumb")
        .env("HOME", home)
        .stdin(Stdio::null());
    cmd
}

/// Capture bounded output without logging diagnostics from the child.
fn capture(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    let end = Instant::now() + timeout;
    pg_worker_core::host_command::capture_until(cmd, Some((end, end)), &mut false, false, Ok)
}

/// Run a version probe or check with its own writable, disposable HOME.
fn private_command(
    program: impl AsRef<OsStr>,
    args: &[&str],
    cwd: Option<&Path>,
    settings: &Settings,
) -> io::Result<Output> {
    let parent = tempfile::tempdir()?;
    let home = parent.path().join("home");
    fs::create_dir(&home)?;
    let original = fs::File::open(&home)?;
    let mut cmd = clean_command(program, settings, &home);
    cmd.args(args);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let result = capture(&mut cmd, Duration::from_secs(10));
    // Restore write access through the original descriptor, even if the path was replaced.
    if let Ok(parent_mode) = parent.path().metadata() {
        let _ = original.set_permissions(parent_mode.permissions());
    }
    result
}

/// Inspect active Git settings in the operator's HOME with only Git config variables.
fn git_auth(repo: &Path, settings: &Settings) -> bool {
    let Ok(repo) = repo.canonicalize() else {
        return false;
    };
    let home = Path::new(setting(settings, "HOME"));
    if !home.is_absolute() {
        return false;
    }
    let probe = |args: &[&str]| {
        let mut cmd = clean_command("git", settings, home);
        for (key, value) in settings {
            let key_str = key.to_string_lossy();
            if matches!(
                key_str.as_ref(),
                "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_SYSTEM"
                    | "GIT_CONFIG_NOSYSTEM"
                    | "GIT_CONFIG_COUNT"
                    | "XDG_CONFIG_HOME"
            ) || key_str.starts_with("GIT_CONFIG_KEY_")
                || key_str.starts_with("GIT_CONFIG_VALUE_")
            {
                cmd.env(key, value);
            }
        }
        capture(cmd.current_dir(&repo).args(args), Duration::from_secs(10))
    };
    let top = probe(&["rev-parse", "--show-toplevel"]);
    let helper = probe(&["config", "--get-regexp", r"^credential(\..*)?\.helper$"]);
    let remotes = probe(&["remote"]);
    use std::os::unix::ffi::OsStrExt;
    top.is_ok_and(|out| {
        out.status.success() && out.stdout.strip_suffix(b"\n") == Some(repo.as_os_str().as_bytes())
    }) && helper.is_ok_and(|out| out.status.code() == Some(1))
        && remotes
            .is_ok_and(|out| out.status.success() && out.stdout.iter().all(u8::is_ascii_whitespace))
}

/// Run five checks in order. A refusal records skips for every remaining check.
fn verify(
    settings: &Settings,
    db: &Path,
    jail: &Path,
    repo: &Path,
    persistent: impl Fn(&Path) -> bool,
) -> bool {
    let mut failed = None;
    let mut check = |name, probe: &mut dyn FnMut() -> bool, detail| {
        if let Some(reason) = failed {
            println!("SKIP {name} not run: {reason} failed");
        } else if !{
            let good = probe();
            emit(
                name,
                good,
                if good { detail } else { "verification failed" },
            )
        } {
            failed = Some(name);
        }
    };
    check(
        "persistence",
        &mut || persistent(db),
        "regular persistent writable database",
    );
    check(
        "auth",
        &mut || {
            validation::credential_valid(settings)
                && validation::card_keys_valid(setting(settings, "PG_CARD_ALLOWLIST"))
                && git_auth(repo, settings)
        },
        "token mode checked; no credential helper or remote",
    );
    check(
        "jail",
        &mut || validation::executable(jail),
        "regular executable; CLI has no help probe",
    );
    check(
        "pins",
        &mut || {
            validation::pins(setting(settings, "PG_HARNESS_VERSIONS")).is_some_and(|pins| {
                pins.iter().all(|(name, version)| {
                    private_command(name, &["--version"], None, settings).is_ok_and(|output| {
                        output.status.success()
                            && std::str::from_utf8(&output.stdout).is_ok_and(|stdout| {
                                let stdout = stdout.trim();
                                stdout == *version || stdout == format!("{name} {version}")
                            })
                    })
                })
            })
        },
        "all version pins match",
    );
    check(
        "checks",
        &mut || {
            repo.canonicalize().is_ok_and(|repo: PathBuf| {
                private_command(repo.join("check.sh"), &[], Some(&repo), settings)
                    .is_ok_and(|output| output.status.success())
            })
        },
        "check.sh exited zero",
    );
    failed.is_none()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
