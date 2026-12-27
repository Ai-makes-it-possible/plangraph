//! Feeder command lifecycle and tick publication.
use super::super::adapters::CLAIM_TOKEN;
use super::*;
use state::{append_event, exit_code, lock, raise_no_progress};

/// Parse the feeder's command line over its production defaults.
pub(in crate::feeder) fn options(home: &Path, args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        dry: false,
        readback: false,
        record_shadow: false,
        trial_pick: false,
        start_pick: None,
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
        writer_route: writer_order::route,
        landing_backlog: backlog::sample,
        open_pulls: backlog::open_pulls,
        setting: None,
        policy_by_hand: false,
        read_at: Instant::now(),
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
            "--start-pick" if o.start_pick.is_none() => {
                o.start_pick = Some(args.next().ok_or("--start-pick requires an id")?.clone());
            }
            "--policy" | "--facts" | "--house-rules" | "--repo" => {
                let value = PathBuf::from(args.next().ok_or("option requires a path")?);
                match arg.as_str() { "--policy" => { o.policy=value; o.policy_by_hand = true; }, "--facts" => { o.facts=value; explicit_facts = true; },
                    "--house-rules" => o.rules=value, _ => o.repo=value }
            }
            _ => return Err("usage: plangraph feed --once [--start-pick ID | --dry-run | --readback] [--record-shadow] [--live-facts | --facts PATH] [--policy PATH] [--house-rules PATH] [--repo PATH]".into()),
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
    if o.start_pick.is_some() {
        if o.dry || o.readback || o.record_shadow || explicit_facts || o.policy_by_hand {
            return Err("--start-pick requires the shipped policy and live facts".into());
        }
        // A named start first uses the read-only decision path.
        o.dry = true;
        o.live = true;
    }
    o.dry |= o.readback;
    if o.record_shadow && o.readback {
        return Err("--record-shadow cannot be used with --readback".into());
    }
    o.trial_pick = o.live && o.dry && o.record_shadow;
    Ok(o)
}

/// Run the public feeder command: real starts only as this computer's setting permits.
pub fn run(home: &Path, env: &Env, args: &[String]) -> i32 {
    command(home, env, args, true)
}

/// Drive the mechanical tick with test-owned state and transports.
#[doc(hidden)]
pub fn run_mechanical_tick(home: &Path, env: &Env, args: &[String]) -> i32 {
    command(home, env, args, false)
}

/// Read what permits this computer to start: the repository policy names it as the live host, its
/// own setting allows it and the decision that setting names grants it. A real tick without all
/// three runs dry and is recorded; the kill switch is stronger than all of them. Returns why the
/// tick was held.
fn hold_unpermitted(home: &Path, env: &Env, o: &mut Options) -> Option<String> {
    let setting = live::Setting::read(home);
    let held_by = if o.dry {
        None
    } else if feeder_off(home) {
        Some("kill_switch".into())
    } else if !o.live {
        Some("live_facts_required".into())
    } else if env.get(CLAIM_TOKEN).is_none_or(|path| path.is_empty()) {
        Some("live_login_missing".into())
    } else if o.policy_by_hand {
        Some("policy_given_by_hand".into())
    } else {
        live::this_computer(&o.policy, home, sources::host_override(env))
            .and_then(|(computer, names)| {
                let setting = setting.as_ref().map_err(|reason| (*reason).to_string())?;
                grant::check(env, home, &o.repo, setting.decision(), &computer, &names)
            })
            .err()
    };
    if held_by.is_some() {
        o.dry = true;
        o.record_shadow = true;
    }
    o.setting = setting.ok();
    held_by
}

/// Evaluate and publish the result of one feeder invocation.
fn command(home: &Path, env: &Env, args: &[String], public: bool) -> i32 {
    if args.first().is_some_and(|verb| verb == "placement-report") {
        return placement_record::report_command(home, env, &args[1..]);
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
    if let [verb, id] = args {
        if verb == grant::VERB {
            return grant::print_row(env, id);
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
    let state = pg_worker_core::run::chain_record::feeder_pick_state(home);
    if let Some(id) = o.start_pick.as_deref() {
        // This is a hand-started proof. The live setting controls automatic starts.
        // A named start still obeys feeder_off (kill_switch).
        let setting_hold = match live::Setting::read(home) {
            Ok(setting) => {
                o.setting = Some(setting);
                None
            }
            Err(reason) => Some(reason),
        };
        return pick_command::run(home, env, &o, &state, id, setting_hold);
    }
    // The tick's lock comes first, so that every reading of the tick is taken under it.
    let held_lock = (!o.dry).then(|| {
        fs::create_dir_all(&state)
            .map_err(|_| "cannot create feeder state".to_owned())
            .and_then(|()| lock(&state))
    });
    o.read_at = Instant::now();
    let held_by = public.then(|| hold_unpermitted(home, env, &mut o));
    o.started = Some(start);
    let result = match &held_lock {
        // A held tick only lists, so another tick's lock does not stop it.
        Some(Err(error)) if !o.dry => Err(error.clone()),
        _ => decision(home, env, &o, &state),
    };
    let held_on_error = result.is_err() && feeder_off(home);
    let (mut row, mut code) = match result {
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
    if o.readback {
        match super::super::picks::waiting(&state, (o.clock)()) {
            Ok(pick) => row["waiting_pick"] = pick,
            Err(error) => row["pick_state_error"] = json!(error),
        }
    }
    if row["pick_state_error"].is_string() {
        code = 2;
    }
    raise_no_progress(&mut row);
    // Registry lookup is best-effort here so it cannot replace the tick's original error.
    let mut names = Policy::default();
    let local = sources::registry_policy(home, &mut names).ok().flatten();
    if row["placement"].is_null() {
        row["placement"] = placement_record::read(home, env, (o.clock)(), None, &names);
    }
    if row["host"]
        .as_str()
        .is_none_or(|host| host.trim().is_empty())
    {
        let host = sources::host_override(env)
            .or(local.as_deref())
            .map_or_else(|| "unknown".into(), |host| canonical_host(host, &names));
        row["host"] = json!(host);
    }
    row["at"] = json!(chrono::Utc::now().to_rfc3339());
    row["dry_run"] = json!(o.dry);
    if let Some(held_by) = held_by {
        let held_by = held_by.as_deref();
        row["live"] = live::report(o.setting.as_ref(), held_by, &state, (o.clock)());
    }
    if o.dry && held_on_error {
        row["kill_switch_ignored"] = json!(true);
    }
    let persist = !o.dry || o.record_shadow;
    let known = &names.host_aliases;
    if let Err(error) = notices::observe(&state, known, &mut row, (o.clock)(), persist) {
        row["notice_state_error"] = json!(error.to_string());
        eprintln!("cannot read or record feeder notice state: {error}");
    }
    if o.dry {
        dry_decision::log(&row);
    }
    // The event of a live tick is written first: a failed shadow write must not hide a start.
    if !o.dry {
        let log = append_event(&state, &row);
        if log.is_err() {
            eprintln!("cannot append feeder event");
            println!("{row}");
            return 2;
        }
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
    println!("{row}");
    code
}
