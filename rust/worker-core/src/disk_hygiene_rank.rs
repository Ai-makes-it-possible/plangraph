//! Bounded measurements of candidates and the order a pass takes them in.
use super::{Budget, Candidate, Ranked};
use crate::cargo_pool_trim::{stamp, ArtifactWalk};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

/// Whether `item` is a build target: these are measured and taken before the rest.
pub(super) fn is_target(item: &Candidate) -> bool {
    item.cap.is_some()
        || item.run_target
        || item.hand_writer
        || item.path.file_name().is_some_and(|name| name == "target")
        || crate::private_targets::cargo_target(&item.path)
}

/// Measure one slice of `item`, within its own time and entry limits.
pub(super) fn rank_candidate(
    row: &mut Ranked,
    item: &Candidate,
    budget: &Budget<'_>,
    uid: u32,
    deadline: Instant,
    left: &mut usize,
    resuming: bool,
) {
    let tick = (budget.clock)();
    let end = deadline.min(tick + budget.candidate_for.saturating_sub(row.spent));
    let result = (|| {
        item.safe(uid)?;
        let _lease = item.lease()?;
        if let Some(observed) = row.walk.root_stamp() {
            let current = fs::symlink_metadata(&item.path).map_err(|_| "probe_unavailable")?;
            if stamp(&current) != observed {
                row.walk = ArtifactWalk::default();
            }
        }
        if resuming {
            match row.walk.unchanged(|| (budget.clock)() < end) {
                Some(false) => row.walk = ArtifactWalk::default(),
                Some(true) if row.walk.root_stamp().is_none() => row.walk = ArtifactWalk::default(),
                Some(true) => (),
                None => {
                    row.spent = budget.candidate_for;
                    return Ok(());
                }
            }
        }
        let count = budget
            .slice_entries
            .min(budget.candidate_entries - row.work)
            .min(*left);
        for _ in 0..count {
            if row.walk.complete || (budget.clock)() >= end {
                break;
            }
            row.measured = true;
            row.work += 1;
            *left -= 1;
            row.walk.step(
                &item.path,
                Some(item.cutoff),
                item.identity.0,
                uid,
                item.fixtures,
                item.hand_writer,
            )?;
        }
        Ok(())
    })();
    row.reason = result.err();
    row.spent += (budget.clock)().saturating_duration_since(tick);
}

/// Measure the targets first, then the rest in path order from where the last pass stopped,
/// and sort largest first. Returns the last of the rest that this call began to measure.
pub(super) fn rank_slices(
    rows: &mut [(Candidate, Ranked)],
    budget: &Budget<'_>,
    end: Instant,
    refresh: bool,
    held: Option<&Path>,
) -> Option<PathBuf> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let spent = rows.iter().map(|(_, row)| row.work).sum();
    let mut left = budget.rank_entries.saturating_sub(spent);
    let mut reached = None;
    for targets in [true, false] {
        let mut turns: Vec<usize> = (0..rows.len())
            .filter(|&index| rows[index].1.target == targets)
            .collect();
        if !targets {
            turns.sort_by_key(|&index| (rows[index].1.wrapped, &rows[index].0.path));
        }
        loop {
            let before = left;
            for &index in &turns {
                let (item, row) = &mut rows[index];
                if left == 0 || (budget.clock)() >= end {
                    break;
                }
                if row.reason.is_none()
                    && row.cached.is_none()
                    && !row.walk.complete
                    && held != Some(&item.lease_root)
                    && row.work < budget.candidate_entries
                    && row.spent < budget.candidate_for
                {
                    let first = row.work == 0;
                    let resuming = refresh && first;
                    rank_candidate(row, item, budget, uid, end, &mut left, resuming);
                    if !targets && first && row.work > 0 {
                        reached = Some(item.path.clone());
                    }
                }
            }
            if left == before {
                break;
            }
        }
    }
    rows.sort_by(|(a, ra), (b, rb)| {
        let order = |item: &Candidate, row: &Ranked| {
            (
                row.late,
                !row.target,
                !item.hand_writer,
                std::cmp::Reverse(row.size()),
            )
        };
        order(a, ra).cmp(&order(b, rb)).then(a.path.cmp(&b.path))
    });
    reached
}

/// The cursor rotates non-target measurements without changing reclamation order.
#[test]
fn non_targets_reclaim_largest_first_across_the_measurement_cursor() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let [large, small] = ["large", "small"].map(|name| {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        Candidate::new(path, root.to_path_buf(), std::time::SystemTime::now()).unwrap()
    });
    let large_path = large.path.clone();
    let mut rows = [
        (
            large,
            Ranked {
                cached: Some(8192),
                wrapped: true,
                ..Ranked::default()
            },
        ),
        (
            small,
            Ranked {
                cached: Some(4096),
                ..Ranked::default()
            },
        ),
    ];
    let start = Instant::now();
    let budget = Budget::new(start, &Instant::now);
    rank_slices(&mut rows, &budget, start + budget.rank_for, false, None);
    assert_eq!(rows[0].0.path, large_path);
}
