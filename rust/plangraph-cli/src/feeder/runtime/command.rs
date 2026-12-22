//! Feeder command lifecycle and tick publication.
use super::*;
use state::{append_event, exit_code, lock, raise_no_progress};

/// Evaluate one feeder tick and print its JSON decision.
pub fn run(home: &Path, env: &Env, args: &[String]) -> i32 {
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
    if row["host"]
        .as_str()
        .is_none_or(|host| host.trim().is_empty())
    {
        // Registry lookup is best-effort here so it cannot replace the tick's original error.
        let host = sources::host_override(env).map(str::to_owned).or_else(|| {
            sources::registry_policy(home, &mut Policy::default())
                .ok()
                .flatten()
        });
        row["host"] = json!(host.as_deref().unwrap_or("unknown"));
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
