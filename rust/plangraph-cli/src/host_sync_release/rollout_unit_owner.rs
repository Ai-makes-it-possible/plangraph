//! Attribute unit regressions to a first-parent change since the receipted release.
use super::{git, Cycle, RECEIPTED_BASE_PREFIX, UNIT_FAILURE_PREFIX, UNIT_FAILURE_STEP};
use crate::deploy_manifest::{
    scan,
    stamp::{committed_blob, object_id},
    Manifest, MANIFEST_PATH,
};
use serde::Deserialize;
use std::{collections::BTreeSet, path::Path};

#[derive(serde::Serialize, Deserialize)]
struct OwnerEvidence {
    candidate: String,
    marker_digest: String,
    owner: String,
}

/// Retain the candidate decoder's owning revision for retries after the verified artifact is gone.
pub(super) fn resolve(
    cycle: &Cycle<'_>,
    shared: &Path,
    marker: &str,
    candidate: Option<&super::super::rollout_handoff::Candidate>,
) -> Result<String, String> {
    let path = shared.join(format!("{}.verified-unit-owner.json", cycle.sha));
    let marker_digest = crate::deploy_manifest::stamp::sha256_bytes(marker.as_bytes());
    let repo = &cycle.config.repo;
    if let Some(candidate) = candidate {
        let owner = candidate
            .owner(repo, cycle.home, cycle.config.with_keeper_backup, marker)
            .map_err(|error| error.to_string())?;
        let evidence = OwnerEvidence {
            candidate: cycle.sha.clone(),
            marker_digest,
            owner: owner.clone(),
        };
        if let Err(error) = serde_json::to_vec(&evidence)
            .map_err(std::io::Error::other)
            .and_then(|bytes| crate::atomic::write(&path, &bytes))
        {
            cycle.finding("retain-unit-owner", &error.to_string());
        }
        return Ok(owner);
    }
    if let Ok(bytes) = std::fs::read(path) {
        let evidence = serde_json::from_slice::<OwnerEvidence>(&bytes);
        if evidence.as_ref().is_ok_and(|evidence| {
            evidence.candidate == cycle.sha
                && evidence.marker_digest == marker_digest
                && object_id(&evidence.owner)
                && git(
                    repo,
                    &["merge-base", "--is-ancestor", &evidence.owner, &cycle.sha],
                )
                .is_ok()
        }) {
            return Ok(evidence.expect("validated owner evidence").owner);
        }
    }
    revert_revision(repo, &cycle.sha, marker)
}

/// Resolve one owning landing across both failed cycles, or withhold the revert.
pub(in crate::host_sync::release) fn revert_revision(
    repo: &Path,
    tip: &str,
    reason: &str,
) -> Result<String, String> {
    let cycles: Vec<_> = if let Some(first) = reason.strip_prefix("first cycle: ") {
        let (first, second) = first
            .split_once("\nsecond cycle: ")
            .ok_or("incomplete failed-cycle marker")?;
        vec![first, second]
    } else {
        vec![reason]
    };
    let unit_cycle = |cycle: &str| {
        cycle.lines().next().is_some_and(|line| {
            line.split_once(':').map_or(line, |(step, _)| step).trim() == UNIT_FAILURE_STEP
        })
    };
    if !cycles.iter().any(|cycle| unit_cycle(cycle)) {
        return Ok(tip.to_owned());
    }
    if cycles.len() != 2 || !cycles.iter().all(|cycle| unit_cycle(cycle)) {
        return Err("mixed or incomplete unit and non-unit failure cycles".into());
    }
    let mut owners = BTreeSet::new();
    for cycle in cycles {
        let units = cycle
            .lines()
            .next()
            .and_then(|line| line.split_once(": ")?.1.strip_prefix(UNIT_FAILURE_PREFIX))
            .filter(|units| !units.is_empty())
            .ok_or("unit failures have no attributable unit names")?;
        let base = cycle
            .lines()
            .find_map(|line| line.strip_prefix(RECEIPTED_BASE_PREFIX))
            .filter(|base| object_id(base))
            .ok_or("unit failure has no last receipted release")?;
        if base == tip || git(repo, &["merge-base", "--is-ancestor", base, tip]).is_err() {
            return Err("last receipted release is outside the candidate history".into());
        }
        for unit in units.split(", ") {
            if unit.starts_with('-') || unit.contains(['/', '\\']) || !scan::is_unit_name(unit) {
                return Err("cannot attribute an invalid failed unit name".into());
            }
            owners.insert(find_owner(repo, base, tip, unit)?);
        }
    }
    if owners.len() != 1 {
        return Err("failed units have changes from different landings".into());
    }
    Ok(owners.pop_first().expect("attributed unit owner"))
}

/// Find the newest landing that changed the unit in the failed release interval.
fn find_owner(repo: &Path, base: &str, tip: &str, unit: &str) -> Result<String, String> {
    let before = definition(repo, base, unit)?;
    let candidate = definition(repo, tip, unit)?;
    let paths = BTreeSet::from([before.source.as_str(), candidate.source.as_str()]);
    let changed = |from, to| -> Result<bool, String> {
        let mut args = vec!["--literal-pathspecs", "diff", "--name-only", from, to, "--"];
        args.extend(paths.iter().copied());
        git(repo, &args)
            .map(|out| !out.is_empty())
            .map_err(|error| error.to_string())
    };
    let no_owner =
        || format!("no landed unit file or manifest row change owns {unit} in the rollout range");
    if before.row == candidate.row && !changed(base, tip)? {
        return Err(no_owner());
    }

    let range = format!("{base}..{tip}");
    let mut args = vec![
        "--literal-pathspecs",
        "log",
        "--first-parent",
        "--full-history",
        "--format=%H %P",
        &range,
        "--",
        MANIFEST_PATH,
    ];
    args.extend(paths.iter().copied());
    let history = git(repo, &args).map_err(|error| error.to_string())?;
    for line in history.lines() {
        let mut objects = line.split_whitespace();
        let Some(sha) = objects.next() else { continue };
        let Some(parent) = objects.next() else {
            continue;
        };
        if changed(parent, sha)?
            || definition(repo, parent, unit)?.row != definition(repo, sha, unit)?.row
        {
            return Ok(sha.to_owned());
        }
    }
    Err(no_owner())
}

#[derive(Deserialize)]
struct ManifestSpans {
    #[serde(default)]
    unit: Vec<toml::Spanned<toml::Value>>,
}

struct Definition {
    source: String,
    row: Option<String>,
}

/// Read the installed unit's manifest row and pinned path using the manifest's source lookup.
fn definition(repo: &Path, sha: &str, unit: &str) -> Result<Definition, String> {
    let fallback = || Definition {
        source: format!("deploy/systemd/{unit}"),
        row: None,
    };
    let Some(bytes) =
        committed_blob(repo, sha, MANIFEST_PATH).map_err(|error| error.to_string())?
    else {
        return Ok(fallback());
    };
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let manifest = Manifest::parse(text)?;
    let Some((index, entry, file)) = manifest.unit_source(unit)? else {
        return Ok(fallback());
    };
    let spans: ManifestSpans = toml::from_str(text).map_err(|error| error.to_string())?;
    let span = spans
        .unit
        .get(index)
        .ok_or("manifest row span is missing")?
        .span();
    Ok(Definition {
        source: format!("{}/{file}", entry.source_dir()),
        row: Some(text[span].trim_end().to_owned()),
    })
}
