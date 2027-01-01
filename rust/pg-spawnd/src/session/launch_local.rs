//! The launch of one session on this host, after admission.

mod ready;

use super::{
    cargo_env, compose_batch, external_run, identity,
    paths::{io_text, normalize, read_text, resolve, shell_quote, var, Paths},
    policy::Admission,
    process, remote,
    request::{Request, ResumeIdentity},
    resume_contract, settings, storage,
};
use pg_session_resume::agent::claude_fleet_disallowed_tools;
use serde_json::json;
use std::{
    borrow::Cow,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn local(
    request: &Request,
    paths: &Paths,
    admission: &Admission,
    host: &str,
    resume: Option<&ResumeIdentity>,
    out: &mut dyn Write,
) -> io::Result<i32> {
    let args = &request.args;
    let message = admission.message(request.legacy_respawn);
    let admission_suffix = if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    };
    if !args.dry {
        if let Some(error) = admission.caps.error {
            eprintln!("fleet-launch: warning: {error}");
        }
        if !message.is_empty() {
            eprintln!("fleet-launch: admission{admission_suffix}");
        }
    }
    let log = |outcome, name| {
        if args.dry {
            return true;
        }
        storage::record_outcome(admission, outcome, name)
    };
    if !admission.allowed {
        if args.dry {
            eprintln!("fleet-launch: admission refused{admission_suffix}");
        }
        log("refused", None);
        return Ok(2);
    }
    if !Path::new(&args.cwd).is_dir() {
        log("refused", None);
        eprintln!("fleet-launch: cwd {} is not a directory", args.cwd);
        return Ok(2);
    }
    let mut admitted = if args.respawn {
        match external_run::spawner_state()
            .and_then(|state| external_run::restart_admitted(&state, &request.spec))
        {
            Ok(admitted) => admitted,
            Err(error) => {
                log("refused", None);
                eprintln!("fleet-launch: original fleet run: {error}");
                return Ok(2);
            }
        }
    } else {
        json!({})
    };
    if let Some(cwd) = admitted["cwd"].as_str() {
        if resolve(Path::new(&args.cwd)) != Path::new(cwd) {
            log("refused", None);
            eprintln!("fleet-launch: respawn checkout differs from the admitted checkout");
            return Ok(2);
        }
    }
    let prompt_path = Path::new(&args.prompt);
    let supplied = || {
        if args.respawn {
            return read_writer_prompt(prompt_path);
        }
        external_run::fresh_prompt(prompt_path, Path::new(&args.cwd)).map(|(prompt, fields)| {
            admitted = fields;
            prompt
        })
    };
    let prompt = match request
        .restart
        .as_ref()
        .map_or_else(supplied, |restart| Ok(restart.prompt.clone()))
    {
        Ok(prompt) => prompt,
        Err(error) => {
            log("refused", None);
            let message = io_text(&error, prompt_path);
            if message.starts_with("lane_base:") {
                eprintln!("fleet-launch: {message}");
            } else {
                eprintln!("fleet-launch: prompt file: {message}");
            }
            return Ok(2);
        }
    };
    let mcp = args
        .option("mcp")
        .filter(|s| !s.is_empty())
        .map_or_else(|| paths.mcp(), Into::into);
    let mcp = resolve(&mcp);
    if !mcp.is_file() {
        log("refused", None);
        eprintln!("fleet-launch: mcp config {} not found", mcp.display());
        return Ok(2);
    }
    let style = read_text(&paths.ops.join("terse-style.txt")).unwrap_or_default();
    let style = style.trim_end_matches('\n');
    let routing_style;
    let style = if args.role == "routing" {
        routing_style = format!(
            "{style}\n\nInvoke the skill router-core at startup (skills/router-core/SKILL.md in the plangraph checkout). Follow its Batch mode procedure for multi-item router work."
        );
        &routing_style
    } else {
        style
    };
    let _lock = if resume.is_none()
        && !args.dry
        && var("FLEET_DEFER_RECORD").as_deref() != Some("1")
    {
        match storage::role_lock(&paths.state, &args.role) {
            Ok(file) => Some(file),
            Err(error) => {
                log("refused", None);
                eprintln!("fleet-launch: {error}; no launch (a {} session may be live or starting: check `claude agents --json`)", args.role);
                return Ok(2);
            }
        }
    } else {
        None
    };
    let (seq, reserved) = if let Some(resume) = resume {
        (resume.seq, Vec::new())
    } else if args.dry {
        (0, Vec::new())
    } else if request.ready().is_some() {
        ready::reserve_seq(paths, request)?
    } else if let Some(given) = var("FLEET_SESSION_SEQ")
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| *n > 0)
    {
        (given, Vec::new())
    } else {
        (storage::next_seq(&paths.state)?, Vec::new())
    };
    let name = resume.map_or_else(
        || Cow::Owned(format!("{}-{seq:04}", args.role)),
        |resume| Cow::Borrowed(resume.name.as_str()),
    );
    let caps = admission.caps.caps;
    let settings = match settings::prepare(paths, &args.role, caps, request.worker, !args.dry) {
        Ok(settings) => settings,
        Err(error) => {
            log("failed", None);
            eprintln!(
                "fleet-launch: launch settings for hard cap {}: {error}",
                caps.hard
            );
            return Ok(2);
        }
    };
    let compact = &settings.compact;
    let deny = claude_fleet_disallowed_tools(&name);
    let mut argv = vec!["claude", "--bg"];
    if let Some(resume) = resume {
        argv.extend(["--resume", resume.id.as_str()]);
    }
    let mcp_arg = mcp.to_string_lossy();
    let settings_arg = settings.path.to_string_lossy();
    argv.extend([
        "--strict-mcp-config",
        "--mcp-config",
        &mcp_arg,
        "--remote-control",
        &name,
        "-n",
        &name,
        "--model",
        &args.model,
        "--effort",
        &args.effort,
        "--permission-mode",
        resume_contract::PERMISSION_MODE,
        "--settings",
        &settings_arg,
        "--disallowed-tools",
        deny,
        "--append-system-prompt",
        style,
    ]);
    if prompt.starts_with('-') {
        argv.push("--");
    }
    argv.push(&prompt);
    if resume.is_some() {
        if let Err(reason) =
            resume_contract::check(&argv, &request.spec, &json!(admission.caps.caps))
        {
            log("refused", None);
            eprintln!("fleet-launch: {reason}");
            return Ok(2);
        }
    }
    if args.dry {
        eprintln!("fleet-launch: admission allowed{admission_suffix}");
        if settings.generated {
            eprintln!("fleet-launch: dry run: {} is written by the real launch (lean profile + both compact variables = {compact})", settings.path.display());
        }
        let command = argv
            .iter()
            .map(|arg| {
                if *arg == style || *arg == prompt {
                    format!("<{} chars>", arg.chars().count())
                } else {
                    shell_quote(arg)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        writeln!(
            out,
            "cd {} && CLAUDE_CODE_AUTO_COMPACT_WINDOW={compact} {command}",
            shell_quote(&args.cwd)
        )?;
        return Ok(0);
    }
    // Resolved before the durable "starting" row and the registration: a bad setting must fail the launch cleanly.
    let cargo = || {
        if matches!(
            args.role.rsplit('-').next(),
            Some("writer" | "implement" | "fix")
        ) && cargo_env::writer_checkout(Path::new(&args.cwd))
        {
            let predecessor = args
                .respawn
                .then(|| request.spec["run_id"].as_str())
                .flatten();
            cargo_env::writer_slot(Path::new(&args.cwd), predecessor)
                .map(|slot| (vec![], None, Some(slot)))
        } else {
            cargo_env::launch_env(
                &paths.home,
                &std::env::current_dir().map_err(|e| e.to_string())?,
            )
            .map(|(env, pin)| (env, pin, None))
        }
    };
    let (mut target_env, pin, mut writer_slot) = match cargo() {
        Ok(env) => env,
        Err(error) => {
            log("refused", None);
            eprintln!("fleet-launch: {error}");
            return Ok(2);
        }
    };
    match crate::uv_guard::project_environment(Path::new(&args.cwd), &paths.home) {
        Ok(Some(env)) => target_env.push((crate::uv_guard::PROJECT_ENV, env.into_os_string())),
        Ok(None) => {}
        Err(error) => {
            log("refused", None);
            eprintln!("fleet-launch: {error}");
            return Ok(2);
        }
    }
    let _lease = cargo_env::lease(pin.as_ref())?;
    let recheck = if args.respawn {
        Ok(Default::default())
    } else {
        external_run::recheck(Path::new(&args.cwd), &mut admitted)
    };
    // A launch that does not start a writer drops the claims, which releases them.
    let mut claims = match recheck {
        Ok(claims) => claims,
        Err(error) => {
            log("refused", None);
            eprintln!("fleet-launch: {error}");
            return Ok(2);
        }
    };
    if storage::ledger(admission, true, "starting", Some(&name)).is_err() {
        eprintln!("fleet-launch: fallback ledger unavailable; not starting");
        return Ok(2);
    }
    let repo = writer_slot.as_ref().map(|slot| slot.checkout());
    let mut lifecycle = external_run::register(args, admission, &name, host, &admitted, repo)?;
    let launched_ms = storage::epoch_millis();
    if let Some(pin) = &pin {
        pin.revalidate()?;
    }
    let mut command = Command::new(argv[0]);
    command
        .args(&argv[1..])
        .stdin(Stdio::inherit())
        .current_dir(&args.cwd)
        .envs(target_env)
        .env("CLAUDE_CODE_AUTO_COMPACT_WINDOW", compact)
        .env("FLEET_SESSION_NAME", &args.role)
        .env("PATH", settings::tool_path(&paths.home))
        .env_remove("FLEET_FORWARDED")
        .env_remove("FLEET_DEFER_RECORD");
    let slot_ready = writer_slot.as_mut().map_or(Ok(()), |slot| {
        slot.configure(
            &mut command,
            pg_worker_core::cargo_caller_env::Caller::SpawnerRun,
            &[],
        )?;
        cargo_env::supervise(slot, lifecycle.id())
    });
    if slot_ready.is_err() {
        lifecycle.finish("failed", 127, Some("launch_unavailable"))?;
        log("failed", Some(&name));
        eprintln!("fleet-launch: launch executable unavailable");
        return Ok(2);
    }
    let (output, peers, launched_ms) =
        match ready::run(request, paths, command, seq, &reserved, launched_ms) {
            Ok(result) => result,
            Err(failure) => return failure.report(lifecycle, admission, &name, out),
        };
    // A writer may be running after a successful launch, even if writing its result fails.
    if output.status.success() {
        claims.started();
    }
    let stdout = normalize(&String::from_utf8_lossy(&output.stdout));
    let stderr = normalize(&String::from_utf8_lossy(&output.stderr));
    write!(out, "{stdout}")?;
    io::stderr().write_all(stderr.as_bytes())?;
    if !output.status.success() {
        let code = remote::exit_code(&output);
        log("failed", Some(&name));
        lifecycle.finish("failed", code, Some("launch_failed"))?;
        return Ok(code);
    }
    let identity = match identity::session_id(
        &stdout,
        &name,
        launched_ms,
        &args.cwd,
        &paths.home,
        peers.as_ref(),
    )
    .and_then(|id| {
        id.or_else(|| resume.map(|resume| identity::Resolved::new(&resume.id, None)))
            .ok_or_else(|| identity::missing_session_detail(&stdout, &stderr).into())
    }) {
        Ok(sid) => sid,
        Err(detail) => {
            if let Some(job) = identity::background_job_id(&stdout).filter(|_| peers.is_none()) {
                let stopped = process::capture(
                    Command::new(argv[0])
                        .args(["stop", job])
                        .current_dir(&args.cwd)
                        .env("PATH", settings::tool_path(&paths.home))
                        .env_remove("FLEET_FORWARDED"),
                    None,
                    std::time::Duration::from_secs(5),
                )
                .is_ok_and(|output| output.status.success());
                if stopped {
                    claims.release();
                }
                lifecycle.save("background_job_id", json!(job))?;
                lifecycle.save("background_stop_acknowledged", json!(stopped))?;
                if !stopped {
                    // The writer may still run: the record keeps it as a survivor, so the Cargo
                    // lease is held until recovery proves it ended.
                    lifecycle.save("survivors", json!([job]))?;
                    // The session supervisor repeats the stop until the job ends.
                    lifecycle.save(
                        "background_stop",
                        json!({
                            "program": argv[0],
                            "job": job,
                            "cwd": args.cwd,
                            "path": settings::tool_path(&paths.home),
                        }),
                    )?;
                }
            }
            let reason = format!("FAILED no session for {name}: {detail}");
            log("failed", Some(&name));
            lifecycle.finish("failed", 2, Some(&reason))?;
            eprintln!("fleet-launch: {reason}");
            return Ok(2);
        }
    };
    let sid = &identity.id;
    if let Some(proof) = peers.as_ref() {
        if let Err(failure) = ready::check_successor(request, proof, sid) {
            return failure.report(lifecycle, admission, &name, out);
        }
    }
    // Ready proved the session: its Cargo slot is now the checkout's placement.
    if let Some(slot) = writer_slot.as_mut() {
        if let Err(error) = slot.bind() {
            eprintln!("fleet-launch: Cargo slot binding not saved: {error}");
        }
    }
    if !log("started", Some(&name))
        && storage::ledger(admission, true, "started", Some(&name)).is_err()
    {
        eprintln!("fleet-launch: durable starting row retained; session may be live; do not retry");
    }
    writeln!(out, "fleet-launch: session {name}")?;
    lifecycle.save("session_id", json!(sid))?;
    if peers.is_some() {
        lifecycle.save("background_job_id", json!(identity.job))?;
    }
    let same_session = resume.is_some_and(|resume| resume.id.eq_ignore_ascii_case(sid));
    let spec = storage::publish(
        request,
        paths,
        admission,
        storage::ClaudeLaunchSettings {
            mcp: &mcp,
            path: &settings.path,
            disallowed_tools: deny,
            append_system_prompt: style,
        },
        &name,
        seq,
        (&lifecycle, &identity, same_session, launched_ms),
    )?;
    settings.follow_collector(&paths.home, sid, Path::new(&args.cwd));
    storage::setup(paths, &spec, caps, request.worker, sid, &name)?;
    writeln!(out, "fleet-launch: started {sid}")?;
    Ok(0)
}

pub(super) fn read_writer_prompt(path: &Path) -> io::Result<String> {
    let text = read_text(path)?;
    match crate::batch_writer_brief::render(&text).map_err(io::Error::other)? {
        Cow::Borrowed(_) => Ok(text),
        Cow::Owned(brief) => Ok(compose_batch(&brief)),
    }
}
