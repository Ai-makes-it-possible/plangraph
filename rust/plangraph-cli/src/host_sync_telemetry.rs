//! Check and apply the controller's environment files through setup and host sync.
use super::{assignment, create, exists, quota, run_folder};
use crate::{
    setup::Mode,
    throughput::{self, repository_move::FORMER},
};
use std::{fs, io, path::Path};

pub(crate) const COMPONENT: &str = "telemetry";
const REPO: &str = "PLANGRAPH_THROUGHPUT_REPO";
const QUOTA_SOURCE: &str = "QUOTA_SNAPSHOT_DB";
const QUOTA_EXPORT: &str = "PLANGRAPH_THROUGHPUT_QUOTA";
type Row = (&'static str, &'static str, i32);

/// Locate the configured checkout repository through its origin.
fn origin(checkout: &Path) -> io::Result<String> {
    let remote = super::super::release::git(checkout, &["remote", "get-url", "origin"])?;
    crate::ci_watch::github::repository(&remote).map_err(io::Error::other)
}

/// Read one simple named assignment while retaining its byte position for a verified repair.
fn setting<'a>(text: &'a str, name: &str) -> io::Result<Option<(usize, &'a str, &'a str)>> {
    let mut offset = 0;
    let mut found = None;
    for line in text.split_inclusive('\n') {
        if let Some((key, value)) = line.split_once('=') {
            if key.trim().trim_start_matches("export ").trim() == name {
                if found.is_some() {
                    return Err(io::Error::other(format!("duplicate {name}")));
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
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let last = text.lines().last().unwrap_or_default();
    if (last.len() - last.trim_end_matches('\\').len()) % 2 == 1 {
        text.push('\n');
    }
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
fn repair_repo(text: &mut String, repo: &str, mode: Mode, rows: &mut Vec<Row>) -> io::Result<()> {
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
    if old == repo {
        rows.push((REPO, "ok", 0));
        return Ok(());
    }
    if !crate::keeper_policy::merged_pr_batch::redirect(Path::new("gh"), old, repo) {
        rows.push((REPO, "origin-mismatch-without-verified-redirect", 1));
        return Ok(());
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
        if !history.split(',').any(|name| name == old) {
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
    let checkout = home.join("code/plangraph");
    let mut rows = Vec::new();
    let named_path = |value: &str| !value.is_empty() && !value.contains('\0');
    let path = home.join(throughput::ENV_FILE);
    if mode == Mode::Apply {
        pg_worker_core::run::record_io::ensure_private_dir(path.parent().expect("env directory"))?;
    }
    let _lock = (mode == Mode::Apply)
        .then(|| crate::atomic::lock(&path))
        .transpose()?;
    let data = home.join(".local/share/plangraph");
    file(&path, mode, |text| {
        match origin(&checkout) {
            Ok(repo) => repair_repo(text, &repo, mode, &mut rows)?,
            Err(_) => rows.push((REPO, "checkout-origin-unavailable", 1)),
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
            &mut rows,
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
            &mut rows,
        )?;
        ensure(
            text,
            super::RUNS,
            &run_folder(home)?,
            named_path,
            mode,
            &mut rows,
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
                &mut rows,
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
            &mut rows,
        )?;
        Ok(())
    })?;
    file(
        &home.join(".config/plangraph/five-numbers.env"),
        mode,
        |text| {
            const EVIDENCE: &str = "PLANGRAPH_WEEKLY_EVIDENCE_DIR";
            ensure(
                text,
                EVIDENCE,
                &assignment(EVIDENCE, &data.join("weekly-evidence"))?,
                named_path,
                mode,
                &mut rows,
            )
        },
    )?;
    Ok(rows)
}

/// Allow the original throughput environment family to repair a verified rename in place.
pub(super) fn repair_existing_repository(home: &Path, path: &Path) -> io::Result<()> {
    if let Ok(repo) = origin(&home.join("code/plangraph")) {
        let mut rows = Vec::new();
        file(path, Mode::Apply, |text| {
            if setting(text, REPO)?.is_some() {
                repair_repo(text, &repo, Mode::Apply, &mut rows)?;
            }
            Ok(())
        })?;
        for (name, status, _) in rows.into_iter().filter(|(_, status, _)| *status != "ok") {
            println!("telemetry {name} {status}");
        }
    }
    Ok(())
}
