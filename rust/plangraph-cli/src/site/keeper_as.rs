//! `plangraph keeper --as ROLE ARGS...`: the keeper client as one principal. URL, token file
//! and timeout come from `[keeper]` and `[keeper.profiles.ROLE]` of the site config, so a
//! role is a config profile instead of a wrapper script per role. Definition previews and
//! deployment-aware client verbs run through the current binary. A relative
//! `--file` argument is resolved from the caller's directory first. Exit 124 means timeout.
use super::config::{expand, SiteConfig};
use crate::feeder::Env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

mod deps;
mod router_write;
pub(super) use deps::dependency;
pub(super) use router_write::{evidence, lift};

pub const TIMEOUT_EXIT: i32 = 124;
pub(crate) const CLAIM_RUN_ENV: &str = "PG_CLAIM_RUN_ID";

#[derive(Debug, PartialEq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub timeout: Duration,
}

/// `--file X` and `--file=X` with a relative X become absolute from `cwd`.
pub fn absolute_file_args(args: &[String], cwd: &Path) -> Vec<String> {
    let abs = |v: &str| {
        let p = Path::new(v);
        if p.is_absolute() || v == "-" {
            v.to_owned()
        } else {
            cwd.join(p).to_string_lossy().into_owned()
        }
    };
    let mut out = Vec::with_capacity(args.len());
    let mut next_is_file = false;
    for arg in args {
        if next_is_file {
            out.push(abs(arg));
            next_is_file = false;
        } else if arg == "--file" {
            out.push(arg.clone());
            next_is_file = true;
        } else if let Some(v) = arg.strip_prefix("--file=") {
            out.push(format!("--file={}", abs(v)));
        } else {
            out.push(arg.clone());
        }
    }
    out
}

/// Refuse a token file another account can read; its content is never opened here.
fn private_file(path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|_| "token file missing".to_string())?;
    if !meta.is_file() {
        return Err("token file is not a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("token file is readable by other accounts (want mode 0600)".into());
        }
    }
    Ok(())
}

/// Find the verb after pg's global options.
fn client_verb(mut args: &[String]) -> (&[String], bool) {
    let mut json = false;
    loop {
        match args {
            [flag, rest @ ..] if option_matches("--json", flag) => {
                json = true;
                args = rest;
            }
            [flag, value, rest @ ..]
                if option_matches("--config", flag)
                    && (value == "-" || !value.starts_with('-')) =>
            {
                args = rest;
            }
            [flag, rest @ ..]
                if flag
                    .split_once('=')
                    .is_some_and(|(option, _)| option_matches("--config", option)) =>
            {
                args = rest;
            }
            _ => break,
        }
    }
    (args, json)
}

fn option_matches(option: &str, flag: &str) -> bool {
    flag.len() > 2 && option.starts_with(flag)
}

/// Recognize a check even when the configured checkout predates previews.
fn preview_args(args: &[String]) -> Option<Vec<String>> {
    let (args, json) = client_verb(args);
    let [verb, flags @ ..] = args else {
        return None;
    };
    if verb != "define"
        || !flags.iter().take_while(|flag| *flag != "--").any(|flag| {
            let option = flag.split('=').next().unwrap_or_default();
            crate::keeper_define::preview_flag(option) == "--check"
        })
    {
        return None;
    }
    let mut native = vec!["keeper".into(), verb.clone()];
    native.extend(flags.iter().map(|flag| {
        if option_matches("--check", flag) {
            "--check".into()
        } else {
            flag.clone()
        }
    }));
    if json && !flags.iter().any(|flag| flag == "--json") {
        let end = native
            .iter()
            .position(|flag| flag == "--")
            .unwrap_or(native.len());
        native.insert(end, "--json".into());
    }
    Some(native)
}

/// Resolve the private credential path and time budget for either Keeper client.
pub(crate) fn profile_env(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
) -> Result<(Env, Duration), String> {
    let profile =
        cfg.keeper.profiles.get(role).ok_or_else(|| {
            format!("site config has no keeper.profiles.{role} (needs token_file)")
        })?;
    let url = profile
        .url
        .clone()
        .or_else(|| cfg.keeper.url.clone())
        .ok_or("site config has no keeper.url")?;
    let token = expand(home, &profile.token_file);
    private_file(&token).map_err(|e| format!("keeper.profiles.{role}.token_file: {e}"))?;
    let env = Env::from([
        ("PG_URL".into(), url),
        ("PG_TOKEN_FILE".into(), token.to_string_lossy().into_owned()),
    ]);
    Ok((
        env,
        Duration::from_secs(profile.timeout_s.unwrap_or(cfg.keeper.timeout_s)),
    ))
}

/// Resolve profile authentication and select the client for the requested verb.
pub fn plan(
    home: &Path,
    cfg: &SiteConfig,
    role: &str,
    args: &[String],
    cwd: &Path,
) -> Result<Invocation, String> {
    let (mut env, timeout) = profile_env(home, cfg, role)?;
    let checkout = expand(home, &cfg.paths.checkout);
    let src = checkout.join("src");
    env.insert("PYTHONPATH".into(), src.to_string_lossy().into_owned());
    let args = absolute_file_args(args, cwd);
    let (program, args, cwd) = if let Some(preview) = preview_args(&args) {
        let binary = std::env::current_exe().map_err(|error| error.to_string())?;
        (binary.to_string_lossy().into_owned(), preview, cwd.into())
    } else if cfg!(unix) && deployment_verb(&args) {
        let binary = std::env::current_exe().map_err(|error| error.to_string())?;
        let mut full = vec![
            "keeper-policy".into(),
            "client".into(),
            "--python".into(),
            cfg.keeper.python.clone(),
            "--".into(),
        ];
        full.extend(args);
        (binary.to_string_lossy().into_owned(), full, checkout)
    } else {
        if !src.join("plangraph/keeper/cli.py").is_file() {
            return Err("paths.checkout has no src/plangraph/keeper/cli.py".into());
        }
        let mut full = vec!["-m".to_owned(), "plangraph.keeper.cli".to_owned()];
        full.extend(args);
        (cfg.keeper.python.clone(), full, checkout)
    };
    Ok(Invocation {
        program,
        args,
        cwd,
        env: env.into_iter().collect(),
        timeout,
    })
}

/// Use the native adapters for deployment and explicit run-bound lease writes.
fn deployment_verb(args: &[String]) -> bool {
    let (args, _) = client_verb(args);
    compatibility_client_verb(args)
        || matches!(args, [admin, verb, ..]
            if admin == "admin" && matches!(verb.as_str(), "import" | "export"))
        || run_bound_lease_write(args)
}

/// Identify a lease write that must send the run ID through the native client.
pub(crate) fn run_bound_lease_write(args: &[String]) -> bool {
    std::env::var_os(CLAIM_RUN_ENV).is_some()
        && matches!(client_verb(args).0, [verb, ..] if matches!(
            verb.as_str(), "claim" | "claim-batch" | "heartbeat" | "heartbeat-batch" | "release"
        ))
}

/// Identify verbs that can still run through the frozen compatibility client.
pub(crate) fn compatibility_client_verb(args: &[String]) -> bool {
    matches!(client_verb(args).0, [verb, ..]
        if matches!(verb.as_str(), "show" | "ready" | "blocked" | "critical" | "alerts" | "digest" | "whoami" | "heartbeat-batch"))
}

/// Run with inherited stdio; kill at the timeout.
pub fn execute(inv: &Invocation) -> Result<i32, String> {
    let mut child = Command::new(&inv.program)
        .args(&inv.args)
        .current_dir(&inv.cwd)
        .envs(inv.env.iter().map(|(k, v)| (k, v)))
        .spawn()
        .map_err(|e| format!("cannot start the keeper client: {e}"))?;
    let deadline = Instant::now() + inv.timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status.code().unwrap_or(1));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("keeper: client exceeded {} s", inv.timeout.as_secs());
            return Ok(TIMEOUT_EXIT);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
