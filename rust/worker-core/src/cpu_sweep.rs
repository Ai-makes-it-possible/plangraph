//! Set CPU affinity on every thread of one account, found under `/proc`.
use std::{collections::BTreeSet, fs, io, path::Path};

pub type CpuSet = BTreeSet<usize>;

pub trait Affinity {
    fn get(&mut self, tid: i32) -> io::Result<CpuSet>;
    fn set(&mut self, tid: i32, cpus: &CpuSet) -> io::Result<()>;
}

/// Which mask a thread gets.
pub enum Rule<'a> {
    /// Keep it inside `budget`; a mask equal to the `previous` budget follows the new one, so
    /// widening leaves deliberate narrower pins alone.
    Limit {
        budget: &'a CpuSet,
        previous: Option<&'a CpuSet>,
    },
    /// Give every thread all online CPUs.
    Release(&'a CpuSet),
}

impl Rule<'_> {
    fn mask(&self, current: &CpuSet) -> CpuSet {
        match self {
            Rule::Release(online) => (*online).clone(),
            Rule::Limit { budget, previous } => {
                if *previous == Some(current) {
                    return (*budget).clone();
                }
                let narrowed: CpuSet = current.intersection(budget).copied().collect();
                if narrowed.is_empty() {
                    (*budget).clone()
                } else {
                    narrowed
                }
            }
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub threads: usize,
    pub changed: usize,
    pub failed: usize,
    pub first_error: Option<String>,
}

/// Apply `rule` to all threads of the processes whose real user id is `uid`.
/// A thread that exits during the sweep is not a failure.
pub fn sweep(
    proc_root: &Path,
    uid: u32,
    rule: &Rule<'_>,
    affinity: &mut impl Affinity,
) -> io::Result<Report> {
    let mut report = Report::default();
    for entry in fs::read_dir(proc_root)? {
        let process = entry?.path();
        if number(&process).is_none() || real_uid(&process) != Some(uid) {
            continue;
        }
        let Ok(tasks) = fs::read_dir(process.join("task")) else {
            continue;
        };
        for tid in tasks
            .filter_map(Result::ok)
            .filter_map(|task| number(&task.path()))
        {
            report.threads += 1;
            let outcome = affinity.get(tid).and_then(|current| {
                let mask = rule.mask(&current);
                if mask == current {
                    return Ok(false);
                }
                affinity.set(tid, &mask).map(|()| true)
            });
            match outcome {
                Ok(changed) => report.changed += usize::from(changed),
                Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {}
                Err(error) => {
                    report.failed += 1;
                    report
                        .first_error
                        .get_or_insert_with(|| format!("tid {tid}: {error}"));
                }
            }
        }
    }
    Ok(report)
}

fn number(path: &Path) -> Option<i32> {
    path.file_name()?.to_str()?.parse().ok()
}

fn real_uid(process: &Path) -> Option<u32> {
    let status = fs::read_to_string(process.join("status")).ok()?;
    let ids = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
    ids.split_whitespace().next()?.parse().ok()
}

/// Parse the kernel's CPU list form, such as `0-5,8`.
pub fn parse_cpu_list(text: &str) -> Option<CpuSet> {
    let mut cpus = CpuSet::new();
    for part in text.trim().split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let (first, last) = (first.parse::<usize>().ok()?, last.parse::<usize>().ok()?);
        if first > last || last >= 1 << 16 {
            return None;
        }
        cpus.extend(first..=last);
    }
    Some(cpus)
}

/// The highest `cores` online CPUs; all of them when fewer are online.
pub fn budget_set(online: &CpuSet, cores: usize) -> CpuSet {
    online.iter().rev().take(cores).copied().collect()
}

/// The kernel's per-thread affinity calls.
#[cfg(target_os = "linux")]
pub struct LinuxAffinity;

#[cfg(target_os = "linux")]
impl Affinity for LinuxAffinity {
    fn get(&mut self, tid: i32) -> io::Result<CpuSet> {
        // SAFETY: cpu_set_t is a plain bit array for which zero is the empty set, and the
        // kernel writes at most the size passed with it.
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        if unsafe { libc::sched_getaffinity(tid, std::mem::size_of_val(&set), &mut set) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((0..libc::CPU_SETSIZE as usize)
            // SAFETY: the index is below CPU_SETSIZE.
            .filter(|cpu| unsafe { libc::CPU_ISSET(*cpu, &set) })
            .collect())
    }

    fn set(&mut self, tid: i32, cpus: &CpuSet) -> io::Result<()> {
        // SAFETY: as above; zero is the empty set.
        let mut set: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        for cpu in cpus.iter().filter(|cpu| **cpu < libc::CPU_SETSIZE as usize) {
            // SAFETY: the index is below CPU_SETSIZE.
            unsafe { libc::CPU_SET(*cpu, &mut set) };
        }
        // SAFETY: the set is initialized and passed with its own size.
        if unsafe { libc::sched_setaffinity(tid, std::mem::size_of_val(&set), &set) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "cpu_sweep_tests.rs"]
pub(crate) mod tests;
