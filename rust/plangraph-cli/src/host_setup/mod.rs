//! `plangraph host-setup`: check-first steps that bring a host to the wanted state.
mod disk;
pub mod host;
mod image;
mod mounts;
pub mod site;
mod system;

pub use host::{Ctx, Host, System};

use crate::atomic;
use site::Values;
use std::io::Write;
use std::path::PathBuf;

const USAGE: &str = "usage: plangraph host-setup plan|check|apply|card --host ID [--user NAME] \
[--class worker|restricted] [--site FILE] [--repo URL] [--work-root PATH] [--only STEP,...] \
[--json] [--yes] [--vendor-installers] [--shared] [--trusted-admins] [--firewall] [--image-gb N] \
[--memory-gb N] [--opened]";

/// What `check` observed.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Done,
    Missing,
    /// Missing, with what was found and what to run.
    Stale(String),
    Wait(String),
    Skip(String),
    Refused(String),
}

/// What `apply` did.
pub enum Applied {
    Changed(String),
    Waiting(String),
}

/// One step of the contract. `Err` from `check` means the observation could not run.
pub struct Entry {
    pub id: &'static str,
    pub root: bool,
    pub needs: &'static [&'static str],
    pub undo: &'static str,
    pub check: fn(&mut Ctx) -> Result<State, String>,
    pub apply: fn(&mut Ctx) -> Result<Applied, String>,
}

/// The steps of this build, in the order they run.
const STEPS: [Entry; 5] = [
    system::PRIORITY,
    system::PACKAGES,
    disk::WORKDISK,
    system::TRIM,
    system::LINGER,
];

#[derive(Clone, Copy, PartialEq)]
enum Verb {
    Plan,
    Check,
    Apply,
}

struct Args {
    verb: Verb,
    given: Values,
    site: Option<PathBuf>,
    only: Option<Vec<String>>,
    image_gb: Option<u64>,
    json: bool,
    yes: bool,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut words = args.iter();
    let verb = match words.next().map(String::as_str) {
        Some("plan") => Verb::Plan,
        Some("check") => Verb::Check,
        Some("apply") => Verb::Apply,
        Some("card") => return Err("card is not part of this build".into()),
        _ => return Err(USAGE.into()),
    };
    let mut a = Args {
        verb,
        given: Values::default(),
        site: None,
        only: None,
        image_gb: None,
        json: false,
        yes: false,
    };
    while let Some(flag) = words.next() {
        let mut value = || {
            words
                .next()
                .filter(|v| !v.starts_with("--"))
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        let number = |text: String| {
            text.parse::<u64>()
                .ok()
                .filter(|n| (1..=1_000_000).contains(n))
                .ok_or_else(|| format!("{flag} needs a positive number"))
        };
        match flag.as_str() {
            "--host" => a.given.host = value()?,
            "--user" => a.given.user = Some(value()?),
            "--class" => a.given.class = Some(value()?),
            "--site" => a.site = Some(value()?.into()),
            "--repo" => a.given.repo = Some(value()?),
            "--work-root" => a.given.work_root = Some(value()?.trim_end_matches('/').into()),
            "--only" => a.only = Some(value()?.split(',').map(String::from).collect()),
            "--image-gb" => a.image_gb = Some(number(value()?)?),
            "--memory-gb" => a.given.memory_gb = Some(number(value()?)?),
            "--json" => a.json = true,
            "--yes" => a.yes = true,
            "--vendor-installers" => a.given.vendor_installers = true,
            "--shared" => a.given.shared = true,
            "--trusted-admins" => a.given.trusted_admins = true,
            "--firewall" => a.given.firewall = true,
            // Read by the `open` step, which a later build adds.
            "--opened" => {}
            other => return Err(format!("unknown flag {other}")),
        }
    }
    if a.given.host.is_empty() {
        return Err("--host is required".into());
    }
    Ok(a)
}

pub fn run(args: &[String], host: &mut dyn Host, out: &mut dyn Write) -> i32 {
    run_table(&STEPS, args, host, out)
}

/// `run` over a given step table.
pub fn run_table(
    table: &[Entry],
    args: &[String],
    host: &mut dyn Host,
    out: &mut dyn Write,
) -> i32 {
    match drive(table, args, host, out) {
        Ok(code) => code,
        Err(reason) => {
            let _ = writeln!(out, "host-setup: {reason}");
            2
        }
    }
}

fn drive(
    table: &[Entry],
    args: &[String],
    host: &mut dyn Host,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let args = parse(args)?;
    let apply = args.verb == Verb::Apply;
    let selected: Vec<&Entry> = match &args.only {
        None => table.iter().collect(),
        Some(only) => {
            if let Some(unknown) = only.iter().find(|id| table.iter().all(|e| e.id != **id)) {
                return Err(format!("unknown step {unknown}"));
            }
            table
                .iter()
                .filter(|e| only.iter().any(|id| id == e.id))
                .collect()
        }
    };
    if apply && !args.yes {
        return Err("apply needs --yes".into());
    }

    let root = host.root().to_path_buf();
    let saved = site::saved(&root)?;
    if let Some(saved) = &saved {
        if !saved.host.is_empty() && saved.host != args.given.host {
            return Err(format!("this computer is saved as host {}", saved.host));
        }
    }
    let first_run = saved.is_none();
    let before = saved.clone();
    let named_work_root = args.given.work_root.is_some();
    let mut given = args.given;
    if let Some(path) = &args.site {
        given.site = Some(site::read_sheet(&match path.strip_prefix("/") {
            Ok(rest) => root.join(rest),
            Err(_) => path.clone(),
        })?);
    }
    let values = site::merge(saved.unwrap_or_default(), given);
    values.validate()?;

    if apply && host.uid() != 0 {
        if let Some(entry) = selected.iter().find(|e| e.root) {
            return Err(format!("step {} needs root", entry.id));
        }
    }
    let release = root.join("proc/sys/kernel/osrelease");
    let wsl = match std::fs::read_to_string(release) {
        Ok(release) => pg_worker_core::wsl::is_wsl(&release),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("/proc/sys/kernel/osrelease: {}", e.kind())),
    };
    let mut ctx = Ctx {
        host,
        values,
        wsl,
        user: None,
        image_gb: args.image_gb,
        out,
        user_env: None,
    };
    let user = host::target(&mut ctx)?;
    ctx.values.user = Some(user.0);
    ctx.user = user.1;

    let mut _lock = None;
    if apply {
        ctx.user()
            .map_err(|_| "the fleet user does not exist".to_string())?;
        if first_run && !named_work_root {
            host::refuse_hand_built(&mut ctx)?;
        }
        if !ctx.wsl && host::others_administer(&mut ctx)? {
            ctx.values.shared = true;
        }
        // Every folder this run makes, and every one its commands make, has its final mode.
        // SAFETY: umask only sets the file creation mask of this process.
        unsafe { libc::umask(0o022) };
        site::open_folder(&mut ctx)?;
        _lock = Some(
            atomic::lock(&root.join(site::SAVED))
                .map_err(|e| format!("another apply holds the lock or it is unusable: {e}"))?,
        );
        if site::saved(&root)? != before {
            return Err("another apply changed the saved values; run again".into());
        }
        ctx.save()?;
    }
    report(&mut ctx, table, &selected, args.verb, args.json)
}

/// What one step came to: the log word, the fixed detail and the exit code it asks for.
struct Line {
    word: &'static str,
    detail: String,
    code: i32,
}

fn line(word: &'static str, detail: impl Into<String>) -> Line {
    let code = match word {
        "missing" => 1,
        "fail" => 2,
        "wait" => 3,
        _ => 0,
    };
    Line {
        word,
        detail: detail.into(),
        code,
    }
}

fn observe(ctx: &mut Ctx, entry: &Entry) -> Line {
    match (entry.check)(ctx) {
        Ok(State::Done) => line("done", ""),
        Ok(State::Missing) => line("missing", ""),
        Ok(State::Stale(reason)) => line("missing", reason),
        Ok(State::Wait(reason)) => line("wait", reason),
        Ok(State::Skip(reason)) => line("skip", reason),
        Ok(State::Refused(reason)) => line("fail", reason),
        Err(reason) => line("missing", reason),
    }
}

/// Check first, apply what is missing, then check again.
fn bring(ctx: &mut Ctx, table: &[Entry], entry: &Entry) -> Line {
    for need in entry.needs {
        let met = table
            .iter()
            .find(|e| e.id == *need)
            .is_some_and(|e| matches!((e.check)(ctx), Ok(State::Done | State::Skip(_))));
        if !met {
            return line("wait", *need);
        }
    }
    match (entry.check)(ctx) {
        Ok(State::Done) => line("ok", ""),
        Ok(State::Missing | State::Stale(_)) => match (entry.apply)(ctx) {
            Ok(Applied::Changed(detail)) => match (entry.check)(ctx) {
                Ok(State::Done) => line("changed", detail),
                Ok(_) => line("fail", "still not done after apply"),
                Err(reason) => line("fail", reason),
            },
            Ok(Applied::Waiting(reason)) => line("wait", reason),
            Err(reason) => line("fail", reason),
        },
        Ok(State::Wait(reason)) => line("wait", reason),
        Ok(State::Skip(reason)) => line("skip", reason),
        Ok(State::Refused(reason)) | Err(reason) => line("fail", reason),
    }
}

fn report(
    ctx: &mut Ctx,
    table: &[Entry],
    selected: &[&Entry],
    verb: Verb,
    json: bool,
) -> Result<i32, String> {
    let mut codes = Vec::new();
    let mut rows = Vec::new();
    for entry in selected {
        let result = if verb == Verb::Apply {
            let result = bring(ctx, table, entry);
            host::log(ctx, entry.id, result.word, &result.detail)?;
            result
        } else {
            observe(ctx, entry)
        };
        if !json {
            let undo = if verb == Verb::Plan {
                format!(" | undo: {}", entry.undo)
            } else {
                String::new()
            };
            let text = format!("{} {} {}", entry.id, result.word, result.detail);
            print(ctx.out, &format!("{}{undo}", text.trim_end()))?;
        }
        rows.push(serde_json::json!({
            "step": entry.id,
            "state": result.word,
            "detail": result.detail,
            "undo": entry.undo,
        }));
        codes.push(result.code);
        if verb == Verb::Apply && result.code == 2 {
            break;
        }
    }
    if json {
        let report = serde_json::json!({ "host": ctx.values.host, "steps": rows });
        print(ctx.out, &report.to_string())?;
    }
    Ok(match verb {
        Verb::Plan => 0,
        _ => [2, 1, 3]
            .into_iter()
            .find(|code| codes.contains(code))
            .unwrap_or(0),
    })
}

/// A report that cannot be written is an error, never a silent success.
fn print(out: &mut dyn Write, text: &str) -> Result<(), String> {
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot write the report: {}", e.kind()))
}
