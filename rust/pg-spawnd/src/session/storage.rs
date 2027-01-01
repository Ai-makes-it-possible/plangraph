use super::{
    identity::Resolved,
    paths::{basename, io_text, resolve, var, Paths},
    policy::{attended_window, Admission},
    Caps, Request,
};
use crate::external_run::Registered;
use pg_worker_core::run::record_io::atomic_write_private;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn epoch_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn timestamp() -> u64 {
    (epoch_millis() / 1000) as u64
}

pub(super) fn next_seq(state: &Path) -> io::Result<u64> {
    next_seq_after(state, 0)
}

pub(super) fn next_seq_after(state: &Path, minimum: u64) -> io::Result<u64> {
    fs::create_dir_all(state)?;
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(state.join("session-seq"))?;
    flock(&file, libc::LOCK_EX)?;
    let mut old = String::new();
    file.read_to_string(&mut old)?;
    let n = old
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        .max(minimum)
        .checked_add(1)
        .ok_or_else(|| io::Error::other("session counter overflow"))?;
    file.set_len(0)?;
    write!(file, "{n}")?;
    Ok(n)
}

pub(super) fn role_lock(state: &Path, role: &str) -> Result<File, String> {
    let dir = state.join("role-locks");
    let path = dir.join(format!("{role}.lock"));
    fs::create_dir_all(&dir)
        .map_err(|e| format!("role lock unavailable: {}", io_text(&e, &dir)))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|e| format!("role lock unavailable: {}", io_text(&e, &path)))?;
    flock(&file, libc::LOCK_EX | libc::LOCK_NB).map_err(|e| {
        if e.kind() == io::ErrorKind::WouldBlock {
            "another launcher holds the role lock".into()
        } else {
            format!("role lock unavailable: {}", io_text(&e, &path))
        }
    })?;
    Ok(file)
}

fn flock(file: &File, operation: libc::c_int) -> io::Result<()> {
    loop {
        // SAFETY: the descriptor remains open throughout the call.
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub(super) fn record_outcome(admission: &Admission, outcome: &str, name: Option<&str>) -> bool {
    if ledger(admission, false, outcome, name).is_err() {
        eprintln!("fleet-launch: admission ledger unavailable");
        return false;
    }
    true
}

pub(super) fn ledger(
    admission: &Admission,
    fallback: bool,
    outcome: &str,
    name: Option<&str>,
) -> io::Result<()> {
    let path = if fallback {
        admission.state.join("fleet-launch-fallback.jsonl")
    } else {
        admission.ledger.clone()
    };
    let row = json!({
        "ts": timestamp(), "result": outcome, "enforce": admission.enforce,
        "missing": admission.missing, "policy_error": admission.error,
        "cap": admission.caps.caps, "cap_source": admission.caps.source, "cap_error": admission.caps.error,
        "fields": admission.fields, "session_name": name
    });
    append(&admission.state, &path, &row)
}

fn append(state: &Path, path: &Path, row: &Value) -> io::Result<()> {
    let relative = path.strip_prefix(state).map_err(io::Error::other)?;
    let mut parts = relative.components();
    let leaf = parts
        .next_back()
        .ok_or_else(|| io::Error::other("missing ledger name"))?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(state)?;
    let mut parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(state)?;
    for part in parts {
        let name = c_filename(part.as_os_str().as_bytes())?;
        // SAFETY: parent refers to an open directory and name is NUL terminated.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        parent = open_at(&parent, &name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
    }
    let name = c_filename(leaf.as_os_str().as_bytes())?;
    let mut file = open_at(
        &parent,
        &name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND | libc::O_NONBLOCK,
        0o600,
    )?;
    parent.sync_all()?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("ledger is not a regular file"));
    }
    flock(&file, libc::LOCK_EX)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    writeln!(file, "{row}")?;
    file.sync_all()
}

fn c_filename(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(io::Error::other)
}

fn open_at(
    parent: &File,
    name: &CString,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> io::Result<File> {
    // SAFETY: parent is open and name is NUL terminated. openat returns an owned descriptor.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: no other Rust object owns the successful openat result.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn atomic_json<T: Serialize>(path: &Path, value: &T, prefix: &str) -> io::Result<()> {
    stage_json(path, value, prefix)?
        .persist(path)
        .map_err(|e| e.error)?;
    Ok(())
}

fn stage_json<T: Serialize>(
    path: &Path,
    value: &T,
    prefix: &str,
) -> io::Result<tempfile::NamedTempFile> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("record directory missing"))?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .tempfile_in(parent)?;
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut file, fmt))?;
    Ok(file)
}

pub(super) fn record_path(request: &Request) -> PathBuf {
    if request.args.respawn && var("FLEET_DEFER_RECORD").as_deref() == Some("1") {
        return request.spec_path.with_extension("pending.json");
    }
    request.spec_path.clone()
}

pub(super) fn register_child(state: &Path, name: &str, spec: &Value) {
    let Some(parent) = spec["parent"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    let parent_role = super::role_of(parent);
    if !basename(parent_role) || !basename(name) {
        return;
    }
    let dir = state.join("launch/children");
    let path = dir.join(format!("{parent_role}.txt"));
    let result = fs::create_dir_all(&dir)
        .and_then(|()| {
            OpenOptions::new()
                .append(true)
                .create(true)
                .mode(0o600)
                .open(&path)
        })
        .and_then(|mut f| f.write_all(format!("{name}\n").as_bytes()));
    if let Err(error) = result {
        eprintln!(
            "fleet-launch: warning: {name} not added to {parent} children: {}",
            io_text(&error, &path)
        );
    }
}

/// Effective Claude flags whose values must survive a findings resume.
pub(super) struct ClaudeLaunchSettings<'a> {
    pub mcp: &'a Path,
    pub path: &'a Path,
    pub disallowed_tools: &'a str,
    pub append_system_prompt: &'a str,
}

/// Publish the role record and the immutable identity of this numbered launch.
pub(super) fn publish(
    request: &Request,
    paths: &Paths,
    admission: &Admission,
    settings: ClaudeLaunchSettings<'_>,
    name: &str,
    seq: u64,
    (lifecycle, identity, same_session, launched_ms): (&Registered, &Resolved, bool, u128),
) -> io::Result<Value> {
    let args = &request.args;
    let mut spec = request.spec.clone();
    if spec.as_object().unwrap().is_empty() {
        spec = json!({
            "cwd": args.cwd, "prompt_file": resolve(Path::new(&args.prompt)), "children": [],
        });
    }
    for key in super::arguments::METADATA {
        spec[key] = admission.fields[key].clone();
    }
    if let Some(parent) = args.option("parent") {
        let parent = super::role_of(parent);
        spec["parent"] = if parent.is_empty() {
            Value::Null
        } else {
            json!(parent)
        };
    } else if spec.get("parent").is_none() {
        spec["parent"] = Value::Null;
    }
    if args.oom {
        spec["oom_protect"] = json!(true);
    }
    if let Some(guard) = request
        .override_cap
        .as_ref()
        .filter(|cap| Caps::from_value(cap).is_some())
    {
        spec["ctx_guard"] = guard.clone();
        spec["ctx_guard_source"] = json!("operator");
    } else {
        let object = spec.as_object_mut().unwrap();
        object.remove("ctx_guard");
        object.remove("ctx_guard_source");
    }
    spec["launched_caps"] = json!(admission.caps.caps);
    spec["attended_window_s"] = json!(admission.caps.window);
    spec["model"] = json!(args.model);
    spec["effort"] = json!(args.effort);
    spec["permission_mode"] = json!(super::resume_contract::PERMISSION_MODE);
    spec["mcp"] = json!(settings.mcp);
    spec["settings_path"] = json!(settings.path);
    spec["disallowed_tools"] = json!(settings.disallowed_tools);
    spec["append_system_prompt"] = json!(settings.append_system_prompt);
    if let Some(limits) = &request.compaction {
        spec["compaction_limits"] = json!(limits);
        let resumed = same_session;
        let configured = limits.state_file(request);
        spec["state_file_default"] = json!(configured.is_none());
        spec["state_file"] = json!(configured.unwrap_or_else(|| {
            resolve(&paths.session_spec(name).with_extension("handoff.md"))
        }));
        if !resumed {
            spec["started_at_ms"] = json!(launched_ms as u64);
        }
        spec["started_at"] = if resumed {
            request
                .spec
                .get("started_at")
                .unwrap_or(&request.spec["ts"])
                .clone()
        } else {
            json!((launched_ms / 1000) as u64)
        };
    } else {
        spec.as_object_mut().unwrap().remove("compaction_limits");
    }
    spec["ts"] = json!(timestamp());
    spec["name"] = json!(args.role);
    spec["session_name"] = json!(name);
    spec["seq"] = json!(seq);
    spec["session_id"] = json!(identity.id);
    spec["run_id"] = json!(lifecycle.id());
    if lifecycle.is_admitted_batch() {
        spec["batch_admitted"] = json!(true);
    }
    spec["job_id"] = json!(identity.job);
    let path = record_path(request);
    let session = paths.session_spec(name);
    let ready = request.ready();
    if let Some((guard, _)) = ready {
        guard.record(&mut spec, launched_ms);
        stage_json(&session, &spec, ".launch-")?
            .persist_noclobber(&session)
            .map_err(|e| e.error)?;
    } else {
        super::restart::ready::retain_predecessor(&request.spec, &mut spec, same_session);
    }
    atomic_json(&path, &spec, ".launch-")?;
    if ready.is_none() {
        atomic_json(&session, &spec, ".launch-")?;
    }
    if path == request.spec_path {
        register_child(&paths.state, name, &spec);
    }
    Ok(spec)
}

/// Publish the session-local guard override and any OOM registration.
pub(super) fn setup(
    paths: &Paths,
    spec: &Value,
    cap: Caps,
    worker: bool,
    sid: &str,
    name: &str,
) -> io::Result<()> {
    let state_home = var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.home.join(".local/state"));
    if spec["oom_protect"].as_bool() == Some(true) {
        let directory = var("OOM_STATE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| state_home.join("routing"));
        fs::create_dir_all(&directory)?;
        let file = directory.join("oom-protect-sessions");
        let have = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        if !have
            .lines()
            .any(|line| line.split_whitespace().next() == Some(sid))
        {
            writeln!(
                OpenOptions::new().append(true).create(true).open(file)?,
                "{sid} {name}"
            )?;
        }
    }
    let dir = super::compaction::guard_dir(paths);
    let mut guard = json!({"handoff": cap.handoff, "hard": cap.hard,
        "attended_window_s": attended_window(spec.get("attended_window_s"))});
    if worker {
        // Workers compact in place. Opted-in workers get guidance from their launch hooks.
        guard["off"] = json!(true);
    }
    let managed = spec.get("compaction_limits").is_some();
    if managed {
        guard["compaction_record"] = json!(resolve(&paths.session_spec(name)));
    }
    let path = dir.join(format!("{sid}.json"));
    let written = atomic_write_private(&path, guard.to_string().as_bytes());
    if let Err(error) = &written {
        if worker && !managed {
            eprintln!(
                "fleet-launch: warning: context guard override not written: {}",
                io_text(error, &path)
            );
            return Ok(());
        }
    }
    written
}
