use super::super::live_switch;
use super::*;

/// Run the public feeder command: dry only unless this host holds the owner's live grant.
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
            return match super::super::windows_ram::publish_sample(Path::new(path)) {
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
    let mut live_decision = None;
    if dry_only && !o.dry {
        match live_switch::permit(home, env) {
            Ok(decision) => live_decision = Some(decision),
            Err(failed) => {
                println!(
                    "{}",
                    json!({"decision":"refused","reason":"production_dry_only",
                    "refusals":["production_dry_only"],"failed_conditions":failed,"error":true})
                );
                return 2;
            }
        }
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
        Err(e) if !o.dry && held_on_error => super::super::kill_switch::refusal(e),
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
    if let Some(decision) = live_decision {
        row["live_decision"] = json!(decision);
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
