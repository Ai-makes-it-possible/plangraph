//! Check and apply the controller's environment files through setup and host sync.
use super::{assignment, assignment_separator, create, exists, quota, run_folder};
use crate::{
    ci_watch::github::same_repository,
    setup::Mode,
    throughput::{self, repository_move::FORMER},
};
use std::{fs, io, path::Path};

#[path = "host_sync_telemetry_origin.rs"]
mod checkout_origin;
use checkout_origin::current_repository;
pub(super) use checkout_origin::initial_repository;

pub(crate) const COMPONENT: &str = "telemetry";
pub(crate) const REPO: &str = "PLANGRAPH_THROUGHPUT_REPO";
pub(crate) const WEEKLY_ENV: &str = ".config/plangraph/five-numbers.env";
const QUOTA_SOURCE: &str = "QUOTA_SNAPSHOT_DB";
const QUOTA_EXPORT: &str = "PLANGRAPH_THROUGHPUT_QUOTA";
pub(in crate::host_sync) const FILE_IO_FAILURE: &str = "unreadable-or-unwritable";
type Row = (&'static str, &'static str, i32);
const UNVERIFIED_REPOSITORY: &str = "origin-mismatch-without-verified-redirect";

/// Read one simple named assignment while retaining its byte position for a verified repair.
fn setting<'a>(text: &'a str, name: &str) -> io::Result<Option<(usize, &'a str, &'a str)>> {
    let mut offset = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        if let Some((key, value)) = line.split_once('=') {
            if key.trim().trim_start_matches("export ").trim() == name {
                if found.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("duplicate {name}"),
                    ));
                }
                found = Some((offset, line, value.trim().trim_matches(['\'', '"'])));
            }
        }
        offset += line.len();
    }
    Ok(found)
}

/// Append an assignment without joining it to an existing line or continuation.
fn append(text: &mut String, line: &str) {
    text.push_str(assignment_separator(text));
    text.push_str(line);
}

/// Fill a missing assignment and report empty or invalid values without changing them.
fn ensure(
    text: &mut String,
    name: &'static str,
    line: &str,
    valid: impl FnOnce(&str) -> bool,
    mode: Mode,
    rows: &mut Vec<Row>,
) -> io::Result<()> {
    let (status, code) = match setting(text, name)? {
        Some((_, _, value)) if valid(value) => ("ok", 0),
        Some(_) => ("invalid", 1),
        None if mode == Mode::Check => ("missing", 1),
        None => {
            append(text, line);
            (
                if mode == Mode::Apply {
                    "added"
                } else {
                    "would-add"
                },
                0,
            )
        }
    };
    rows.push((name, status, code));
    Ok(())
}

/// Repair a repository mismatch only after the forge confirms where the former name leads.
fn repair_repo(
    text: &mut String,
    (origin, repo): &(String, String),
    mode: Mode,
    rows: &mut Vec<Row>,
) -> io::Result<()> {
    let Some((offset, line, old)) = setting(text, REPO)? else {
        return ensure(
            text,
            REPO,
            &assignment(REPO, Path::new(repo))?,
            |_| true,
            mode,
            rows,
        );
    };
    if same_repository(old, repo) {
        rows.push((REPO, "ok", 0));
        return Ok(());
    }
    if !same_repository(old, origin) {
        let refusal = match checkout_origin::resolve(old) {
            Ok(name) if same_repository(&name, repo) => None,
            Ok(_) => Some(UNVERIFIED_REPOSITORY),
            Err(reason) => Some(reason),
        };
        if let Some(reason) = refusal {
            rows.push(unchecked_repository(reason, !old.trim().is_empty()));
            return Ok(());
        }
    }
    if mode != Mode::Apply {
        rows.push((
            REPO,
            if mode == Mode::Check {
                "renamed"
            } else {
                "would-repair-rename"
            },
            i32::from(mode == Mode::Check),
        ));
        return Ok(());
    }

    let old = old.to_owned();
    let ending = if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let size = line.len();
    text.replace_range(offset..offset + size, &format!("{REPO}=\"{repo}\"{ending}"));
    let former = setting(text, FORMER)?;
    if let Some((offset, line, history)) = former {
        if !throughput::repository_move::former_names(history)
            .any(|name| same_repository(name, &old))
        {
            let entry = format!("{FORMER}=\"{history},{old}\"\n");
            let size = line.len();
            text.replace_range(offset..offset + size, &entry);
        }
    } else {
        append(text, &format!("{FORMER}=\"{old}\"\n"));
    }
    rows.push((REPO, "repaired-rename", 0));
    Ok(())
}

/// Identify repository rows that could not be checked against the forge.
fn forge_unavailable(status: &str) -> bool {
    status.starts_with("not-checked-forge-")
}

/// Require a saved repository when the forge cannot verify it.
fn unchecked_repository(status: &'static str, saved: bool) -> Row {
    if !saved && forge_unavailable(status) {
        (REPO, "missing-not-checked", 1)
    } else {
        (REPO, status, 1)
    }
}

/// Identify a non-empty repository setting while preserving assignment errors.
fn has_saved_repository(text: &str) -> io::Result<bool> {
    setting(text, REPO).map(|row| row.is_some_and(|(_, _, name)| !name.trim().is_empty()))
}

/// Edit a single environment file with one atomic replacement.
fn file(
    path: &Path,
    mode: Mode,
    edit: impl FnOnce(&mut String) -> io::Result<()>,
) -> io::Result<()> {
    let present = exists(path)?;
    let before = if present {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let mut after = before.clone();
    edit(&mut after)?;
    if mode == Mode::Apply && before != after {
        if present {
            crate::atomic::write_keeping_permissions(&fs::canonicalize(path)?, after.as_bytes())?;
        } else {
            create(path, after.as_bytes())?;
        }
    }
    Ok(())
}

/// Check or repair settings shared by the hourly and weekly controller units.
pub(crate) fn configure(home: &Path, mode: Mode) -> io::Result<Vec<Row>> {
    configure_before(home, mode, || Ok(()))
}

/// Capture the release's rollback inputs under the same lock as settings edits.
pub(crate) fn configure_before(
    home: &Path,
    mode: Mode,
    before: impl FnOnce() -> io::Result<()>,
) -> io::Result<Vec<Row>> {
    let checkout = home.join("code/plangraph");
    let named_path = |value: &str| !value.is_empty() && !value.contains('\0');
    let path = home.join(throughput::ENV_FILE);
    let _lock = (mode == Mode::Apply)
        .then(|| super::throughput_settings_lock(home))
        .transpose()?;
    before()?;
    let data = home.join(".local/share/plangraph");
    let mut throughput_rows = Vec::new();
    let rows = &mut throughput_rows;
    let origin = current_repository(&checkout);
    let throughput = file(&path, mode, |text| {
        match &origin {
            Ok(repo) => repair_repo(text, repo, mode, rows)?,
            Err(status) => {
                let saved = has_saved_repository(text)?;
                rows.push(unchecked_repository(status, saved));
                if *status == "checkout-origin-unavailable" && !saved {
                    // This is not a checkout from which the service can be configured.
                    return Ok(());
                }
            }
        }
        ensure(
            text,
            "PLANGRAPH_THROUGHPUT_PROJECT",
            &format!(
                "PLANGRAPH_THROUGHPUT_PROJECT={}\n",
                throughput::DEFAULT_PROJECT
            ),
            |value| !value.is_empty(),
            mode,
            rows,
        )?;
        ensure(
            text,
            "PLANGRAPH_THROUGHPUT_SNAPSHOT",
            &assignment(
                "PLANGRAPH_THROUGHPUT_SNAPSHOT",
                &data.join("plan.snapshot.json"),
            )?,
            named_path,
            mode,
            rows,
        )?;
        ensure(
            text,
            super::RUNS,
            &run_folder(home)?,
            named_path,
            mode,
            rows,
        )?;

        let source = setting(text, QUOTA_SOURCE)?.map(|(_, _, value)| checkout.join(value));
        let discovered = if source.is_some() {
            None
        } else {
            let configured =
                fs::read_to_string(home.join(".config/plangraph/quota-alarms.env")).ok();
            let installed = configured
                .as_deref()
                .and_then(|text| setting(text, QUOTA_SOURCE).ok().flatten())
                .map(|(_, _, value)| checkout.join(value));
            installed
                .into_iter()
                .chain(quota::candidates(home).unwrap_or_default())
                .find(|path| quota::readable(&checkout.join(path)))
        };
        if let Some(path) = source.as_ref().or(discovered.as_ref()) {
            ensure(
                text,
                QUOTA_SOURCE,
                &assignment(QUOTA_SOURCE, &checkout.join(path))?,
                |value| !value.is_empty() && quota::readable(&checkout.join(value)),
                mode,
                rows,
            )?;
        } else {
            rows.push((QUOTA_SOURCE, "no-readable-quota-database", 1));
        }
        ensure(
            text,
            QUOTA_EXPORT,
            &assignment(QUOTA_EXPORT, &data.join("throughput-quota.json"))?,
            named_path,
            mode,
            rows,
        )?;
        Ok(())
    });
    let mut rows = file_rows("throughput.env", throughput, throughput_rows);
    let mut weekly_rows = Vec::new();
    let weekly = file(&home.join(WEEKLY_ENV), mode, |text| {
        const EVIDENCE: &str = "PLANGRAPH_WEEKLY_EVIDENCE_DIR";
        ensure(
            text,
            EVIDENCE,
            &assignment(EVIDENCE, &data.join("weekly-evidence"))?,
            named_path,
            mode,
            &mut weekly_rows,
        )
    });
    rows.extend(file_rows("five-numbers.env", weekly, weekly_rows));
    Ok(rows)
}

/// Report a file-level refusal without discarding rows from the other environment file.
fn file_rows(name: &'static str, result: io::Result<()>, rows: Vec<Row>) -> Vec<Row> {
    match result {
        Ok(()) => rows,
        Err(error) => {
            let status = match error.kind() {
                io::ErrorKind::InvalidData if error.to_string().starts_with("duplicate ") => {
                    "duplicate-setting"
                }
                io::ErrorKind::InvalidData => "invalid-encoding",
                _ => FILE_IO_FAILURE,
            };
            vec![(name, status, 2)]
        }
    }
}

/// The units can run with saved repository settings and unavailable forge or quota data.
pub(super) fn required_for_units(name: &str, status: &str) -> bool {
    !matches!(name, QUOTA_SOURCE | QUOTA_EXPORT) && !forge_unavailable(status)
}

/// Put setting names in the error received by deployment callers that capture stderr.
pub(in crate::host_sync) fn require_settings(
    rows: &[Row],
    required: impl Fn(&str, &str) -> bool,
) -> io::Result<()> {
    let failures: Vec<_> = rows
        .iter()
        .filter(|(name, status, code)| *code != 0 && required(name, status))
        .map(|(name, status, _)| format!("{name} {status}"))
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "telemetry settings: {}",
            failures.join(", ")
        )))
    }
}

/// Repair and report the repository while the caller holds the throughput environment lock.
pub(super) fn repair_existing_repository(home: &Path, path: &Path) -> io::Result<Vec<Row>> {
    let mut rows = Vec::new();
    file(path, Mode::Apply, |text| {
        let saved = has_saved_repository(text)?;
        match current_repository(&home.join("code/plangraph")) {
            Ok(repo) => repair_repo(text, &repo, Mode::Apply, &mut rows)?,
            Err("checkout-origin-unavailable") => {}
            Err(status) => rows.push(unchecked_repository(status, saved)),
        }
        Ok(())
    })?;
    for &(name, status, _) in &rows {
        if status != "ok" {
            println!("telemetry {name} {status}");
        }
    }
    Ok(rows)
}

/// Refuse a service invocation whose environment was loaded before a release rollback.
pub(crate) fn collector_repository_current(
    home: &Path,
    env: &std::collections::BTreeMap<String, String>,
    repo: &str,
) -> Result<bool, String> {
    if !(env.contains_key(REPO) && env.contains_key(FORMER)) {
        return Ok(true);
    }
    let text = fs::read_to_string(home.join(throughput::ENV_FILE))
        .map_err(|_| "cannot read installed throughput settings")?;
    setting(&text, REPO)
        .map(|value| value.is_some_and(|(_, _, name)| same_repository(name, repo)))
        .map_err(|error| error.to_string())
}

/// Require a usable repository argument before arming a telemetry service.
pub(crate) fn repository_configured(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|text| has_saved_repository(&text).unwrap_or(false))
}
