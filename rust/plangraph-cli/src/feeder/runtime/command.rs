//! Feeder command lifecycle and tick publication.
use super::*;
use state::{append_event, exit_code, lock, raise_no_progress};

/// Parse the feeder's command line over its production defaults.
pub(super) fn options(home: &Path, args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        dry: false,
        readback: false,
        record_shadow: false,
        started: None,
        live: false,
        policy: "deploy/feeder/policy.toml".into(),
        facts: home.join(".config/plangraph/feeder-facts.json"),
        rules: "deploy/feeder/house-rules.md".into(),
        repo: std::env::current_dir().map_err(|_| "cwd unavailable")?,
        proc: "/proc".into(),
        open_psi: capacity::open_psi,
        clock: || chrono::Utc::now().timestamp(),
        disk_usage: pg_worker_core::disk_runtime::disk_usage,
        local_quota: super::adapters::quota_snapshots,
        landing_backlog: backlog::sample,
    };
    let mut once = false;
    let mut explicit_facts = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => once = true,
            "--dry-run" => o.dry = true,
            "--readback" => o.readback = true,
            "--record-shadow" => o.record_shadow = true,
            "--live-facts" => o.live = true,
            "--policy" | "--facts" | "--house-rules" | "--repo" => {
                let value = PathBuf::from(args.next().ok_or("option requires a path")?);
                match arg.as_str() { "--policy" => o.policy=value, "--facts" => { o.facts=value; explicit_facts = true; },
                    "--house-rules" => o.rules=value, _ => o.repo=value }
            }
            _ => return Err("usage: plangraph feed --once [--dry-run [--record-shadow] | --readback] [--live-facts | --facts PATH] [--policy PATH] [--house-rules PATH] [--repo PATH]".into()),
        }
    }
    if !once {
        return Err("feed requires --once; use the systemd timer for repetition".into());
    }
    if o.live && explicit_facts {
        return Err("--live-facts and --facts are mutually exclusive".into());
    }
    if !o.repo.is_absolute() {
        return Err("repo must be an absolute checkout path".into());
    }
    o.dry |= o.readback;
    if o.record_shadow && (!o.dry || o.readback) {
        return Err("--record-shadow requires --dry-run".into());
    }
    Ok(o)
}

/// Run the public feeder command under the production dry-only hold.
pub fn run(home: &Path, env: &Env, args: &[String]) -> i32 {
    command(home, env, args, true)
}

/// Drive the mechanical tick with test-owned state and transports.
#[doc(hidden)]
pub fn run_mechanical_tick(home: &Path, env: &Env, args: &[String]) -> i32 {
    command(home, env, args, false)
}

/// Evaluate and publish the result of one feeder invocation.
fn command(home: &Path, env: &Env, args: &[String], dry_only: bool) -> i32 {
    if args.first().is_some_and(|verb| verb == "placement-report") {
        return placement_record::report_command(home, &args[1..]);
    }
    if let [verb, path] = args {
        if verb == "windows-ram-sample" {
            return match super::windows_ram::publish_sample(Path::new(path)) {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("windows-ram-sample: {error}");
                    2
                }
            };
        }
    }
    let start = Instant::now();
    let mut o = match options(home, args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    if dry_only && !o.dry {
        println!(
            "{}",
            json!({"decision":"refused","reason":"production_dry_only",
            "refusals":["production_dry_only"],"error":true})
        );
        return 2;
    }
    o.started = Some(start);
    let state = home.join(".local/state/plangraph/feeder");
    let mut held_lock = None;
    let result = (|| {
        if !o.dry {
            fs::create_dir_all(&state).map_err(|_| "cannot create feeder state")?;
            held_lock = Some(lock(&state)?);
        }
        decision(home, env, &o, &state)
    })();
    let held_on_error = result.is_err() && feeder_off(home);
    let (mut row, code) = match result {
        Ok(row) => {
            let code = exit_code(&row);
            (row, code)
        }
        Err(e) if !o.dry && held_on_error => super::kill_switch::refusal(e),
        Err(e) => {
            let code = if o.dry && !o.record_shadow && held_on_error {
                0
            } else {
                2
            };
            (
                json!({"decision":"refused","reason":e,"error":true,"refusals":[e]}),
                code,
            )
        }
    };
    raise_no_progress(&mut row);
    if row["placement"].is_null() {
        row["placement"] = placement_record::read(home, env, (o.clock)(), None, &Policy::default());
    }
    if row["host"]
        .as_str()
        .is_none_or(|host| host.trim().is_empty())
    {
        // Registry lookup is best-effort here so it cannot replace the tick's original error.
        let mut policy = Policy::default();
        let local = sources::registry_policy(home, &mut policy).ok().flatten();
        let host = sources::host_override(env)
            .or(local.as_deref())
            .map_or_else(|| "unknown".into(), |host| canonical_host(host, &policy));
        row["host"] = json!(host);
    }
    row["at"] = json!(chrono::Utc::now().to_rfc3339());
    row["dry_run"] = json!(o.dry);
    if o.dry && held_on_error {
        row["kill_switch_ignored"] = json!(true);
    }
    if let Err(error) = notices::observe(&state, &mut row, (o.clock)(), !o.dry || o.record_shadow) {
        row["notice_state_error"] = json!(error.to_string());
        eprintln!("cannot read or record feeder notice state: {error}");
    }
    if o.dry {
        dry_decision::log(&row);
    }
    if o.record_shadow {
        let result = fs::create_dir_all(&state)
            .and_then(|()| shadow::record(&state.join("shadow.json"), (o.clock)(), &row));
        if result.is_err() {
            eprintln!("cannot record feeder shadow");
            println!("{row}");
            return 2;
        }
    }
    if !o.dry {
        let log = append_event(&state, &row);
        if log.is_err() {
            eprintln!("cannot append feeder event");
            println!("{row}");
            return 2;
        }
    }
    println!("{row}");
    code
}
