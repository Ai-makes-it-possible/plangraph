//! A real detached child of a removed probe folder, discovered, stopped and confirmed by the
//! real backend.
use super::*;
use crate::{lockfile, run::group_member::PinnedMember};
use ownership::Run;
use processes::Snapshot;
use std::{
    io,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

/// The real process table and signals. The test runs inside some session or service, whose
/// processes the reaper keeps, so the fixture alone is shown as adopted and outside both.
struct Adopted {
    real: Linux,
    pid: u32,
}

impl Backend for Adopted {
    type Pin = PinnedMember;
    type Locks = Vec<lockfile::LockGuard>;

    fn snapshot(&self, end: Instant) -> io::Result<Snapshot> {
        let mut table = self.real.snapshot(end)?;
        table
            .processes
            .retain(|pid, _| *pid == self.pid || *pid == 1 || *pid == std::process::id());
        if let Some(row) = table.processes.get_mut(&self.pid) {
            row.stat.parent = 1;
            row.cgroup = Some("/user.slice/fixture.scope".into());
            row.interactive = false;
        }
        Ok(table)
    }
    fn runs(&self, _: Instant) -> io::Result<Vec<Run>> {
        Ok(Vec::new())
    }
    fn lock_run(&self, id: &str) -> io::Result<Self::Locks> {
        self.real.lock_run(id)
    }
    fn pin(&self, member: Member) -> io::Result<PinnedMember> {
        self.real.pin(member)
    }
    fn send(&self, pin: &PinnedMember, signal: i32) -> io::Result<()> {
        self.real.send(pin, signal)
    }
    fn exited(&self, pin: &PinnedMember) -> io::Result<bool> {
        self.real.exited(pin)
    }
    fn pause(&self, time: Duration) {
        self.real.pause(time);
    }
    fn check_folder(&self, folder: &probes::ProbeFolder, end: Instant) -> io::Result<()> {
        self.real.check_folder(folder, end)
    }
    fn remove_folder(&self, folder: &probes::ProbeFolder, end: Instant) -> io::Result<()> {
        self.real.remove_folder(folder, end)
    }
}

/// The fixture is this process's own child, so its number stays its own until it is waited for.
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_real_orphan_of_a_removed_probe_folder_is_stopped() {
    // Discovery looks for removed folders directly in the temporary folder of the process.
    let folder = tempfile::Builder::new()
        .prefix("plangraph-leg-probe-")
        .tempdir()
        .unwrap();
    let path: PathBuf = folder.path().canonicalize().unwrap();
    let mut command = Command::new("sleep");
    command.arg("60").current_dir(&path).env_clear();
    // Its own session, so that the runner's terminal is not the fixture's.
    // SAFETY: setsid is async-signal-safe and takes no pointer.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        })
    };
    let mut child = Guard(command.spawn().unwrap());
    std::fs::remove_dir(&path).unwrap();
    thread::sleep(Duration::from_millis(2500));

    let end = Instant::now() + Duration::from_secs(20);
    let mut policy = Policy::fixture("/fixture/writers".into(), true);
    policy.fixture_paths = false;
    policy.min_age = 2;
    policy.probes = probes::folders(&std::env::temp_dir(), end).unwrap();
    // Other folders of this computer are not the fixture's to touch.
    policy.probes.retain(|listed| listed.path == path);
    assert_eq!(policy.probes.len(), 1, "{path:?}");
    let state = tempfile::tempdir().unwrap();
    let backend = Adopted {
        real: Linux {
            state: state.path().canonicalize().unwrap(),
            host: "fixture".into(),
        },
        pid: child.0.id(),
    };
    let mut rows = Vec::new();
    pass(&policy, &backend, end, &mut |row| rows.push(row)).unwrap();

    let outcomes: Vec<_> = rows.iter().map(|row| row["outcome"].clone()).collect();
    assert_eq!(outcomes, ["intent", "stopped"], "{rows:?}");
    use std::os::unix::process::ExitStatusExt;
    let status = child.0.try_wait().unwrap().expect("the orphan has exited");
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}
