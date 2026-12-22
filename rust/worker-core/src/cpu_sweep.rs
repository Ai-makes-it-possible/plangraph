//! Set CPU affinity on every thread of one account, found under `/proc`.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

pub type CpuSet = BTreeSet<usize>;
/// Threads whose own, narrower restriction a narrowing clipped, with the mask they had.
pub type Pins = BTreeMap<i32, CpuSet>;

pub trait Affinity {
    fn get(&mut self, tid: i32) -> io::Result<CpuSet>;
    fn set(&mut self, tid: i32, cpus: &CpuSet) -> io::Result<()>;
}

/// Which mask a thread gets.
pub enum Rule<'a> {
    /// Keep it inside the set; a mask with no CPU in it gets the whole set.
    Narrow(&'a CpuSet),
    /// As `Narrow`, but a mask equal to the `previous` budget follows the new one, or returns to
    /// its pin, so widening leaves deliberate narrower pins alone.
    Widen {
        budget: &'a CpuSet,
        previous: &'a CpuSet,
        pins: &'a Pins,
    },
    /// Give every thread all online CPUs.
    Release(&'a CpuSet),
}

impl Rule<'_> {
    fn mask(&self, tid: i32, current: &CpuSet) -> CpuSet {
        match self {
            Rule::Release(online) => (*online).clone(),
            Rule::Narrow(budget) => clip(current, budget),
            Rule::Widen {
                budget,
                previous,
                pins,
            } => {
                if current == *previous {
                    pins.get(&tid)
                        .map_or_else(|| (*budget).clone(), |pin| clip(pin, budget))
                } else {
                    clip(current, budget)
                }
            }
        }
    }
}

fn clip(current: &CpuSet, budget: &CpuSet) -> CpuSet {
    let inside: CpuSet = current.intersection(budget).copied().collect();
    if inside.is_empty() {
        budget.clone()
    } else {
        inside
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub threads: usize,
    /// Each changed thread with the mask it had.
    pub changed: Vec<(i32, CpuSet)>,
    /// One line for each thread or process that may still be outside its mask.
    pub failed: Vec<String>,
}

impl Report {
    /// The summary of a complete sweep; an error naming every miss otherwise.
    pub fn outcome(&self, action: &str) -> Result<String, String> {
        let mut line = format!(
            "owner-cpu {action} threads={} changed={} failed={}",
            self.threads,
            self.changed.len(),
            self.failed.len()
        );
        if self.failed.is_empty() {
            return Ok(line);
        }
        for miss in &self.failed {
            line.push_str("\n  ");
            line.push_str(miss);
        }
        Err(line)
    }

    /// Record a miss, unless the thread or process has simply exited.
    fn miss(&mut self, what: &str, error: &io::Error) {
        if error.kind() != io::ErrorKind::NotFound && error.raw_os_error() != Some(libc::ESRCH) {
            self.failed.push(format!("{what}: {error}"));
        }
    }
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
        let process = match entry {
            Ok(entry) => entry.path(),
            Err(error) => {
                report.miss("process list", &error);
                continue;
            }
        };
        let Some(pid) = number(&process) else {
            continue;
        };
        match real_uid(&process) {
            Ok(owner) if owner == uid => {}
            Ok(_) => continue,
            Err(error) => {
                report.miss(&format!("pid {pid} status"), &error);
                continue;
            }
        }
        let tasks = match fs::read_dir(process.join("task")) {
            Ok(tasks) => tasks,
            Err(error) => {
                report.miss(&format!("pid {pid} task"), &error);
                continue;
            }
        };
        for task in tasks {
            let tid = match task {
                Ok(task) => number(&task.path()),
                Err(error) => {
                    report.miss(&format!("pid {pid} task"), &error);
                    continue;
                }
            };
            let Some(tid) = tid else { continue };
            report.threads += 1;
            let outcome = affinity.get(tid).and_then(|current| {
                let mask = rule.mask(tid, &current);
                if mask == current {
                    return Ok(None);
                }
                affinity.set(tid, &mask).map(|()| Some(current))
            });
            match outcome {
                Ok(before) => report.changed.extend(before.map(|before| (tid, before))),
                Err(error) => report.miss(&format!("tid {tid}"), &error),
            }
        }
    }
    Ok(report)
}

fn number(path: &Path) -> Option<i32> {
    path.file_name()?.to_str()?.parse().ok()
}

/// The ids of the `Uid:` row of a proc status: real, effective, saved and filesystem.
pub(crate) fn status_uids(status: &str) -> std::str::SplitWhitespace<'_> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .unwrap_or_default()
        .split_whitespace()
}

/// Read as bytes: a process name need not be UTF-8.
fn real_uid(process: &Path) -> io::Result<u32> {
    let status = fs::read(process.join("status"))?;
    status_uids(&String::from_utf8_lossy(&status))
        .next()
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| io::Error::other("no Uid row"))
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
